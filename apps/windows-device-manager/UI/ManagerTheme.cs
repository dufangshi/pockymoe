using System.Drawing.Drawing2D;

namespace RemoteCodex.DeviceManager.UI;

internal sealed record ManagerTheme(Color Background, Color Surface, Color Input, Color Text, Color Muted, Color Border, Color Accent, Color AccentText)
{
    private static Color Hex(string hex) => ColorTranslator.FromHtml(hex);
    public static ManagerTheme Classic { get; } = new(Hex("#f4f6f8"), Color.White, Hex("#f8fafb"), Hex("#162736"), Hex("#526273"), Hex("#d8e0e7"), Hex("#0768c8"), Color.White);
    public static void Apply(Control control, ManagerTheme theme)
    {
        control.ForeColor = theme.Text;
        control.BackColor = control.Parent?.BackColor ?? theme.Background;
        if (control is ThemedPanel panel) { panel.Theme = theme; panel.BackColor = theme.Surface; }
        if (control is ThemedButton button) { button.Theme = theme; button.BackColor = theme.Surface; }
        if (control is ThemedProgress progress) progress.Theme = theme;
        if (control is TextBox or NumericUpDown or ComboBox) control.BackColor = theme.Input;
        if (control is Label label && label.Tag as string == "muted") label.ForeColor = theme.Muted;
        foreach (Control child in control.Controls) Apply(child, theme);
        control.Invalidate();
    }
    internal static GraphicsPath Round(Rectangle bounds, int radius)
    {
        var path = new GraphicsPath(); var d = Math.Min(radius * 2, Math.Min(bounds.Width, bounds.Height));
        if (d <= 0) { path.AddRectangle(bounds); return path; }
        path.AddArc(bounds.X, bounds.Y, d, d, 180, 90);
        path.AddArc(bounds.Right - d, bounds.Y, d, d, 270, 90);
        path.AddArc(bounds.Right - d, bounds.Bottom - d, d, d, 0, 90);
        path.AddArc(bounds.X, bounds.Bottom - d, d, d, 90, 90); path.CloseFigure(); return path;
    }
}
internal sealed class BufferedGrid : TableLayoutPanel
{
    public BufferedGrid() { DoubleBuffered = true; ResizeRedraw = true; }
}
internal sealed class ThemedPanel : Panel
{
    public ManagerTheme Theme { get; set; } = ManagerTheme.Classic;
    public ThemedPanel() { DoubleBuffered = true; ResizeRedraw = true; Padding = new Padding(16, 12, 16, 12); }
    protected override void OnPaint(PaintEventArgs e)
    {
        base.OnPaint(e); e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
        using var path = ManagerTheme.Round(new Rectangle(1, 1, Width - 3, Height - 3), 10);
        using var pen = new Pen(Theme.Border, 1);
        e.Graphics.DrawPath(pen, path);
    }
}
internal sealed class ThemedButton : Button
{
    public ManagerTheme Theme { get; set; } = ManagerTheme.Classic;
    public bool Primary { get; set; }
    private bool _hover;
    protected override void OnMouseEnter(EventArgs args) { base.OnMouseEnter(args); _hover = true; Invalidate(); }
    protected override void OnMouseLeave(EventArgs args) { base.OnMouseLeave(args); _hover = false; Invalidate(); }
    public ThemedButton() { FlatStyle = FlatStyle.Flat; FlatAppearance.BorderSize = 0; DoubleBuffered = true; Cursor = Cursors.Hand; }
    protected override void OnPaint(PaintEventArgs e)
    {
        e.Graphics.Clear(Parent?.BackColor ?? Theme.Background);
        e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
        using var path = ManagerTheme.Round(new Rectangle(1, 1, Width - 3, Height - 3), 7);
        using var fill = new SolidBrush(Primary && Enabled ? Theme.Accent : Theme.Input);
        e.Graphics.FillPath(fill, path);
        using var border = new Pen(Focused && Primary ? Theme.AccentText : Focused || (_hover && Enabled) ? Theme.Accent : Theme.Border, Focused ? 2 : 1);
        e.Graphics.DrawPath(border, path);
        TextRenderer.DrawText(e.Graphics, Text, Font, ClientRectangle, !Enabled ? Theme.Muted : Primary ? Theme.AccentText : Theme.Text,
            TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.EndEllipsis);
    }
}

internal sealed class ThemedProgress : Control
{
    public ManagerTheme Theme { get; set; } = ManagerTheme.Classic;
    private int _value;
    public int Value { get => _value; set { _value = Math.Clamp(value, 0, 100); Invalidate(); } }
    public ThemedProgress() { DoubleBuffered = true; }
    protected override void OnPaint(PaintEventArgs e)
    {
        e.Graphics.Clear(Theme.Border);
        using var fill = new SolidBrush(Theme.Accent);
        e.Graphics.FillRectangle(fill, 0, 0, Width * Value / 100, Height);
    }
}

internal sealed class ManagerMenuRenderer(ManagerTheme theme) : ToolStripRenderer
{
    protected override void OnRenderToolStripBackground(ToolStripRenderEventArgs e)
    {
        using var brush = new SolidBrush(theme.Surface);
        e.Graphics.FillRectangle(brush, e.AffectedBounds);
    }
    protected override void OnRenderMenuItemBackground(ToolStripItemRenderEventArgs e)
    {
        using var brush = new SolidBrush(e.Item.Selected && e.Item.Enabled ? theme.Input : theme.Surface);
        e.Graphics.FillRectangle(brush, new Rectangle(Point.Empty, e.Item.Size));
    }
    protected override void OnRenderImageMargin(ToolStripRenderEventArgs e)
    {
        using var brush = new SolidBrush(theme.Surface);
        e.Graphics.FillRectangle(brush, e.AffectedBounds);
    }
    protected override void OnRenderItemCheck(ToolStripItemImageRenderEventArgs e)
    {
        using var pen = new Pen(theme.Accent, 2);
        var r = e.ImageRectangle;
        e.Graphics.DrawLines(pen, new Point[] { new Point(r.Left + 2, r.Top + r.Height / 2), new Point(r.Left + r.Width / 3, r.Bottom - 3), new Point(r.Right - 2, r.Top + 3) });
    }
    protected override void OnRenderToolStripBorder(ToolStripRenderEventArgs e)
    {
        using var pen = new Pen(theme.Border);
        e.Graphics.DrawRectangle(pen, 0, 0, e.ToolStrip.Width - 1, e.ToolStrip.Height - 1);
    }
    protected override void OnRenderSeparator(ToolStripSeparatorRenderEventArgs e)
    {
        using var pen = new Pen(theme.Border);
        e.Graphics.DrawLine(pen, 8, e.Item.Height / 2, e.Item.Width - 8, e.Item.Height / 2);
    }
    protected override void OnRenderItemText(ToolStripItemTextRenderEventArgs e)
    {
        e.TextColor = e.Item.Enabled ? theme.Text : theme.Muted;
        base.OnRenderItemText(e);
    }
}
