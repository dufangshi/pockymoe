using System.Text.Json;
using RemoteCodex.DeviceManager.Infrastructure;

namespace RemoteCodex.DeviceManager.Models;

internal sealed record MaintenanceJob(string Phase, string? Action, string? Target, string? Id, string? LogPath,
    string? Error, long UpdatedAt, int WorkerPid)
{
    public bool Active => Phase is "scheduled" or "preparing" or "installing" or "restarting" or "verifying";
    public bool Failed => Phase is "failed" or "rolled-back" or "rollback-failed";
    public string? Key => Id ?? LogPath;

    public static MaintenanceJob? Parse(JsonElement value)
    {
        if (value.ValueKind != JsonValueKind.Object) return null;
        string? Text(string field) => value.TryGetProperty(field, out var item) && item.ValueKind == JsonValueKind.String ? item.GetString() : null;
        if (Text("phase") is not { } phase) return null;
        return new(phase, Text("action"), Text("targetVersion"), Text("jobId"), Text("logPath"),
            Text("error") is { } error ? AppLogger.Redact(error) : null,
            value.TryGetProperty("updatedAt", out var time) && time.ValueKind == JsonValueKind.Number && time.TryGetInt64(out var stamp) ? stamp : 0,
            value.TryGetProperty("workerPid", out var worker) && worker.ValueKind == JsonValueKind.Number && worker.TryGetInt32(out var pid) ? pid : 0);
    }

    public static MaintenanceJob? FromStatus(JsonElement status) => status.TryGetProperty("job", out var job) ? Parse(job) : null;

    public bool Matches(string action, string target, string? expected, string? previous) =>
        (Action == null || Action == action) && (Target == null || Target == target)
        && (expected != null ? Key == expected : Key == null || Key != previous);
}
