using RemoteCodex.DeviceManager.Infrastructure;
using RemoteCodex.DeviceManager.Models;

namespace RemoteCodex.DeviceManager.Services;

internal sealed class DeviceManagerController
{
    private readonly AppLogger _logger;
    private readonly RuntimeProvisioner _provisioner;
    private readonly RelaySupervisorService _supervisor;
    private readonly StartupRegistrationService _startup;
    private readonly SemaphoreSlim _operationLock = new(1, 1);

    public DeviceManagerController(
        AppLogger logger,
        RuntimeProvisioner provisioner,
        RelaySupervisorService supervisor,
        StartupRegistrationService startup)
    {
        _logger = logger;
        _provisioner = provisioner;
        _supervisor = supervisor;
        _startup = startup;
        Settings = LoadSettings();
        RelayConfiguration = RelayConfigurationSnapshot.Load(logger);
        Runtime = RuntimeState.Load(logger);
        Progress = new ProvisioningProgress("Ready", "Waiting for configuration.", ProvisioningStepState.Pending, 0);
    }

    public event EventHandler? Changed;

    public AppSettings Settings { get; private set; }
    public RelayConfigurationSnapshot RelayConfiguration { get; private set; }
    public RuntimeState? Runtime { get; private set; }
    public ProvisioningProgress Progress { get; private set; }
    public SupervisorState State { get; private set; } = SupervisorState.Unknown;
    public string? LastError { get; private set; }
    public bool IsBusy { get; private set; }
    public bool HasSavedToken => RelayConfiguration.HasToken;
    public string? AvailableRemoteCodexVersion { get; private set; }
    public UpdateDetails Updates { get; } = new();
    private bool _legacyUpdater;
    public string RuntimeUpdateMessage { get; private set; } = "";
    private bool RequiresNativeMigration => Runtime?.IsNative == true
        && !RuntimeProvisioner.SupportsNativeMaintenance(RuntimeState.ResolveNative()?.Version ?? Runtime.RemoteCodexVersion ?? "0.0.0");
    private const string NativeMigrationMessage = "Older runtime: Disconnect, then Connect to migrate safely.";
    public string CurrentRemoteCodexVersion => Runtime?.RemoteCodexVersion
        ?? ProductManifest.RemoteCodexVersion;

    public async Task InitializeAsync(CancellationToken cancellationToken = default)
    {
        if (Runtime?.IsUsable != true)
        {
            Runtime = await _provisioner.TryRecoverBundledRuntimeAsync(cancellationToken);
        }
        if (Runtime?.IsUsable == true && File.Exists(AppPaths.RelayConfigPath))
        {
            State = await _supervisor.GetStateAsync(Runtime, cancellationToken);
        }
        else
        {
            State = SupervisorState.Stopped;
        }
        Progress = State switch
        {
            SupervisorState.Running => new("Running", "Supervisor is connected to the Relay.", ProvisioningStepState.Complete, 100),
            SupervisorState.Starting => new("Connection", "Supervisor is reconnecting to the Relay…", ProvisioningStepState.Running, 80),
            _ => new("Ready", HasSavedToken ? "Saved registration is ready to connect." : "Waiting for a device setup command.", ProvisioningStepState.Pending, 0)
        };
        OfferBundledUpgrade();
        if (Runtime?.IsNative == true && HasSavedToken) Updates.Job = RelaySupervisorService.ReadJob();
        OnChanged();

        if (Settings.KeepOnline && HasSavedToken && Runtime?.IsNative == true && Runtime.IsUsable && State != SupervisorState.Running)
        {
            await MaintainConnectionAsync(cancellationToken);
        }
    }

