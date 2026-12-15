using System.Diagnostics;
using System.Runtime.InteropServices;
using RemoteCodex.DeviceManager.Infrastructure;
using RemoteCodex.DeviceManager.Models;
using RemoteCodex.DeviceManager.Services;

namespace RemoteCodex.DeviceManager.UI;

internal sealed class MainForm : Form
{
    private static readonly Color OnlineColor = Color.FromArgb(60, 181, 128);
    private static readonly Color ErrorColor = Color.FromArgb(222, 101, 129);
    private readonly DeviceManagerController _controller;
    private readonly TextBox _pasteConfigurationTextBox = Input("Device setup command", true);
    private readonly TextBox _relayUrlTextBox = Input("Relay URL");
    private readonly TextBox _tokenTextBox = Input("Device token", true);
    private readonly TextBox _workspaceTextBox = Input("Workspace folder");
    private readonly NumericUpDown _portInput = new() { Minimum = 1024, Maximum = 65535, AccessibleName = "Local port", Width = 100, Anchor = AnchorStyles.Left };
    private readonly Label _pasteStateLabel = Label("The command is read locally and never executed.", muted: true);
    private readonly Label _statusTitle = Label("Checking device…", true);
    private readonly Label _statusDetail = Label("", muted: true);
    private readonly Label _relay = Label(""), _workspace = Label(""), _runtime = Label("");
    private readonly Label _runtimeTitle = Label("", true), _runtimeUpdate = Label("", muted: true);
    private readonly CheckBox _startWithWindowsCheckBox = new() { Text = "Start Manager when I sign in", Dock = DockStyle.Fill };
    private readonly Panel _statusDot = new() { Size = new Size(12, 12), Anchor = AnchorStyles.Left };
    private readonly ThemedProgress _progressBar = new() { Dock = DockStyle.Fill };
    private readonly ThemedButton _action, _check, _update, _themes;
    private readonly ThemedButton[] _tabs;
    private readonly Control[] _pages;
    private readonly Panel _scroll = new() { Dock = DockStyle.Fill, AutoScroll = true, Margin = Padding.Empty };
    private readonly CheckBox _showToken = new() { Text = "Show", Dock = DockStyle.Fill };
    private ParsedRelayConfiguration? _parsed;
    private bool _allowClose, _isApplyingPaste;
    private string _themeName;

    public MainForm(DeviceManagerController controller)
    {
        _controller = controller;
        _themeName = controller.Settings.Theme;
        Text = ProductManifest.ProductName;
        StartPosition = FormStartPosition.CenterScreen;
        AutoScaleMode = AutoScaleMode.Dpi;
        AutoScaleDimensions = new SizeF(96, 96);
        Font = new Font("Segoe UI", 10F);
        ClientSize = new Size(736, 620);
        MinimumSize = new Size(600, 460);
        Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath) ?? SystemIcons.Application;
        var root = Grid([0], [62, 102, 6, 62, 0, 50]);
        root.Padding = new Padding(24, 10, 24, 12);
        var header = Grid([0, 156], [0]);
        var title = Label("Pockymoe  /  Device Manager", true);
        title.Font = new Font(Font.FontFamily, 15F, FontStyle.Bold);
        header.Controls.Add(title, 0, 0);
        _themes = ActionButton("", ChooseTheme);
        _themes.AccessibleName = "Color theme";
        _themes.Margin = new Padding(0, 12, 0, 12);
        header.Controls.Add(_themes, 1, 0);
        root.Controls.Add(header, 0, 0);

        var status = Grid([24, 0, 148], [34, 0]);
        _statusTitle.Font = new Font(Font.FontFamily, 14F, FontStyle.Bold);
        status.Controls.Add(_statusDot, 0, 0);
        status.Controls.Add(_statusTitle, 1, 0);
        status.Controls.Add(_statusDetail, 1, 1);
        _action = ActionButton("Connect", PrimaryClicked);
        _action.Margin = new Padding(12, 16, 0, 16);
        status.Controls.Add(_action, 2, 0);
        status.SetRowSpan(_action, 2);
        root.Controls.Add(Card(status), 0, 1);
        root.Controls.Add(_progressBar, 0, 2);

