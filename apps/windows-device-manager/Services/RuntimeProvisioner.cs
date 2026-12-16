using System.Security.Cryptography;
using System.Text.Json;
using System.Text.RegularExpressions;
using RemoteCodex.DeviceManager.Infrastructure;
using RemoteCodex.DeviceManager.Models;

namespace RemoteCodex.DeviceManager.Services;

internal sealed class RuntimeProvisioner(AppLogger logger, ProcessRunner runner)
{
    private static readonly HttpClient Client = CreateClient();
    private static HttpClient CreateClient()
    {
        var client = new HttpClient { Timeout = TimeSpan.FromMinutes(10) };
        client.DefaultRequestHeaders.UserAgent.ParseAdd($"Pockymoe-DeviceManager/{ManagerRelease.Version}");
        return client;
    }
    private const string WindowsAsset = "remote-codex-win32-x64-msvc-cli.exe";

    internal static string? SelectWindowsRelease(JsonElement releases, Version ceiling)
    {
        Version? selected = null;
        foreach (var release in releases.EnumerateArray())
        {
            if (release.GetProperty("draft").GetBoolean() || release.GetProperty("prerelease").GetBoolean()) continue;
            var tag = release.GetProperty("tag_name").GetString() ?? "";
            if (!Regex.IsMatch(tag, @"^v[0-9]+\.[0-9]+\.[0-9]+\z") || !Version.TryParse(tag[1..], out var version)
                || version > ceiling || version <= selected || !SupportsNativeMaintenance(tag[1..])) continue;
            var names = release.GetProperty("assets").EnumerateArray().Select(asset => asset.GetProperty("name").GetString()).ToHashSet();
            if (names.Contains(WindowsAsset) && names.Contains("SHA256SUMS") && names.Contains("remote-codex-web.zip")) selected = version;
        }
        return selected?.ToString();
    }

    internal static async Task<(string Version, string Checksum)> ResolveWindowsAsync(CancellationToken cancellationToken)
    {
        var raw = (await Client.GetStringAsync($"{ProductManifest.ReleaseRepository}/releases/latest/download/runtime-version.txt", cancellationToken)).Trim();
        if (!Regex.IsMatch(raw, @"^[0-9]+\.[0-9]+\.[0-9]+$") || !Version.TryParse(raw, out _))
            throw new InvalidOperationException("GitHub returned an invalid runtime version.");
        if (!SupportsNativeMaintenance(raw))
            throw new InvalidOperationException($"Windows requires Pockymoe {ProductManifest.MinimumNativeRuntimeVersion} or newer. Retry after GitHub latest has refreshed.");
        Task<string> ReadSums(string version) => Client.GetStringAsync($"{ProductManifest.ReleaseRepository}/releases/download/v{version}/SHA256SUMS", cancellationToken);
        var sums = await ReadSums(raw);
        if (sums.Contains(WindowsAsset, StringComparison.Ordinal)) return (raw, Checksum(sums, WindowsAsset));
        for (var page = 1; page <= 5; page++)
        {
            var url = $"https://api.github.com/repos/dufangshi/pockymoe/releases?per_page=20&page={page}";
            using var releases = JsonDocument.Parse(await Client.GetStringAsync(url, cancellationToken));
            var version = SelectWindowsRelease(releases.RootElement, Version.Parse(raw));
            if (version != null) return (version, Checksum(await ReadSums(version), WindowsAsset));
            if (releases.RootElement.GetArrayLength() < 20) break;
        }
        throw new InvalidOperationException($"No supported Windows x64 build found up to Pockymoe {raw}.");
    }
    public async Task<RuntimeState?> TryRecoverBundledRuntimeAsync(CancellationToken cancellationToken)
    {
        var current = RuntimeState.FromNative();
        if (current == null && !File.Exists(AppPaths.NativeCurrentPath) && !File.Exists(AppPaths.RelayConfigPath) && WindowsBundle.Release != null)
        {
            var files = await WindowsBundle.StageAsync(runner, cancellationToken);
            var temporary = AppPaths.NativeCurrentPath + $".{Environment.ProcessId}.tmp";
            await File.WriteAllTextAsync(temporary, JsonSerializer.Serialize(files, RuntimeState.JsonOptions), cancellationToken);
            File.Move(temporary, AppPaths.NativeCurrentPath);
            current = RuntimeState.FromNative();
        }
        return current;
    }
    public static bool IsNewerVersion(string candidate, string current) => Version.TryParse(candidate, out var a) && Version.TryParse(current, out var b) && a > b;

    internal static bool SupportsNativeMaintenance(string version) => Version.TryParse(version, out var parsed)
        && parsed >= Version.Parse(ProductManifest.MinimumNativeRuntimeVersion);