    public async Task ConnectAsync(
        DeviceConfiguration configuration,
        bool startWithWindows,
        CancellationToken cancellationToken = default)
    {
        var errors = configuration.Validate(HasSavedToken);
        if (errors.Count > 0)
        {
            throw new ArgumentException(string.Join(Environment.NewLine, errors));
        }
        EnsureWorkspaceIsWritable(configuration.WorkspaceRoot);

        await _operationLock.WaitAsync(cancellationToken);
        try
        {
            SetBusy(true);
            LastError = null;
            State = SupervisorState.Starting;
            Report(new("Setup", "Preparing this Windows device...", ProvisioningStepState.Running, 2));

            if (RequiresNativeMigration && Runtime?.IsUsable == true
                && await _supervisor.GetStateAsync(Runtime, cancellationToken) != SupervisorState.Stopped)
                throw new InvalidOperationException("Disconnect this older Windows runtime before migrating. Device registration and history will be retained.");
            if (Runtime?.IsNative == true && !RequiresNativeMigration && Runtime.IsUsable && string.IsNullOrEmpty(configuration.DeviceToken) && string.IsNullOrEmpty(configuration.SetupCode))
            {
                if (!string.Equals(configuration.HttpRelayUrl, ConfigurationFromSettings().HttpRelayUrl, StringComparison.OrdinalIgnoreCase)
                    || configuration.SupervisorPort != Settings.SupervisorPort)
                    throw new InvalidOperationException("Paste a setup command to change device registration. Saved registration will not be overwritten.");
                await _supervisor.StartAsync(Runtime, configuration, cancellationToken);
            }
            else
            {
                if (Runtime is { IsNative: false, IsUsable: true }
                    && await _supervisor.GetStateAsync(Runtime, cancellationToken) == SupervisorState.Running)
                    throw new InvalidOperationException("Disconnect the legacy device before migrating. Its configuration and data will be retained.");
                if (string.IsNullOrEmpty(configuration.DeviceToken) && string.IsNullOrEmpty(configuration.SetupCode))
                    configuration = configuration with { DeviceToken = RelaySupervisorService.Saved("POCKYMOE_RELAY_AGENT_TOKEN") };
                Runtime = await _provisioner.SetupAsync(configuration, new Progress<ProvisioningProgress>(Report), cancellationToken);
            }

            await _supervisor.ConfigureWorkspaceAsync(configuration.WorkspaceRoot, cancellationToken);
            Settings = Settings with
            {
                RelayUrl = configuration.RelayUrl.Trim(),
                WorkspaceRoot = Path.GetFullPath(configuration.WorkspaceRoot.Trim()),
                SupervisorPort = configuration.SupervisorPort,
                StartWithWindows = startWithWindows,
                KeepOnline = true,
            };
            Settings.Save();
            _startup.SetEnabled(startWithWindows);
            RelayConfiguration = RelayConfigurationSnapshot.Load(_logger);
            State = SupervisorState.Running;
            OfferBundledUpgrade();
            Report(new("Running", "Relay Supervisor is running and maintaining the outbound tunnel.", ProvisioningStepState.Complete, 100));
            _logger.Info("Device connected successfully.");
        }
        catch (OperationCanceledException)
        {
            State = SupervisorState.Stopped;
            Report(new("Cancelled", "Setup was cancelled.", ProvisioningStepState.Pending, 0));
            throw;
        }
        catch (Exception exception)
        {
            LastError = AppLogger.Redact(exception.Message);
            State = SupervisorState.Error;
            Report(new("Failed", LastError, ProvisioningStepState.Failed, Progress.Percent));
            _logger.Error("Device connection failed", exception);
            throw;
        }
        finally
        {
            SetBusy(false);
            _operationLock.Release();
        }
    }

    public async Task DisconnectAsync(CancellationToken cancellationToken = default)
    {
        await _operationLock.WaitAsync(cancellationToken);
        try
        {
            SetBusy(true);
            LastError = null;
            if (Runtime?.IsUsable == true)
            {
                await _supervisor.StopAsync(Runtime, cancellationToken);
            }
            Settings = Settings with { KeepOnline = false };
            Settings.Save();
            State = SupervisorState.Stopped;
            Report(new("Offline", "This device is disconnected.", ProvisioningStepState.Pending, 0));
            _logger.Info("Device disconnected by the user.");
        }
        catch (Exception exception)
        {
            LastError = AppLogger.Redact(exception.Message);
            State = SupervisorState.Error;
            _logger.Error("Device disconnect failed", exception);
            throw;
        }
        finally
        {
            SetBusy(false);
            _operationLock.Release();
        }
    }

    private void OfferBundledUpgrade()
    {
        Updates.Running = null;
        AvailableRemoteCodexVersion = null;
        RuntimeUpdateMessage = RequiresNativeMigration ? NativeMigrationMessage : "";
        if (Runtime?.IsNative != true || RequiresNativeMigration || WindowsBundle.Release is not { } version
            || !RuntimeProvisioner.IsNewerVersion(version, CurrentRemoteCodexVersion)) return;
        _legacyUpdater = Version.Parse(CurrentRemoteCodexVersion) < new Version(0, 14, 28);
        AvailableRemoteCodexVersion = version;
    }

