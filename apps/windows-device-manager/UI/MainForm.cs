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
    private readonly TextBox _relayUrlTextBox = Input(Local("Relay URL", "中继地址"));
    private readonly TextBox _tokenTextBox = Input("Device token", true);
    private readonly TextBox _workspaceTextBox = Input("Workspace folder");
    private readonly NumericUpDown _portInput = new() { Minimum = 1024, Maximum = 65535, AccessibleName = "Local port", Width = 100, Anchor = AnchorStyles.Left };
    private readonly Label _pasteStateLabel = Label(Local("The command is read locally and never executed.", "仅在本机读取配置，不执行命令。"), muted: true);
    private readonly Label _statusTitle = Label(Local("Checking device…", "检查设备中…"), true);
    private readonly Label _statusDetail = Label("", muted: true);
    private readonly Label _relay = Label(""), _workspace = Label("");
    private readonly Label _runtimeTitle = Label("", true), _runtimeUpdate = Label("", muted: true);
    private readonly Label _lastUpdate = Label("", muted: true);
    private readonly CheckBox _startWithWindowsCheckBox = new() { Text = Local("Start at sign-in", "登录时启动"), Dock = DockStyle.Fill };
    private readonly Panel _statusDot = new() { Size = new Size(12, 12), Anchor = AnchorStyles.Left };
    private readonly ThemedProgress _progressBar = new() { Dock = DockStyle.Fill, Margin = new Padding(0, 0, 0, 8), AccessibleRole = AccessibleRole.ProgressBar };
    private readonly ThemedButton _action, _update, _edit;
    private readonly Control[] _pages;
    private readonly Panel _scroll = new() { Dock = DockStyle.Fill, AutoScroll = true, Margin = Padding.Empty };
    private readonly CheckBox _showToken = new() { Text = Local("Show", "显示"), Dock = DockStyle.Fill };
    private ParsedRelayConfiguration? _parsed;
    private bool _allowClose, _isApplyingPaste;
    private static string Local(string english, string chinese) => System.Globalization.CultureInfo.CurrentUICulture.TwoLetterISOLanguageName == "zh" ? chinese : english;

    public MainForm(DeviceManagerController controller)
    {
        _controller = controller;
        Text = ProductManifest.ProductName;
        StartPosition = FormStartPosition.CenterScreen;
        AutoScaleMode = AutoScaleMode.Dpi;
        AutoScaleDimensions = new SizeF(96, 96);
        Font = new Font("Segoe UI", 10F);
        DoubleBuffered = true;
        ClientSize = new Size(660, 550);
        MinimumSize = new Size(560, 380);
        Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath) ?? SystemIcons.Application;
        var root = Grid([0], [84, 16, 0, 48]);
        root.Padding = new Padding(20, 8, 20, 12);
        var status = Grid([24, 0, 148], [34, 0]);
        _statusTitle.Font = new Font(Font.FontFamily, 14F, FontStyle.Bold);
        status.Controls.Add(_statusDot, 0, 0);
        status.Controls.Add(_statusTitle, 1, 0);
        status.Controls.Add(_statusDetail, 1, 1);
        _action = ActionButton(Local("Connect", "连接"), PrimaryClicked);
        _action.Margin = new Padding(12, 16, 0, 16);
        status.Controls.Add(_action, 2, 0);
        status.SetRowSpan(_action, 2);
        root.Controls.Add(status, 0, 0);
        root.Controls.Add(_progressBar, 0, 1);
        _edit = ActionButton("", ToggleConnection);
        _edit.Name = "connection";
        _update = ActionButton("", (sender, args) =>
        {
            if (_controller.AvailableRemoteCodexVersion != null) UpdateRuntimeClicked(sender, args);
            else CheckUpdateClicked(sender, args);
        });
        _update.Name = "update";
        _pages = [OverviewPage(), ConnectionPage()];
        foreach (var page in _pages)
        {
            page.Dock = DockStyle.Top;
            _scroll.Controls.Add(page);
        }
        root.Controls.Add(_scroll, 0, 2);
        var footer = Grid([0, 108, 110, 136], [0]);
        footer.Padding = new Padding(0, 6, 0, 0);
        footer.Controls.Add(_startWithWindowsCheckBox, 0, 0);
        footer.Controls.Add(_edit, 1, 0);
        footer.Controls.Add(ActionButton(Local("Logs", "打开日志"), (_, _) => OpenLogs()), 2, 0);
        footer.Controls.Add(ActionButton(Local("My devices", "管理设备"), (_, _) => OpenLink(ManagerRelease.Devices)), 3, 0);
        root.Controls.Add(footer, 0, 3);
        Controls.Add(root);
        LoadSettings();
        _startWithWindowsCheckBox.Click += StartWithWindowsClicked;
        ShowPage(controller.HasSavedToken ? 0 : 1);
        _controller.Changed += ControllerChanged;
        ManagerTheme.Apply(this, ManagerTheme.Classic);
        UpdateState();
        Resize += (_, _) => { if (WindowState == FormWindowState.Minimized) Hide(); };
    }

    private Control OverviewPage()
    {
        var body = Grid([0], [108, 12, 230]);
        body.Height = 350;
        var details = Grid([108, 0], [42, 42]);
        Field(details, 0, Local("Workspace", "工作目录"), _workspace);
        Field(details, 1, Local("Relay", "中继地址"), _relay);
        body.Controls.Add(Card(details), 0, 0);
        var versions = Grid([0, 170], [46, 50, 62, 48]);
        versions.Controls.Add(_runtimeTitle, 0, 0);
        versions.Controls.Add(_update, 1, 0);
        versions.Controls.Add(_runtimeUpdate, 0, 1);
        versions.SetColumnSpan(_runtimeUpdate, 2);
        versions.Controls.Add(_lastUpdate, 0, 2);
        var showDetails = ActionButton(Local("Update details", "更新详情"), (_, _) => ShowUpdateDetails());
        showDetails.Margin = new Padding(3, 10, 3, 10);
        versions.Controls.Add(showDetails, 1, 2);
        versions.Controls.Add(Label($"Device Manager    {ManagerRelease.Version}", true), 0, 3);
        versions.Controls.Add(ActionButton(Local("Manager releases", "管理器版本"), (_, _) => OpenLink(ManagerRelease.Downloads)), 1, 3);
        body.Controls.Add(Card(versions), 0, 2);
        return body;
    }

    private Control ConnectionPage()
    {
        var fields = Grid([112, 0, 108], [30, 44, 38, 42, 42, 42, 42]);
        var heading = Label(Local("Windows setup command", "Windows 设备配置命令"), true);
        fields.Controls.Add(heading, 0, 0);
        fields.SetColumnSpan(heading, 3);
        _pasteConfigurationTextBox.PlaceholderText = Local("Copy from Manage devices, then paste here", "从「管理设备」复制 Windows 命令，粘贴到这里");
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
        fields.Controls.Add(ActionButton(Local("Paste", "粘贴"), PasteConfigurationClicked), 2, 1);
        fields.Controls.Add(_pasteStateLabel, 0, 2);
        fields.SetColumnSpan(_pasteStateLabel, 3);
        Field(fields, 3, Local("Workspace", "工作目录"), _workspaceTextBox, ActionButton(Local("Browse…", "选择…"), BrowseWorkspace));
        Field(fields, 4, Local("Relay URL", "中继地址"), _relayUrlTextBox);
        _tokenTextBox.PlaceholderText = _controller.HasSavedToken ? Local("Blank keeps saved registration", "留空即可使用已保存的设备") : Local("Filled by setup, or enter a token", "粘贴命令后自动填写，也可手动输入");
        _tokenTextBox.TextChanged += (_, _) => { if (!_isApplyingPaste) _parsed = null; };
        _showToken.CheckedChanged += (_, _) => _tokenTextBox.UseSystemPasswordChar = !_showToken.Checked;
        Field(fields, 5, Local("Device token", "设备令牌"), _tokenTextBox, _showToken);
        Field(fields, 6, Local("Local port", "本机端口"), _portInput);
        return Card(fields, 308);
    }

    private void ToggleConnection(object? sender, EventArgs args) => ShowPage(_pages[1].Visible ? 0 : 1);

    private void ShowPage(int selected)
    {
        _showToken.Checked = false;
        _scroll.SuspendLayout();
        for (var index = 0; index < _pages.Length; index++)
        {
            _pages[index].Visible = index == selected;
        }
        _edit.Text = selected == 1 ? Local("Overview", "概览") : Local("Connection", "连接配置");
        _scroll.AutoScrollPosition = Point.Empty;
        _scroll.ResumeLayout(true);
        _scroll.Invalidate(true);
    }

    private static TableLayoutPanel Grid(int[] columns, int[] rows)
    {
        var grid = new BufferedGrid { Dock = DockStyle.Fill, Margin = Padding.Empty, ColumnCount = columns.Length, RowCount = rows.Length };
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
        var theme = ManagerTheme.Classic;
        var dark = theme.Background.GetBrightness() < .5 ? 1 : 0;
        DwmSetWindowAttribute(Handle, 20, ref dark, sizeof(int));
        var background = theme.Background.R | theme.Background.G << 8 | theme.Background.B << 16;
        var foreground = theme.Text.R | theme.Text.G << 8 | theme.Text.B << 16;
        DwmSetWindowAttribute(Handle, 35, ref background, sizeof(int));
        DwmSetWindowAttribute(Handle, 36, ref foreground, sizeof(int));
    }
    protected override void OnHandleCreated(EventArgs e) { base.OnHandleCreated(e); ApplyTitleBar(); }
    private static Label Label(string text, bool bold = false, bool muted = false) => new() { Text = text, UseMnemonic = false, Dock = DockStyle.Fill, AutoEllipsis = true, TextAlign = ContentAlignment.MiddleLeft, Margin = Padding.Empty, Tag = muted ? "muted" : null, Font = new Font("Segoe UI", 10F, bold ? FontStyle.Bold : FontStyle.Regular) };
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
        if (!_allowClose && eventArgs.CloseReason is CloseReason.UserClosing or CloseReason.TaskManagerClosing)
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
                _pasteStateLabel.Text = Local("The clipboard does not contain text.", "剪贴板中没有文字。");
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
        _pasteStateLabel.Text = Local("Configuration ready. Select Connect to continue.", "配置已读取，点击「连接」继续。");
    }

    private void ShowUpdateDetails(string? error = null)
    {
        using var dialog = new Form
        {
            Text = Local("Supervisor update details", "Supervisor 更新详情"), StartPosition = FormStartPosition.CenterParent,
            ShowInTaskbar = false, AutoScaleMode = AutoScaleMode.Dpi, AutoScaleDimensions = new SizeF(96, 96),
            ClientSize = new Size(650, 420), MinimumSize = new Size(440, 270), Font = Font, Padding = new Padding(14)
        };
        var root = Grid([0, 150, 110], [0, 48]);
        var details = _controller.Updates.Describe(_controller.CurrentRemoteCodexVersion);
        if (error != null && !details.Contains(error)) details = $"{error}\r\n\r\n{details}";
        var output = new TextBox { Multiline = true, ReadOnly = true, ScrollBars = ScrollBars.Vertical,
            Dock = DockStyle.Fill, Text = details, AccessibleName = dialog.Text, BorderStyle = BorderStyle.FixedSingle };
        root.Controls.Add(output, 0, 0);
        root.SetColumnSpan(output, 3);
        var copy = ActionButton(Local("Copy details", "复制详情"), (sender, _) =>
        {
            try { Clipboard.SetText(output.Text); ((Button)sender!).Text = Local("Copied", "已复制"); }
            catch (ExternalException) { output.Focus(); output.SelectAll(); }
        });
        root.Controls.Add(copy, 1, 1);
        var close = ActionButton(Local("Close", "关闭"), (_, _) => dialog.Close());
        root.Controls.Add(close, 2, 1);
        dialog.CancelButton = close;
        dialog.Controls.Add(root);
        ManagerTheme.Apply(dialog, ManagerTheme.Classic);
        dialog.Shown += (_, _) => output.Select(0, 0);
        dialog.ShowDialog(this);
    }

    private async void CheckUpdateClicked(object? sender, EventArgs eventArgs)
    {
        try
        {
            await _controller.CheckRemoteCodexUpdateAsync();
        }
        catch (Exception exception)
        {
            ShowUpdateDetails(AppLogger.Redact(exception.Message));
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
            ShowUpdateDetails(AppLogger.Redact(exception.Message));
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
            _tokenTextBox.PlaceholderText = Local("Blank keeps saved registration", "留空即可使用已保存的设备");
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
        var palette = ManagerTheme.Classic;
        var (title, detail, color) = _controller.State switch
        {
            SupervisorState.Running => (Local("Online", "在线"), Environment.MachineName, OnlineColor),
            SupervisorState.Starting => (Local("Connecting", "正在连接"), _controller.Progress.Message, palette.Accent),
            SupervisorState.Error => (Local("Connection needs attention", "连接异常"), _controller.LastError ?? _controller.Progress.Message, ErrorColor),
            SupervisorState.Stopped when _controller.HasSavedToken => (Local("Offline", "离线"), Local("Connect using the saved registration on this computer.", "可使用已保存的设备信息连接。"), palette.Muted),
            SupervisorState.Stopped => (Local("Set up this computer", "连接这台电脑"), Local("Open Manage devices and copy the Windows setup command.", "打开「管理设备」，复制 Windows 设备配置命令。"), palette.Accent),
            _ => (Local("Checking device…", "检查设备中…"), Local("Waiting for the local Supervisor.", "正在检测本机 Supervisor。"), palette.Muted)
        };
        _statusTitle.Text = title;
        _statusDot.BackColor = color;
        var progress = _controller.Progress;
        var updating = progress.State == ProvisioningStepState.Running && (busy || _controller.Updates.Job?.Active == true);
        _statusDetail.Text = updating ? Local(progress.Message, progress.Step switch
        {
            "checking" => "正在检查 GitHub 发布版本…", "resolving" => "正在查找最新 Windows 版本…",
            "preflight" => "正在核对本机版本与进程…", "launch" => "正在准备 Windows 更新…",
            "scheduled" => "正在启动更新进程…", "preparing" => "正在准备 Supervisor 更新…",
            "installing" => "正在安装 Windows 版本…", "restarting" => "正在重启 Supervisor…",
            "verifying" => "正在验证新版本与中继连接…", "completed" => "正在核对运行版本和设备连接…",
            _ => progress.Message
        }) : detail;
        _progressBar.Visible = updating;
        _progressBar.Value = progress.Percent;
        _progressBar.AccessibleName = _statusDetail.Text;
        _action.Text = busy ? Local("Working…", "处理中…") : connected ? Local("Disconnect", "断开连接") : Local("Connect", "连接");
        _action.Primary = !connected;
        _action.Enabled = !busy && _controller.State != SupervisorState.Unknown;
        _action.Invalidate();
        _pages[1].Enabled = !busy && !connected;
        _startWithWindowsCheckBox.Checked = _controller.Settings.StartWithWindows;
        _startWithWindowsCheckBox.Enabled = !busy;
        _relay.Text = $"{_controller.Settings.RelayUrl}   ·   {Local("Port", "端口")} {_controller.Settings.SupervisorPort}";
        _workspace.Text = _controller.Settings.WorkspaceRoot;
        var native = _controller.Runtime?.IsNative == true;
        var version = native ? _controller.CurrentRemoteCodexVersion : _controller.Runtime?.IsUsable == true ? "Legacy npm" : Local("Not installed", "未安装");
        var updates = _controller.Updates;
        _runtimeTitle.Text = $"Supervisor    {(running ? updates.Running ?? version : version)}";
        var target = _controller.AvailableRemoteCodexVersion;
        _runtimeUpdate.Text = updates.Latest is { } latest && updates.GitHub is { } github && github != latest
            ? Local(updates.Reason ?? $"Pockymoe {github} has no Windows build. Latest for Windows: {latest}.", $"Pockymoe {github} 未发布 Windows 版。Windows 最新可用版本为 {latest}。")
            : updates.Latest != null ? Local($"Latest for Windows: {updates.Latest}", $"Windows 最新可用版本为 {updates.Latest}。")
            : !running ? Local("Connect to check for Supervisor updates.", "连接设备后可检查 Supervisor 更新。")
            : _controller.RuntimeUpdateMessage.Length > 0 ? _controller.RuntimeUpdateMessage
            : target != null ? Local("Finish active tasks before upgrading.", "请在当前任务结束后更新。")
            : Local("Updates apply to this computer only.", "仅更新本机的 Supervisor。");
        _lastUpdate.ForeColor = updates.Error == null ? palette.Muted : Color.FromArgb(165, 47, 39);
        _lastUpdate.Text = updates.Error is { } problem
            ? (updates.Job?.Action == "restart" && updates.Failure == null ? Local("Last restart failed: ", "上次重启失败：") : Local("Last update failed: ", "上次更新失败：")) + problem
            : updating ? _statusDetail.Text
            : updates.Job?.Phase == "completed" ? Local("Last maintenance completed.", "上次维护已完成。")
            : Local("View the latest check and worker log.", "查看最近一次检查和更新进程日志。");
        _update.Text = target == null ? Local("Check for updates", "检查更新") : Local($"Update to {target}", $"更新到 {target}");
        _update.Enabled = !busy && running && native;
        _update.Primary = _update.Enabled && target != null;
        _update.Invalidate();
        _edit.Enabled = !busy && !connected;
        if (running && _pages[1].Visible) ShowPage(0);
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