        var navigation = Grid([0, 0, 0, 0], [0]);
        navigation.ColumnStyles[3].SizeType = SizeType.Absolute;
        navigation.ColumnStyles[3].Width = 0;
        navigation.Padding = new Padding(0, 10, 0, 10);
        _tabs = [ActionButton("Overview", (_, _) => ShowPage(0)), ActionButton("Connection", (_, _) => ShowPage(1)), ActionButton("Updates", (_, _) => ShowPage(2))];
        foreach (var tab in _tabs) navigation.Controls.Add(tab);
        root.Controls.Add(navigation, 0, 3);
        _check = ActionButton("Check", CheckUpdateClicked);
        _update = ActionButton("Update", UpdateRuntimeClicked);
        _pages = [OverviewPage(), ConnectionPage(), UpdatesPage()];
        foreach (var page in _pages)
        {
            page.Dock = DockStyle.Top;
            _scroll.Controls.Add(page);
        }
        root.Controls.Add(_scroll, 0, 4);
        var footer = Grid([0, 114, 152], [0]);
        footer.Padding = new Padding(0, 8, 0, 0);
        footer.Controls.Add(_startWithWindowsCheckBox, 0, 0);
        footer.Controls.Add(ActionButton("Open logs", (_, _) => OpenLogs()), 1, 0);
        footer.Controls.Add(ActionButton("Manage devices", (_, _) => OpenLink(ManagerRelease.Devices)), 2, 0);
        root.Controls.Add(footer, 0, 5);
        Controls.Add(root);
        void FitWindow()
        {
            var scale = status.ColumnStyles[0].Width / 24F;
            int Px(int value) => (int)Math.Round(value * scale);
            var compact = ClientSize.Height < Px(570);
            root.SuspendLayout();
            root.Padding = compact ? new Padding(Px(12), Px(6), Px(12), Px(6)) : new Padding(Px(24), Px(10), Px(24), Px(12));
            root.RowStyles[0].Height = compact ? 0 : Px(62);
            root.RowStyles[1].Height = Px(compact ? 82 : 102);
            root.RowStyles[3].Height = Px(compact ? 46 : 62);
            status.Parent!.Padding = new Padding(Px(16), Px(compact ? 4 : 12), Px(16), Px(compact ? 4 : 12));
            navigation.Padding = new Padding(0, Px(compact ? 4 : 10), 0, Px(compact ? 4 : 10));
            navigation.ColumnStyles[3].Width = compact ? Px(146) : 0;
            _themes.Margin = compact ? new Padding(Px(3)) : new Padding(0, Px(12), 0, Px(12));
            if (compact && _themes.Parent != navigation) navigation.Controls.Add(_themes, 3, 0);
            if (!compact && _themes.Parent != header) header.Controls.Add(_themes, 1, 0);
            header.Visible = !compact;
            root.ResumeLayout(true);
        }
        ClientSizeChanged += (_, _) => { if (IsHandleCreated && WindowState != FormWindowState.Minimized) FitWindow(); };
        Shown += (_, _) => FitWindow();
        LoadSettings();
        _startWithWindowsCheckBox.Click += StartWithWindowsClicked;
        ShowPage(controller.HasSavedToken ? 0 : 1);
        _controller.Changed += ControllerChanged;
        ApplyTheme();
        Resize += (_, _) => { if (WindowState == FormWindowState.Minimized) Hide(); };
    }

    private Control OverviewPage()
    {
        var summary = Grid([136, 0], [48, 42, 42, 42, 42, 54]);
        var heading = Label("This computer", true);
        summary.Controls.Add(heading, 0, 0);
        summary.Controls.Add(Label(Environment.MachineName, true), 1, 0);
        Field(summary, 1, "Relay", _relay);
        Field(summary, 2, "Workspace", _workspace);
        Field(summary, 3, "Supervisor", _runtime);
        Field(summary, 4, "Manager", Label($"{ManagerRelease.Version}   /   Windows x64"));
        var hint = Label("Closing this window keeps Manager in the system tray. Disconnect to take this device offline.", muted: true);
        summary.Controls.Add(hint, 0, 5);
        summary.SetColumnSpan(hint, 2);
        return Card(summary, 300);
    }

    private Control ConnectionPage()
    {
        var fields = Grid([112, 0, 108], [30, 44, 38, 42, 42, 42, 42]);
        var heading = Label("Windows setup command", true);
        fields.Controls.Add(heading, 0, 0);
        fields.SetColumnSpan(heading, 3);
        _pasteConfigurationTextBox.PlaceholderText = "Copy from Manage devices, then paste here";
        _pasteConfigurationTextBox.KeyDown += (_, args) =>
        {
            if (args.Control && args.KeyCode == Keys.V)
            {
                args.SuppressKeyPress = true;
                PasteConfigurationClicked(this, EventArgs.Empty);
            }
        };
        _pasteConfigurationTextBox.TextChanged += (_, _) => TryApplyPastedConfiguration(true);
        fields.Controls.Add(_pasteConfigurationTextBox, 0, 1);
        fields.SetColumnSpan(_pasteConfigurationTextBox, 2);
        fields.Controls.Add(ActionButton("Paste", PasteConfigurationClicked), 2, 1);
        fields.Controls.Add(_pasteStateLabel, 0, 2);
        fields.SetColumnSpan(_pasteStateLabel, 3);
        Field(fields, 3, "Workspace", _workspaceTextBox, ActionButton("Browse…", BrowseWorkspace));
        Field(fields, 4, "Relay URL", _relayUrlTextBox);
        _tokenTextBox.PlaceholderText = _controller.HasSavedToken ? "Blank keeps saved registration" : "Filled by setup, or enter a token";
        _tokenTextBox.TextChanged += (_, _) => { if (!_isApplyingPaste) _parsed = null; };
        _showToken.CheckedChanged += (_, _) => _tokenTextBox.UseSystemPasswordChar = !_showToken.Checked;
        Field(fields, 5, "Device token", _tokenTextBox, _showToken);
        Field(fields, 6, "Local port", _portInput);
        return Card(fields, 308);
    }

    private Control UpdatesPage()
    {
        var updates = Grid([0], [146, 12, 136]);
        updates.Height = 294;
        var supervisor = Grid([0, 98, 98], [46, 0, 36]);
        supervisor.Controls.Add(_runtimeTitle, 0, 0);
        supervisor.Controls.Add(_check, 1, 0);
        supervisor.Controls.Add(_update, 2, 0);
        supervisor.Controls.Add(_runtimeUpdate, 0, 1);
        supervisor.SetColumnSpan(_runtimeUpdate, 3);
        var hint = Label("Updates restart the Supervisor after active tasks drain.", muted: true);
        supervisor.Controls.Add(hint, 0, 2);
        supervisor.SetColumnSpan(hint, 3);
        updates.Controls.Add(Card(supervisor), 0, 0);
        var manager = Grid([0, 184], [46, 0]);
        manager.Controls.Add(Label($"Windows Device Manager   /   {ManagerRelease.Version}", true), 0, 0);
        manager.Controls.Add(ActionButton("Manager releases", (_, _) => OpenLink(ManagerRelease.Downloads)), 1, 0);
        var instructions = Label("Download and run the Manager EXE to replace the tray app. Your device registration and Supervisor stay in place.", muted: true);
        manager.Controls.Add(instructions, 0, 1);
        manager.SetColumnSpan(instructions, 2);
        updates.Controls.Add(Card(manager), 0, 2);
        return updates;
    }

    private void ShowPage(int selected)
    {
        _showToken.Checked = false;
        _scroll.SuspendLayout();
        for (var index = 0; index < _pages.Length; index++)
        {
            _pages[index].Visible = index == selected;
            _tabs[index].SelectedTab = index == selected;
            _tabs[index].AccessibleDescription = index == selected ? "Selected" : null;
            _tabs[index].Invalidate();
        }
        _scroll.AutoScrollPosition = Point.Empty;
        _scroll.ResumeLayout(true);
    }

    private static TableLayoutPanel Grid(int[] columns, int[] rows)
    {
        var grid = new TableLayoutPanel { Dock = DockStyle.Fill, Margin = Padding.Empty, ColumnCount = columns.Length, RowCount = rows.Length };
        foreach (var width in columns) grid.ColumnStyles.Add(width == 0 ? new ColumnStyle(SizeType.Percent, 100) : new ColumnStyle(SizeType.Absolute, width));
        foreach (var height in rows) grid.RowStyles.Add(height == 0 ? new RowStyle(SizeType.Percent, 100) : new RowStyle(SizeType.Absolute, height));
        return grid;
    }

    private static Control Card(Control content, int height = 100)
    {
        var card = new ThemedPanel { Dock = DockStyle.Fill, Margin = Padding.Empty, Height = height };
        card.Controls.Add(content);
        return card;
    }

    private static void Field(TableLayoutPanel grid, int row, string name, Control value, Control? action = null)
    {
        grid.Controls.Add(Label(name, muted: true), 0, row);
        grid.Controls.Add(value, 1, row);
        if (action != null) grid.Controls.Add(action, 2, row);
        else grid.SetColumnSpan(value, grid.ColumnCount - 1);
    }

    private static TextBox Input(string name, bool masked = false) => new()
    {
        AccessibleName = name, UseSystemPasswordChar = masked, BorderStyle = BorderStyle.FixedSingle,
        Anchor = AnchorStyles.Left | AnchorStyles.Right, Margin = new Padding(0, 0, 6, 0)
    };

    private static ThemedButton ActionButton(string text, EventHandler handler)
    {
        var button = new ThemedButton { Text = text, Dock = DockStyle.Fill };
        button.Click += handler;
        return button;
    }

    private void OpenLink(Uri uri)
    {
        try { Process.Start(new ProcessStartInfo(uri.AbsoluteUri) { UseShellExecute = true }); }
        catch (Exception error) { MessageBox.Show(this, error.Message, "Could not open browser"); }
    }

    private static readonly Dictionary<string, string> Themes = new()
    {
        ["classic-light"] = "Classic · Light", ["classic-dark"] = "Classic · Dark",
        ["plum-light"] = "Plum · Light", ["plum-dark"] = "Plum · Dark"
    };

    private void ChooseTheme(object? sender, EventArgs args)
    {
        var menu = new ContextMenuStrip { ShowImageMargin = false, ShowCheckMargin = true, Renderer = new ManagerMenuRenderer(ManagerTheme.Get(_themeName)) };
        foreach (var (name, label) in Themes)
        {
            var item = new ToolStripMenuItem(label) { Checked = name == _themeName };
            item.Click += (_, _) => { _controller.SetTheme(name); _themeName = name; ApplyTheme(); };
            menu.Items.Add(item);
        }
        menu.Closed += (_, _) => menu.Dispose();
        menu.Show(_themes, new Point(0, _themes.Height));
    }

    private void ApplyTheme()
    {
        _themes.Text = Themes.GetValueOrDefault(_themeName, "Plum · Dark") + "   ▾";
        ManagerTheme.Apply(this, ManagerTheme.Get(_themeName));
        ApplyTitleBar();
        UpdateState();
    }

    private void StartWithWindowsClicked(object? sender, EventArgs args)
    {
        try { _controller.SetStartWithWindows(_startWithWindowsCheckBox.Checked); }
        catch (Exception error)
        {
            _startWithWindowsCheckBox.Checked = _controller.Settings.StartWithWindows;
            MessageBox.Show(this, error.Message, "Could not change startup");
        }
    }
    [DllImport("dwmapi.dll")]
    private static extern int DwmSetWindowAttribute(IntPtr window, int attribute, ref int value, int size);
    private void ApplyTitleBar()
    {
        if (!IsHandleCreated) return;
        var theme = ManagerTheme.Get(_themeName);
        var dark = theme.Background.GetBrightness() < .5 ? 1 : 0;
        DwmSetWindowAttribute(Handle, 20, ref dark, sizeof(int));
        var background = theme.Background.R | theme.Background.G << 8 | theme.Background.B << 16;
        var foreground = theme.Text.R | theme.Text.G << 8 | theme.Text.B << 16;
        DwmSetWindowAttribute(Handle, 35, ref background, sizeof(int));
        DwmSetWindowAttribute(Handle, 36, ref foreground, sizeof(int));
    }
    protected override void OnHandleCreated(EventArgs e) { base.OnHandleCreated(e); ApplyTitleBar(); }
    private static Label Label(string text, bool bold = false, bool muted = false) => new() { Text = text, Dock = DockStyle.Fill, AutoEllipsis = true, TextAlign = ContentAlignment.MiddleLeft, Margin = Padding.Empty, Tag = muted ? "muted" : null, Font = new Font("Segoe UI", 10F, bold ? FontStyle.Bold : FontStyle.Regular) };
    public async Task ApplyTokenAsync(string token)
    {
        _showToken.Checked = false;
        _parsed = null;
        _pasteConfigurationTextBox.Clear();
        _tokenTextBox.Text = token;
        await ConnectCurrentConfigurationAsync();
    }

    public void FocusSetupCommand()
    {
        ShowPage(1);
        _pasteConfigurationTextBox.Focus();
    }

    public void AllowCloseAndExit()
    {
        _allowClose = true;
        Close();
    }

    public static void OpenLogs()
    {
        AppPaths.EnsureDirectories();
        var target = File.Exists(AppPaths.RelayLogPath) ? AppPaths.RelayLogPath : AppPaths.LogPath;
        if (!File.Exists(target))
        {
            File.WriteAllText(target, string.Empty);
        }
        Process.Start(new ProcessStartInfo { FileName = target, UseShellExecute = true });
    }

    protected override void OnFormClosing(FormClosingEventArgs eventArgs)
    {
        if (!_allowClose && eventArgs.CloseReason == CloseReason.UserClosing)
        {
            eventArgs.Cancel = true;
            Hide();
            return;
        }
        base.OnFormClosing(eventArgs);
    }

    protected override void OnVisibleChanged(EventArgs args)
    {
        if (!Visible) _showToken.Checked = false;
        base.OnVisibleChanged(args);
    }

    private void LoadSettings()
    {
        _relayUrlTextBox.Text = _controller.Settings.RelayUrl;
        _workspaceTextBox.Text = _controller.Settings.WorkspaceRoot;
        _portInput.Value = Math.Clamp(_controller.Settings.SupervisorPort, (int)_portInput.Minimum, (int)_portInput.Maximum);
        _startWithWindowsCheckBox.Checked = _controller.Settings.StartWithWindows;
    }

    private async void PrimaryClicked(object? sender, EventArgs eventArgs)
    {
        if (_controller.State is SupervisorState.Running or SupervisorState.Starting)
        {
            DisconnectClicked(sender, eventArgs);
            return;
        }
        if (_pasteConfigurationTextBox.TextLength > 0 || (!_controller.HasSavedToken && _parsed is null && _tokenTextBox.TextLength == 0))
        {
            FocusSetupCommand();
            TryApplyPastedConfiguration(true);
            return;
        }
        await ConnectCurrentConfigurationAsync();
    }

    private void PasteConfigurationClicked(object? sender, EventArgs eventArgs)
    {
        try
        {
            if (!Clipboard.ContainsText())
            {
                _pasteStateLabel.ForeColor = ErrorColor;
                _pasteStateLabel.Text = "The clipboard does not contain text.";
                return;
            }
            _pasteConfigurationTextBox.Text = Clipboard.GetText(TextDataFormat.Text).ReplaceLineEndings(" ");
        }
        catch (Exception exception) when (exception is ExternalException or ThreadStateException)
        {
            _pasteStateLabel.ForeColor = ErrorColor;
            _pasteStateLabel.Text = "Clipboard access is unavailable. Paste into the box with Ctrl+V.";
        }
    }

    private void TryApplyPastedConfiguration(bool showErrors)
    {
        if (_isApplyingPaste || string.IsNullOrWhiteSpace(_pasteConfigurationTextBox.Text))
        {
            return;
        }
        if (!RelayConfigurationParser.TryParse(
                _pasteConfigurationTextBox.Text,
                out var configuration,
                out var error))
        {
            if (showErrors)
            {
                _pasteStateLabel.ForeColor = ErrorColor;
                _pasteStateLabel.Text = error;
            }
            return;
        }

        _isApplyingPaste = true;
        _showToken.Checked = false;
        _parsed = configuration;
        _relayUrlTextBox.Text = configuration!.RelayUrl;
        _tokenTextBox.Text = configuration.DeviceToken;
        if (configuration.SupervisorPort is { } port)
        {
            _portInput.Value = Math.Clamp(port, (int)_portInput.Minimum, (int)_portInput.Maximum);
        }

        _pasteConfigurationTextBox.Clear();
        _pasteConfigurationTextBox.ClearUndo();
        _isApplyingPaste = false;
        _pasteStateLabel.ForeColor = OnlineColor;
        _pasteStateLabel.Text = configuration.SetupCode is not null
            ? "Setup code ready. Connect to enroll this device."
            : configuration.AccountKey is not null
                ? "Account-bound configuration ready. Connect to continue."
                : "Device configuration ready. Connect to continue.";
    }

    private async void CheckUpdateClicked(object? sender, EventArgs eventArgs)
    {
        try
        {
            await _controller.CheckRemoteCodexUpdateAsync();
        }
        catch (Exception exception)
        {
            MessageBox.Show(this, AppLogger.Redact(exception.Message), "Update check failed", MessageBoxButtons.OK, MessageBoxIcon.Error);
        }
    }

    private async void UpdateRuntimeClicked(object? sender, EventArgs eventArgs)
    {
        try
        {
            await _controller.UpdateRemoteCodexAsync();
        }
        catch (Exception exception)
        {
            MessageBox.Show(this, AppLogger.Redact(exception.Message), "Update failed", MessageBoxButtons.OK, MessageBoxIcon.Error);
        }
    }

    private async Task ConnectCurrentConfigurationAsync()
    {
        try
        {
            var configuration = new DeviceConfiguration(
                _relayUrlTextBox.Text,
                _tokenTextBox.Text,
                _workspaceTextBox.Text,
                decimal.ToInt32(_portInput.Value),
                _parsed?.SetupCode, _parsed?.AccountKey, _parsed?.EnrollmentSecret, _parsed?.WebOrigin);
            await _controller.ConnectAsync(configuration, _startWithWindowsCheckBox.Checked);
            _showToken.Checked = false;
            _tokenTextBox.Clear();
            _tokenTextBox.ClearUndo();
            _parsed = null;
            _pasteStateLabel.Text = "Registration saved. Leave the token blank to reconnect.";
            _tokenTextBox.PlaceholderText = "Blank keeps saved registration";
            ShowPage(0);
        }
        catch (OperationCanceledException)
        {
            // The UI already reflects the cancelled setup state.
        }
        catch (Exception exception)
        {
            MessageBox.Show(this, AppLogger.Redact(exception.Message), "Connection failed", MessageBoxButtons.OK, MessageBoxIcon.Error);
        }
    }

    private async void DisconnectClicked(object? sender, EventArgs eventArgs)
    {
        try
        {
            await _controller.DisconnectAsync();
        }
        catch (Exception exception)
        {
            MessageBox.Show(this, AppLogger.Redact(exception.Message), "Disconnect failed", MessageBoxButtons.OK, MessageBoxIcon.Error);
        }
    }

    private void BrowseWorkspace(object? sender, EventArgs eventArgs)
    {
        using var dialog = new FolderBrowserDialog
        {
            Description = "Select the root folder Pockymoe can access",
            SelectedPath = Directory.Exists(_workspaceTextBox.Text)
                ? _workspaceTextBox.Text
                : Environment.GetFolderPath(Environment.SpecialFolder.UserProfile),
            ShowNewFolderButton = true,
        };
        if (dialog.ShowDialog(this) == DialogResult.OK)
        {
            _workspaceTextBox.Text = dialog.SelectedPath;
        }
    }

    private void ControllerChanged(object? sender, EventArgs eventArgs)
    {
        if (IsDisposed)
        {
            return;
        }
        if (InvokeRequired)
        {
            BeginInvoke(UpdateState);
        }
        else
        {
            UpdateState();
        }
    }

    private void UpdateState()
    {
        var busy = _controller.IsBusy;
        var running = _controller.State == SupervisorState.Running;
        var connected = running || _controller.State == SupervisorState.Starting;
        var palette = ManagerTheme.Get(_themeName);
        var (title, detail, color) = _controller.State switch
        {
            SupervisorState.Running => ("Online", "This computer is available through the Relay.", OnlineColor),
            SupervisorState.Starting => ("Connecting", _controller.Progress.Message, palette.Accent),
            SupervisorState.Error => ("Connection needs attention", _controller.LastError ?? _controller.Progress.Message, ErrorColor),
            SupervisorState.Stopped when _controller.HasSavedToken => ("Offline", "Connect using the saved registration on this computer.", palette.Muted),
            SupervisorState.Stopped => ("Set up this computer", "Open Manage devices and copy the Windows setup command.", palette.Accent),
            _ => ("Checking device…", "Waiting for the local Supervisor.", palette.Muted)
        };
        _statusTitle.Text = title;
        _statusDot.BackColor = color;
        _statusDetail.Text = busy && _controller.Progress.State == ProvisioningStepState.Running ? _controller.Progress.Message : detail;
        _progressBar.Visible = busy;
        _progressBar.Value = _controller.Progress.Percent;
        _action.Text = busy ? "Working…" : connected ? "Disconnect" : "Connect";
        _action.Primary = !connected;
        _action.Enabled = !busy && _controller.State != SupervisorState.Unknown;
        _action.Invalidate();
        _pages[1].Enabled = !busy && !connected;
        _startWithWindowsCheckBox.Checked = _controller.Settings.StartWithWindows;
        _startWithWindowsCheckBox.Enabled = !busy;
        _relay.Text = $"{_controller.Settings.RelayUrl}   ·   Local port {_controller.Settings.SupervisorPort}";
        _workspace.Text = _controller.Settings.WorkspaceRoot;
        var native = _controller.Runtime?.IsNative == true;
        _runtime.Text = native ? RuntimeState.ResolveNative()?.Version ?? _controller.CurrentRemoteCodexVersion
            : _controller.Runtime?.IsUsable == true ? "Legacy npm installation" : "Not installed";
        _runtimeTitle.Text = $"Supervisor   /   {_runtime.Text}";
        _runtimeUpdate.Text = running ? _controller.RuntimeUpdateMessage : "Connect this device to check for Supervisor updates.";
        _check.Enabled = !busy && running && native;
        _update.Enabled = _check.Enabled && !string.IsNullOrWhiteSpace(_controller.AvailableRemoteCodexVersion);
        _update.Primary = _update.Enabled;
    }

    protected override void OnShown(EventArgs e)
    {
        base.OnShown(e);
        var available = Screen.FromControl(this).WorkingArea;
        MinimumSize = new Size(Math.Min(MinimumSize.Width, available.Width - 16), Math.Min(MinimumSize.Height, available.Height - 16));
        Size = new Size(Math.Min(Width, available.Width - 16), Math.Min(Height, available.Height - 16));
    }
    protected override void Dispose(bool disposing)
    {
        if (disposing) _controller.Changed -= ControllerChanged;
        base.Dispose(disposing);
    }
}