    public async Task CheckRemoteCodexUpdateAsync(CancellationToken cancellationToken = default)
    {
        await _operationLock.WaitAsync(cancellationToken);
        try
        {
            Updates.Begin();
            AvailableRemoteCodexVersion = null;
            RuntimeUpdateMessage = "Checking GitHub Releases…";
            SetBusy(true);
            UpdateStep("checking", RuntimeUpdateMessage, 10);

            if (Runtime?.IsNative != true) throw new InvalidOperationException("Migrate this legacy device using a setup command from the Devices page.");
            Runtime = RuntimeState.FromNative() ?? Runtime;
            if (RequiresNativeMigration)
            {
                RuntimeUpdateMessage = NativeMigrationMessage;
                Report(new("Check", RuntimeUpdateMessage, ProvisioningStepState.NeedsAction, 0));
                return;
            }
            var status = await _supervisor.ManagementAsync("/check", true, cancellationToken);
            Updates.Observe(status);
            if (status.TryGetProperty("canUpdate", out var allowed) && allowed.ValueKind == System.Text.Json.JsonValueKind.False)
                throw new InvalidOperationException(status.GetProperty("reason").GetString());
            var latestVersion = status.GetProperty("latestVersion").GetString()!;
            _legacyUpdater = !status.TryGetProperty("githubLatestVersion", out _) && WindowsBundle.Release != null;
            if (_legacyUpdater)
            {
                UpdateStep("resolving", "Finding the latest Windows build…", 50);
                latestVersion = (await RuntimeProvisioner.ResolveWindowsAsync(cancellationToken)).Version;
                Updates.Observe(status, latestVersion);
            }
            if (RuntimeProvisioner.IsNewerVersion(latestVersion, CurrentRemoteCodexVersion))
            {
                AvailableRemoteCodexVersion = latestVersion;
                RuntimeUpdateMessage = $"Pockymoe {latestVersion} is available.";
            }
            else
            {
                RuntimeUpdateMessage = $"No newer Windows build available for {CurrentRemoteCodexVersion}.";
            }
            RuntimeUpdateMessage = Updates.Reason ?? RuntimeUpdateMessage;
            Updates.Add(RuntimeUpdateMessage);
            _logger.Info("Pockymoe update check completed.");
            Report(new("Checked", RuntimeUpdateMessage, ProvisioningStepState.Complete, 100));
        }
        catch (Exception exception)
        {
            RuntimeUpdateMessage = $"Update check failed: {AppLogger.Redact(exception.Message)}";
            Updates.Fail(RuntimeUpdateMessage);
            _logger.Error("Pockymoe update check failed", exception);
            Report(new("Check", RuntimeUpdateMessage, ProvisioningStepState.Failed, Progress.Percent));
            throw;
        }
        finally
        {
            SetBusy(false);
            _operationLock.Release();
        }
    }

    private void UpdateStep(string step, string message, int percent)
    {
        if (Progress.Step == step && Progress.State == ProvisioningStepState.Running) return;
        Updates.Add(message);
        _logger.Info(message);
        Report(new(step, message, ProvisioningStepState.Running, percent));
    }

    private void ObserveJob(MaintenanceJob job)
    {
        Updates.Job = job;
        switch (job.Phase)
        {
            case "scheduled": UpdateStep(job.Phase, "Starting the update worker…", 25); break;
            case "preparing": UpdateStep(job.Phase, "Preparing the Supervisor update…", 35); break;
            case "installing": UpdateStep(job.Phase, "Installing the Windows release…", 50); break;
            case "restarting": UpdateStep(job.Phase, "Restarting Supervisor…", 70); break;
            case "verifying": UpdateStep(job.Phase, "Verifying the new Supervisor and Relay connection…", 85); break;
            case "completed": UpdateStep(job.Phase, "Confirming the running version and device connection…", 95); break;
        }
    }