    internal static string Checksum(string text, string asset)
    {
        var matches = Regex.Matches(text, $@"(?m)^([0-9a-fA-F]{{64}})\s+\*?{Regex.Escape(asset)}\s*$");
        if (matches.Count != 1) throw new InvalidOperationException("Missing or ambiguous runtime checksum.");
        return matches[0].Groups[1].Value.ToLowerInvariant();
    }
    public async Task<RuntimeState> SetupAsync(DeviceConfiguration configuration,
        IProgress<ProvisioningProgress> progress, CancellationToken cancellationToken, bool legacyFixture = false)
    {
        AppPaths.EnsureDirectories();
        progress.Report(new("GitHub", "Checking the current native release…", ProvisioningStepState.Running, 8));
        var installed = RuntimeState.ResolveNative();
        var bundled = WindowsBundle.Release is { } release && !legacyFixture && (installed == null || !IsNewerVersion(installed.Version, release))
            ? await WindowsBundle.StageAsync(runner, cancellationToken) : null;
        var (version, sum) = bundled != null ? (bundled.Version, "") : legacyFixture && AppPaths.IsTestEnvironment
            ? ("0.13.45", Checksum(await Client.GetStringAsync($"{ProductManifest.ReleaseRepository}/releases/download/v0.13.45/SHA256SUMS", cancellationToken), WindowsAsset))
            : await ResolveWindowsAsync(cancellationToken);
        if (installed is not null && IsNewerVersion(installed.Version, version))
            throw new InvalidOperationException("The installed runtime is newer than the available Windows build. Automatic downgrade is disabled.");
        var baseUrl = $"{ProductManifest.ReleaseRepository}/releases/download/v{version}";
        var stage = Path.Combine(AppPaths.DownloadsRoot, Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(stage);
        try
        {
            var binary = bundled?.Executable ?? Path.Combine(stage, "pockymoe.exe");
            if (bundled == null)
            {
                progress.Report(new("Download", $"Downloading Pockymoe {version}…", ProvisioningStepState.Running, 25));
                using var response = await Client.GetAsync($"{baseUrl}/{WindowsAsset}", HttpCompletionOption.ResponseHeadersRead, cancellationToken);
                response.EnsureSuccessStatusCode();
                await using (var stream = File.Create(binary)) await response.Content.CopyToAsync(stream, cancellationToken);
                await using var download = File.OpenRead(binary);
                if (Convert.ToHexString(await SHA256.HashDataAsync(download, cancellationToken)).ToLowerInvariant() != sum)
                    throw new InvalidOperationException("Runtime checksum mismatch. Nothing was installed.");
            }
            var actual = await runner.RunAsync(binary, ["version"], TimeSpan.FromSeconds(15), cancellationToken: cancellationToken);
            if (!actual.Success || actual.StandardOutput.Trim() != version) throw new InvalidOperationException("Downloaded runtime version mismatch.");
            progress.Report(new("Setup", "Installing the verified runtime and Web UI…", ProvisioningStepState.Running, 60));
            var args = new List<string> { "setup", "--relay", configuration.HttpRelayUrl, "--port", configuration.SupervisorPort.ToString() };
            if (configuration.SetupCode is { Length: > 0 } code) args.AddRange(["--code", code]);
            else args.AddRange(["--token", configuration.DeviceToken]);
            if (configuration.AccountKey is { Length: > 0 } key) args.AddRange(["--account-key", key]);
            if (configuration.WebOrigin is { Length: > 0 } origin) args.AddRange(["--web-origin", origin]);
            var env = new Dictionary<string, string?>
            {
                ["POCKYMOE_ENROLL_SECRET"] = configuration.EnrollmentSecret,
                ["WORKSPACE_ROOT"] = configuration.WorkspaceRoot,
                ["HOME"] = AppPaths.UserHome,
                ["USERPROFILE"] = AppPaths.UserHome
            };
            var previousLaunchers = WindowsSupervisorLauncher.PendingLaunchers();
            using var setupCancellation = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
            var setup = runner.RunAsync(binary, args, TimeSpan.FromMinutes(3), env, cancellationToken: setupCancellation.Token);
            try
            {
                while (!setup.IsCompleted)
                {
                    await Task.WhenAny(setup, Task.Delay(1000, cancellationToken));
                    cancellationToken.ThrowIfCancellationRequested();
                    if (!setup.IsCompleted && WindowsSupervisorLauncher.TryRecoverSetup(version, previousLaunchers, logger))
                        progress.Report(new("Connection", "Runtime installed. Starting the Supervisor and waiting for the Relay connection…", ProvisioningStepState.Running, 85));
                }
            }
            catch
            {
                setupCancellation.Cancel();
                try { await setup; } catch { }
                throw;
            }
            var result = await setup;
            if (!result.Success) throw new InvalidOperationException("Native setup failed. " + AppLogger.Redact(result.CombinedOutput));
            var runtime = RuntimeState.FromNative() ?? throw new InvalidOperationException("Native setup did not produce a valid installation.");
            runtime.Save();
            logger.Info("Native setup completed.");
            return runtime;
        }
        finally { Directory.Delete(stage, true); }
    }
}
