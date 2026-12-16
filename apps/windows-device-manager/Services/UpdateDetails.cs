using System.Text;
using System.Text.Json;
using RemoteCodex.DeviceManager.Infrastructure;
using RemoteCodex.DeviceManager.Models;

namespace RemoteCodex.DeviceManager.Services;

internal sealed class UpdateDetails
{
    private readonly List<string> _events = [];
    public MaintenanceJob? Job { get; set; }
    public string? Running { get; set; }
    public string? Latest { get; private set; }
    public string? GitHub { get; private set; }
    public string? Reason { get; private set; }
    public string? Failure { get; private set; }
    public string? Error => Failure ?? (Job?.Failed == true ? Job.Error ?? Job.Phase : null);

    public void Begin()
    {
        Failure = null;
        _events.Clear();
    }

    public void Add(string message) => _events.Add($"{DateTime.Now:HH:mm:ss}  {AppLogger.Redact(message)}");

    public void Fail(string message)
    {
        Failure = AppLogger.Redact(message);
        Add(Failure);
    }

    public void Observe(JsonElement status, string? windowsVersion = null)
    {
        if (status.TryGetProperty("runningVersion", out var running)) Running = running.GetString();
        if (status.TryGetProperty("latestVersion", out var latest))
        {
            GitHub = status.TryGetProperty("githubLatestVersion", out var github) ? github.GetString() : latest.GetString();
            Latest = windowsVersion ?? latest.GetString();
        }
        Reason = status.TryGetProperty("reason", out var reason) && reason.GetString() is { } text ? AppLogger.Redact(text) : null;
        Job = MaintenanceJob.FromStatus(status) ?? Job;
    }

    public string Describe(string installed)
    {
        var lines = new List<string> { $"Device Manager  {ManagerRelease.Version}   ·   Windows x64",
            $"Supervisor  {Running ?? "—"}   ·   Installed  {installed}", $"Windows  {Latest ?? "—"}   ·   GitHub  {GitHub ?? "—"}" };
        if (Reason != null) lines.Add(Reason);
        if (Failure != null) lines.Add($"\r\nError: {Failure}");
        if (_events.Count > 0) lines.AddRange(["", .. _events]);
        if (Job is { } job)
        {
            lines.Add($"\r\nSupervisor {job.Action}  {job.Target}   ·   {job.Phase}");
            if (job.UpdatedAt is > 0 and <= 253402300799999) lines.Add(DateTimeOffset.FromUnixTimeMilliseconds(job.UpdatedAt).ToLocalTime().ToString("u"));
            if (job.Id != null) lines.Add($"Job  {job.Id}");
            if (job.WorkerPid > 0) lines.Add($"Worker PID  {job.WorkerPid}");
            if (job.Error != null) lines.Add(job.Error);
            if (job.LogPath != null) lines.Add(WorkerLog(job.LogPath));
        }
        return AppLogger.Redact(string.Join(Environment.NewLine, lines));
    }

    private static string WorkerLog(string path)
    {
        const string unavailable = "No local worker log available.";
        try
        {
            if (!Path.IsPathFullyQualified(path)) return unavailable;
            var directory = Path.GetFileName(Path.GetDirectoryName(path));
            if (directory == null || !directory.StartsWith("supervisor-", StringComparison.Ordinal)
                || !Guid.TryParseExact(directory[11..], "D", out _)) return unavailable;
            var folder = Path.Combine(RelaySupervisorService.UpdatesDirectory, directory);
            var file = Path.Combine(folder, "update.log");
            if (!string.Equals(file, path, StringComparison.OrdinalIgnoreCase) || File.GetAttributes(folder).HasFlag(FileAttributes.ReparsePoint)
                || File.GetAttributes(file).HasFlag(FileAttributes.ReparsePoint)) return unavailable;
            using var input = new FileStream(file, FileMode.Open, FileAccess.Read, FileShare.ReadWrite | FileShare.Delete);
            if (input.Length == 0) return $"{path}\r\nThe worker log is empty.";
            var first = input.ReadByte();
            var unicode = first == 0xff && input.ReadByte() == 0xfe;
            input.Position = Math.Max(0, input.Length - 65536) & ~1L;
            var truncated = input.Position > 0;
            using var reader = new StreamReader(input, unicode ? Encoding.Unicode : Encoding.UTF8);
            if (truncated) reader.ReadLine();
            return $"{path}\r\n{reader.ReadToEnd().ReplaceLineEndings()}";
        }
        catch (Exception error) when (error is IOException or UnauthorizedAccessException or ArgumentException or JsonException or NotSupportedException)
        {
            return unavailable;
        }
    }
}