    public async Task UpdateRemoteCodexAsync(CancellationToken cancellationToken = default)
    {
        if (Runtime?.IsNative != true || RequiresNativeMigration || string.IsNullOrEmpty(AvailableRemoteCodexVersion))
            throw new InvalidOperationException("Start a native device and check for updates first.");
        await _operationLock.WaitAsync(cancellationToken);
        try
        {
            Updates.Begin();
            LastError = null;
            SetBusy(true);
            UpdateStep("preflight", $"Checking Supervisor {CurrentRemoteCodexVersion} → {AvailableRemoteCodexVersion}…", 5);
            var previous = RelaySupervisorService.ReadJob();
            if (RelaySupervisorService.MaintenancePending(previous)) throw new InvalidOperationException("Supervisor maintenance is already in progress.");
            var health = await _supervisor.HealthAsync(cancellationToken);
            var previousPid = health.GetProperty("processId").GetInt32();
            Updates.Running = health.GetProperty("runningVersion").GetString();
            if (Updates.Running != CurrentRemoteCodexVersion || RuntimeState.ResolveNative()?.Version != CurrentRemoteCodexVersion)
                throw new InvalidOperationException("The running or installed Supervisor changed. Check for updates again.");
            UpdateStep("launch", _legacyUpdater ? "Verifying the bundled Supervisor and launching the worker…" : "Requesting the Windows update…", 15);
            var accepted = _legacyUpdater
                ? await _supervisor.UpgradeLegacyAsync(CurrentRemoteCodexVersion, cancellationToken)
                : await _supervisor.ManagementAsync("/update", true, cancellationToken);
            Updates.Observe(accepted);
            if (accepted.TryGetProperty("canUpdate", out var allowed) && allowed.ValueKind == System.Text.Json.JsonValueKind.False)
                throw new InvalidOperationException(accepted.GetProperty("reason").GetString());
            AvailableRemoteCodexVersion = accepted.GetProperty("latestVersion").GetString() ?? AvailableRemoteCodexVersion;
            if (AvailableRemoteCodexVersion != CurrentRemoteCodexVersion)
            {
                State = SupervisorState.Starting;
                await _supervisor.WaitForMaintenanceAsync(accepted, "update", AvailableRemoteCodexVersion, previousPid, previous?.Key, ObserveJob, cancellationToken);
            }
            Runtime = RuntimeState.FromNative() ?? Runtime;
            Runtime.Save();
            Updates.Running = CurrentRemoteCodexVersion;
            AvailableRemoteCodexVersion = null;
            State = SupervisorState.Running;
            RuntimeUpdateMessage = $"Pockymoe {CurrentRemoteCodexVersion} is running.";
            Updates.Add(RuntimeUpdateMessage);
            Report(new("Updated", RuntimeUpdateMessage, ProvisioningStepState.Complete, 100));
        }
        catch (Exception e)
        {
            LastError = AppLogger.Redact(e.Message); RuntimeUpdateMessage = LastError;
            Updates.Fail(LastError);
            _logger.Error("Supervisor update failed", e);
            AvailableRemoteCodexVersion = null;
            Runtime = RuntimeState.FromNative() ?? Runtime;
            Updates.Running = null;
            try
            {
                var health = await _supervisor.HealthAsync(CancellationToken.None);
                Updates.Running = health.GetProperty("runningVersion").GetString();
                State = health.GetProperty("relayConnected").GetBoolean() ? SupervisorState.Running : SupervisorState.Starting;
                Updates.Add($"Running {Updates.Running}, PID {health.GetProperty("processId")}, Relay {State}.");
            }
            catch (Exception probeError) { Updates.Add(probeError.Message); State = SupervisorState.Unknown; }
            Report(new("Update", LastError, ProvisioningStepState.Failed, Progress.Percent));
            throw;
        }
        finally { SetBusy(false); _operationLock.Release(); }
    }

    public async Task MaintainConnectionAsync(CancellationToken cancellationToken = default)
    {
        if (IsBusy || !Settings.KeepOnline || !HasSavedToken || Runtime?.IsUsable != true || !Runtime.IsNative)
        {
            return;
        }

        if (!await _operationLock.WaitAsync(0, cancellationToken))
        {
            return;
        }

        try
        {
            var current = RuntimeState.FromNative();
            if (current != null && current.RemoteCodexVersion != CurrentRemoteCodexVersion)
            {
                Runtime = current;
                OfferBundledUpgrade();
                OnChanged();
            }
            var journal = RelaySupervisorService.ReadJob();
            if (journal != null && journal != Updates.Job && (Updates.Job?.UpdatedAt ?? 0) <= journal.UpdatedAt)
            {
                Updates.Job = journal;
                OnChanged();
            }
            if (RelaySupervisorService.MaintenancePending(journal))
            {
                State = SupervisorState.Starting;
                ObserveJob(journal!);
                return;
            }
            var state = await _supervisor.GetStateAsync(Runtime, cancellationToken);
            if (state == SupervisorState.Starting || state == SupervisorState.Unknown)
            {
                if (State != state)
                {
                    State = state;
                    Report(new("Connection", state == SupervisorState.Starting ? "Supervisor is reconnecting to the Relay…" : "Waiting for the local Supervisor to respond…", ProvisioningStepState.Running, 80));
                }
                return;
            }
            if (state == SupervisorState.Running)
            {
                if (State != SupervisorState.Running)
                {
                    State = SupervisorState.Running;
                    LastError = null;
                    OnChanged();
                }
                return;
            }

            if (RequiresNativeMigration)
            {
                State = SupervisorState.Stopped; RuntimeUpdateMessage = NativeMigrationMessage;
                Report(new("Ready", "Connect to migrate the saved Windows device.", ProvisioningStepState.Pending, 0));
                return;
            }
            State = SupervisorState.Starting;
            Report(new("Reconnect", "The Supervisor stopped; reconnecting...", ProvisioningStepState.Running, 90));
            var configuration = new DeviceConfiguration(
                Settings.RelayUrl,
                string.Empty,
                Settings.WorkspaceRoot,
                Settings.SupervisorPort);
            await _supervisor.StartAsync(Runtime, configuration, cancellationToken);
            State = SupervisorState.Running;
            LastError = null;
            Report(new("Running", "Relay Supervisor is running and maintaining the outbound tunnel.", ProvisioningStepState.Complete, 100));
            _logger.Info("Device connection was restored automatically.");
        }
        catch (Exception exception)
        {
            State = SupervisorState.Error;
            LastError = AppLogger.Redact(exception.Message);
            _logger.Error("Automatic reconnect failed", exception);
            OnChanged();
        }
        finally
        {
            _operationLock.Release();
        }
    }

    public void SetStartWithWindows(bool enabled)
    {
        _startup.SetEnabled(enabled);
        Settings = Settings with { StartWithWindows = enabled };
        Settings.Save();
        OnChanged();
    }

    public async Task StopForExitAsync(CancellationToken cancellationToken = default)
    {
        await _operationLock.WaitAsync(cancellationToken);
        try
        {
            if (Runtime?.IsUsable == true)
            {
                await _supervisor.StopAsync(Runtime, cancellationToken);
            }
            State = SupervisorState.Stopped;
            OnChanged();
        }
        finally
        {
            _operationLock.Release();
        }
    }

    private AppSettings LoadSettings()
    {
        var hasSettings = File.Exists(AppPaths.SettingsPath);
        var settings = AppSettings.Load(_logger);
        var relay = RelayConfigurationSnapshot.Load(_logger);
        if (hasSettings)
        {
            return settings with
            {
                RelayUrl = relay.RelayUrl ?? settings.RelayUrl,
                WorkspaceRoot = relay.WorkspaceRoot ?? settings.WorkspaceRoot,
                SupervisorPort = relay.SupervisorPort ?? settings.SupervisorPort,
                StartWithWindows = _startup.IsEnabled()
            };
        }

        return settings with
        {
            RelayUrl = relay.RelayUrl ?? settings.RelayUrl,
            WorkspaceRoot = relay.WorkspaceRoot ?? settings.WorkspaceRoot,
            SupervisorPort = relay.SupervisorPort ?? settings.SupervisorPort,
            StartWithWindows = _startup.IsEnabled() || settings.StartWithWindows,
            KeepOnline = relay.HasToken,
        };
    }

    private DeviceConfiguration ConfigurationFromSettings() => new(
        Settings.RelayUrl,
        string.Empty,
        Settings.WorkspaceRoot,
        Settings.SupervisorPort);

    private static void EnsureWorkspaceIsWritable(string workspaceRoot)
    {
        var fullPath = Path.GetFullPath(workspaceRoot.Trim());
        Directory.CreateDirectory(fullPath);
        var probePath = Path.Combine(fullPath, $".remote-codex-write-test-{Environment.ProcessId}");
        try
        {
            File.WriteAllText(probePath, string.Empty);
        }
        catch (Exception exception)
        {
            throw new InvalidOperationException($"Workspace root is not writable: {fullPath}", exception);
        }
        finally
        {
            File.Delete(probePath);
        }
    }

    private void Report(ProvisioningProgress progress)
    {
        Progress = progress;
        OnChanged();
    }

    private void SetBusy(bool busy)
    {
        IsBusy = busy;
        OnChanged();
    }

    private void OnChanged() => Changed?.Invoke(this, EventArgs.Empty);
}
