using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Text.Json;
using RemoteCodex.DeviceManager.Models;
using RemoteCodex.DeviceManager.Services;
using RemoteCodex.DeviceManager.UI;

namespace RemoteCodex.DeviceManager.Infrastructure;

internal static class SelfTest
{
    private static JsonElement FailedUpdate(string? logPath = null) => JsonSerializer.SerializeToElement(new
    {
        runningVersion = "0.14.40", latestVersion = "0.14.40", githubLatestVersion = "0.14.43", canUpdate = true,
        reason = "Pockymoe 0.14.43 has no Windows build, and no Windows build is newer than 0.14.40.",
        job = new { phase = "failed", action = "update", targetVersion = "0.14.40", jobId = "previous", logPath,
            error = "The independent native update worker stopped unexpectedly. Check its log before retrying." }
    });

    private static void Require(bool passed, string message) { if (!passed) throw new InvalidOperationException(message); }
    public static async Task<int> RunAsync()
    {
        try
        {
            Require(AppPaths.IsTestEnvironment, "Self-tests require an isolated test root.");
            AppPaths.EnsureDirectories(); Directory.CreateDirectory(AppPaths.RelayDataRoot);
            var current = "$env:POCKYMOE_ENROLL_SECRET='synthetic-enroll'; try { & ([scriptblock]::Create('unused')) -Relay 'https://relay.example.test' -Token 'synthetic-token' -Port 45680 -WebOrigin 'https://web.example.test' -AccountKey 'synthetic-account' } finally { Remove-Item Env:POCKYMOE_ENROLL_SECRET }";
            Require(RelayConfigurationParser.TryParse(current, out var parsed, out _) && parsed is { EnrollmentSecret: "synthetic-enroll", AccountKey: "synthetic-account", DeviceToken: "synthetic-token", SupervisorPort: 45680, WebOrigin: "https://web.example.test" }, "Current account-bound setup command");
            Require(RelayConfigurationParser.TryParse("$env:REMOTE_CODEX_RELAY_SERVER_URL='wss://relay.example.test'; $env:REMOTE_CODEX_RELAY_AGENT_TOKEN='rcd_synthetic'; $env:REMOTE_CODEX_RELAY_SUPERVISOR_PORT='45680'", out parsed, out _) && parsed?.RelayUrl == "https://relay.example.test", "Legacy setup command");
            Require(RelayConfigurationParser.TryParse("pockymoe setup --relay https://relay.example.test --code synthetic-code --port 45680", out parsed, out _) && parsed?.SetupCode == "synthetic-code", "Setup code parsing");
            Require(!RelayConfigurationParser.TryParse("setup -Relay 'https://relay.example.test' -Token a -Code b", out _, out _), "Ambiguous credentials rejected");
            Require(!RelayConfigurationParser.TryParse("setup -Relay 'https://relay.example.test' -Token a -AccountKey b", out _, out _), "Incomplete account binding rejected");
            Require(!RuntimeProvisioner.SupportsNativeMaintenance("0.13.2") && RuntimeProvisioner.SupportsNativeMaintenance("0.13.3") && RuntimeProvisioner.SupportsNativeMaintenance("0.14.0"), "Broken older Windows maintenance requires migration");
            static object Release(string tag, bool draft = false, bool prerelease = false, bool complete = true) => new
            {
                tag_name = tag, draft, prerelease,
                assets = new[] { "remote-codex-win32-x64-msvc-cli.exe", "SHA256SUMS", "remote-codex-web.zip" }
                    .Take(complete ? 3 : 2).Select(name => new { name })
            };
            var releases = JsonSerializer.SerializeToElement(new[] {
                Release("windows-device-manager-v9.9.9"), Release("v0.14.11", draft: true), Release("v0.14.12", prerelease: true),
                Release("v0.14.13", complete: false), Release("v0.14.14"), Release("v0.14.10"), Release("v0.14.9"), Release("v0.13.2")
            });
            Require(RuntimeProvisioner.SelectWindowsRelease(releases, new Version("0.14.13")) == "0.14.10", "Newest complete stable Windows build");
            Require(RuntimeProvisioner.SelectWindowsRelease(releases, new Version("0.13.2")) == null, "No supported Windows build");
            var sum = new string('a', 64); Require(RuntimeProvisioner.Checksum(sum + "  remote-codex-win32-x64-msvc-cli.exe\n", "remote-codex-win32-x64-msvc-cli.exe") == sum, "Checksum parsing");
            try { RuntimeProvisioner.Checksum(sum + "  binary\n" + sum + "  binary\n", "binary"); throw new Exception("Duplicate checksum accepted"); } catch (InvalidOperationException) { }
            Require(RuntimeProvisioner.IsNewerVersion("0.13.2", "0.12.77") && !RuntimeProvisioner.IsNewerVersion("0.12.77", "0.13.2"), "Version ordering");
            var release = Path.Combine(AppPaths.NativeRoot, "releases", "9.1.0"); Directory.CreateDirectory(Path.Combine(release, "web"));
            File.WriteAllText(Path.Combine(release, "web", "index.html"), "fixture"); File.WriteAllText(Path.Combine(release, "pockymoe.exe"), "fixture");
            var installed = new NativeInstallation("9.1.0", Path.Combine(release, "pockymoe.exe"), Path.Combine(release, "web"));
            File.WriteAllText(AppPaths.NativeCurrentPath, JsonSerializer.Serialize(installed, RuntimeState.JsonOptions));
            Require(RuntimeState.FromNative()?.RemoteCodexVersion == "9.1.0", "Native current discovery");
            File.WriteAllText(AppPaths.NativeCurrentPath, JsonSerializer.Serialize(installed with { Executable = Environment.ProcessPath! }, RuntimeState.JsonOptions));
            Require(RuntimeState.ResolveNative() is null, "Unmanaged executable rejected");
            File.WriteAllText(AppPaths.NativeCurrentPath, JsonSerializer.Serialize(installed, RuntimeState.JsonOptions));
            var runner = new ProcessRunner(new AppLogger());
            await TestWindowsSetupRecoveryAsync(installed);
            var service = new RelaySupervisorService(runner, new AppLogger());
            var tcp = new TcpListener(IPAddress.Loopback, 0); tcp.Start(); var port = ((IPEndPoint)tcp.LocalEndpoint).Port; tcp.Stop();
            var database = Path.Combine(AppPaths.RelayDataRoot, "preserved.sqlite"); File.WriteAllText(database, "preserve-device-and-history");
            File.WriteAllText(AppPaths.RelayConfigPath, JsonSerializer.Serialize(new Dictionary<string, object> { ["REMOTE_CODEX_RELAY_SUPERVISOR_PORT"] = port.ToString(), ["REMOTE_CODEX_ADMIN_USERNAME"] = "admin", ["REMOTE_CODEX_ADMIN_PASSWORD"] = "synthetic-password", ["REMOTE_CODEX_RELAY_AGENT_TOKEN"] = "synthetic-token", ["REMOTE_CODEX_DATABASE_PATH"] = database, ["POCKYMOE_WORKSPACE_ROOT"] = AppPaths.UserHome, ["REMOTE_CODEX_RELAY_SERVER_URL"] = "wss://relay.example.test" }));
            Require(RelayConfigurationSnapshot.Load(new AppLogger()).WorkspaceRoot == AppPaths.UserHome, "Native workspace discovery");
            (new AppSettings { RelayUrl = "https://stale.example.test", SupervisorPort = 12345, WorkspaceRoot = Path.GetTempPath(), KeepOnline = false }).Save();
            var controller = new DeviceManagerController(new AppLogger(), new RuntimeProvisioner(new AppLogger(), runner), service, new StartupRegistrationService());
            Require(controller.Settings.SupervisorPort == port && controller.Settings.WorkspaceRoot == AppPaths.UserHome && controller.Settings.RelayUrl == "wss://relay.example.test", "Saved device configuration overrides stale Manager preferences");
            using var server = new HttpListener(); server.Prefixes.Add($"http://127.0.0.1:{port}/"); server.Start();
            var served = Task.Run(async () =>
            {
                for (var i = 0; i < 2; i++)
                {
                    var request = await server.GetContextAsync();
                    var route = request.Request.Url!.AbsolutePath;
                    if (route == "/api/auth/login")
                    {
                        using var body = JsonDocument.Parse(await new StreamReader(request.Request.InputStream).ReadToEndAsync());
                        Require(body.RootElement.GetProperty("password").GetString() == "synthetic-password", "Saved local auth");
                        request.Response.Headers.Add("Set-Cookie", "session=fixture; Path=/; HttpOnly");
                    }
                    else Require(route == "/api/management/supervisor/check" && request.Request.Cookies["session"]?.Value == "fixture", "Authenticated management route");
                    var bytes = Encoding.UTF8.GetBytes("{\"runningVersion\":\"9.1.0\",\"latestVersion\":\"9.1.1\",\"canUpdate\":true}");
                    await request.Response.OutputStream.WriteAsync(bytes); request.Response.Close();
                }
            });
            var status = await service.ManagementAsync("/check", true, CancellationToken.None); await served.WaitAsync(TimeSpan.FromSeconds(10));
            Require(status.GetProperty("latestVersion").GetString() == "9.1.1", "Management response");
            Require(File.ReadAllText(database) == "preserve-device-and-history", "History preserved");
            var update = Path.Combine(AppPaths.RelayDataRoot, "updates"); Directory.CreateDirectory(update); File.WriteAllText(Path.Combine(update, "supervisor-update.json"), "{\"phase\":\"restarting\"}");
            Require(RelaySupervisorService.MaintenancePending(), "No competing restart during maintenance");
            File.WriteAllText(Path.Combine(update, "supervisor-update.json"), "{\"phase\":\"restarting\",\"workerPid\":2147483647}");
            Require(!RelaySupervisorService.MaintenancePending(), "A dead maintenance worker does not prevent recovery");
            File.WriteAllText(Path.Combine(update, "supervisor-update.json"), JsonSerializer.Serialize(new { phase = "scheduled", updatedAt = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds() - 60_000 }));
            Require(!RelaySupervisorService.MaintenancePending(), "Stale scheduled maintenance does not block migration");
            var redacted = AppLogger.Redact("POCKYMOE_ENROLL_SECRET=synthetic-secret TOKEN=synthetic-token rcd_synthetic Authorization synthetic-auth");
            Require(!redacted.Contains("synthetic-secret") && !redacted.Contains("synthetic-token") && !redacted.Contains("synthetic-auth"), "Secret redaction");
            var log = Path.Combine(Directory.CreateDirectory(Path.Combine(update, $"supervisor-{Guid.NewGuid():D}")).FullName, "update.log");
            File.WriteAllText(log, "Worker failed\r\nAuthorization: Bearer synthetic-auth\r\n{\"controlToken\":\"synthetic-token\"}", Encoding.Unicode);
            var details = new UpdateDetails();
            details.Observe(FailedUpdate(log));
            var report = details.Describe("0.14.40");
            Require(details.Latest == details.Running && details.Error != null && report.Contains("0.14.43 has no Windows build")
                && report.Contains("stopped unexpectedly") && report.Contains("Worker failed") && !report.Contains("synthetic"), "Windows version, failure and redacted PowerShell log coexist");
            Require(!details.Job!.Matches("update", "0.14.40", "next", null) && !details.Job.Matches("update", "0.14.40", null, "previous"), "Ignore a stale failure during retry");
            details.Observe(FailedUpdate(database));
            Require(!details.Describe("0.14.40").Contains("preserve-device-and-history"), "Reject unrelated log paths");
            return 0;
        }
        catch (Exception e) { new AppLogger().Error("Self-test failed", e); return 1; }
    }
    private static async Task TestWindowsSetupRecoveryAsync(NativeInstallation installed)
    {
        Directory.CreateDirectory(AppPaths.UserHome);
        Directory.CreateDirectory(Path.GetDirectoryName(AppPaths.RelayLogPath)!);
        var previous = WindowsSupervisorLauncher.PendingLaunchers();
        var payload = Path.Combine(Path.GetDirectoryName(AppPaths.RelayLogPath)!, $"relay-supervisor.{Guid.NewGuid()}.launch.json");
        var script = Path.ChangeExtension(payload, ".ps1");
        var marker = Path.Combine(AppPaths.RuntimeRoot, "direct-launch-marker");
        static string Quote(string value) => "'" + value.Replace("'", "''") + "'";
        void WritePayload(string config) => File.WriteAllText(payload, JsonSerializer.Serialize(new
        {
            binary = installed.Executable, args = new[] { "device-run", "--config", config }, log = AppPaths.RelayLogPath,
        }));
        WritePayload(AppPaths.RelayConfigPath);
        File.WriteAllText(script, "# Native setup launcher fixture\n");
        var logger = new AppLogger();
        Require(!WindowsSupervisorLauncher.TryRecoverSetup(installed.Version, previous, logger), "Allow normal setup launcher to start first");
        File.SetLastWriteTimeUtc(payload, DateTime.UtcNow.AddSeconds(-10));
        Require(!WindowsSupervisorLauncher.TryRecoverSetup("0.0.0", previous, logger), "Do not launch a different runtime version");
        var stale = WindowsSupervisorLauncher.PendingLaunchers();
        Require(!WindowsSupervisorLauncher.TryRecoverSetup(installed.Version, stale, logger), "Do not launch payloads left by earlier setup attempts");
        WritePayload(Path.Combine(AppPaths.UserHome, "other-device.json"));
        File.SetLastWriteTimeUtc(payload, DateTime.UtcNow.AddSeconds(-10));
        Require(!WindowsSupervisorLauncher.TryRecoverSetup(installed.Version, previous, logger), "Do not launch a different device configuration");
        WritePayload(AppPaths.RelayConfigPath);
        File.SetLastWriteTimeUtc(payload, DateTime.UtcNow.AddSeconds(-10));
        var secret = Environment.GetEnvironmentVariable("POCKYMOE_ENROLL_SECRET");
        try
        {
            Environment.SetEnvironmentVariable("POCKYMOE_ENROLL_SECRET", "synthetic-launch-secret");
            Require(WindowsSupervisorLauncher.TryRecoverSetup(installed.Version, previous, logger), "Recover the unconsumed native setup launcher without WMI");
        }
        finally { Environment.SetEnvironmentVariable("POCKYMOE_ENROLL_SECRET", secret); }
        Require(!WindowsSupervisorLauncher.TryRecoverSetup(installed.Version, previous, logger), "Launch a pending setup only once");
        await WaitForLauncherAsync(() => !File.Exists(payload) && !File.Exists(script),
            "Hidden launcher consumes its one-use files before running the worker");
        File.WriteAllText(script, $"$ErrorActionPreference='Stop'\nRemove-Item -LiteralPath $PSCommandPath -Force\nif($env:POCKYMOE_ENROLL_SECRET){{exit 1}}\n[IO.File]::WriteAllText({Quote(marker)},'started')\n");
        try
        {
            Environment.SetEnvironmentVariable("POCKYMOE_ENROLL_SECRET", "synthetic-launch-secret");
            WindowsSupervisorLauncher.StartScript(script);
        }
        finally { Environment.SetEnvironmentVariable("POCKYMOE_ENROLL_SECRET", secret); }
        await WaitForLauncherAsync(() => File.Exists(marker), "Direct hidden launcher runs without the enrollment secret");
    }

    private static async Task WaitForLauncherAsync(Func<bool> ready, string requirement)
    {
        var elapsed = System.Diagnostics.Stopwatch.StartNew();
        while (!ready() && elapsed.Elapsed < TimeSpan.FromSeconds(30)) await Task.Delay(100);
        Require(ready(), requirement);
    }

    public static async Task<int> RunNativeAsync(string binary)
    {
        System.Diagnostics.Process? relay = null;
        var logger = new AppLogger(); var runner = new ProcessRunner(logger);
        var service = new RelaySupervisorService(runner, logger);
        RuntimeState? runtime = null;
        try
        {
            Require(AppPaths.IsTestEnvironment, "Native tests require an isolated root.");
            AppPaths.EnsureDirectories(); Directory.CreateDirectory(AppPaths.RelayDataRoot);
            static int FreePort() { var listener = new TcpListener(IPAddress.Loopback, 0); listener.Start(); var port = ((IPEndPoint)listener.LocalEndpoint).Port; listener.Stop(); return port; }
            var relayPort = FreePort(); var devicePort = FreePort();
            var password = Guid.NewGuid().ToString("N");
            var start = new System.Diagnostics.ProcessStartInfo(binary) { UseShellExecute = false, CreateNoWindow = true };
            start.ArgumentList.Add("relay");
            foreach (var key in start.Environment.Keys.ToArray())
                if (key.StartsWith("POCKYMOE_") || key.StartsWith("REMOTE_CODEX_")) start.Environment.Remove(key);
            start.Environment["HOME"] = AppPaths.UserHome; start.Environment["USERPROFILE"] = AppPaths.UserHome;
            start.Environment["HOST"] = "127.0.0.1"; start.Environment["PORT"] = relayPort.ToString();
            start.Environment["POCKYMOE_RELAY_DATA_DIR"] = Path.Combine(AppPaths.UserHome, "fixture-relay");
            start.Environment["POCKYMOE_ADMIN_USERNAME"] = "fixtureadmin"; start.Environment["POCKYMOE_ADMIN_PASSWORD"] = password;
            start.Environment["POCKYMOE_RELAY_REGISTRATION_ENABLED"] = "true";
            start.Environment["POCKYMOE_RELAY_SESSION_SECRET"] = Guid.NewGuid().ToString("N");
            relay = System.Diagnostics.Process.Start(start)!;
            using var client = new HttpClient(new HttpClientHandler { UseProxy = false }) { Timeout = TimeSpan.FromSeconds(15) };
            var origin = $"http://127.0.0.1:{relayPort}";
            for (var i = 0; i < 60; i++)
            {
                try { using var health = await client.GetAsync(origin + "/healthz"); if (health.IsSuccessStatusCode) break; } catch (HttpRequestException) { }
                await Task.Delay(500);
            }
            async Task<JsonElement> Post(string route, object data)
            {
                using var response = await client.PostAsync(origin + route, new StringContent(JsonSerializer.Serialize(data), Encoding.UTF8, "application/json"));
                Require(response.IsSuccessStatusCode, $"Fixture Relay HTTP {(int)response.StatusCode} at {route}");
                using var json = JsonDocument.Parse(await response.Content.ReadAsStringAsync()); return json.RootElement.Clone();
            }
            static string B64(byte[] data) => Convert.ToBase64String(data).TrimEnd('=').Replace('+', '-').Replace('/', '_');
            static string RandomKey(int count) => B64(System.Security.Cryptography.RandomNumberGenerator.GetBytes(count));
            using var account = System.Security.Cryptography.ECDsa.Create(System.Security.Cryptography.ECCurve.NamedCurves.nistP256);
            var publicKey = B64(account.ExportSubjectPublicKeyInfo());
            var userId = Guid.NewGuid().ToString(); var authKey = RandomKey(32);
            var encrypted = new { iv = RandomKey(12), ciphertext = RandomKey(32) };
            // The Relay stores opaque ciphertext; the fixture does not need to decrypt it.
            await Post("/relay/auth/register", new
            {
                userId,
                username = "fixtureowner",
                email = "fixtureowner@example.test",
                authKey,
                recoveryAuthKey = RandomKey(32),
                vault = new
                {
                    version = 1,
                    revision = 1,
                    userId,
                    accountPublicKey = publicKey,
                    accountKeyId = B64(System.Security.Cryptography.SHA256.HashData(account.ExportSubjectPublicKeyInfo())),
                    kdf = new { name = "argon2id", memoryKiB = 65536, iterations = 3, parallelism = 1, salt = RandomKey(16) },
                    slots = new { password = encrypted, recovery = encrypted },
                    body = encrypted
                }
            });
            var login = await Post("/relay/auth/login", new { username = "fixtureowner", authKey });
            client.DefaultRequestHeaders.Authorization = new System.Net.Http.Headers.AuthenticationHeaderValue("Bearer", login.GetProperty("token").GetString());
            var device = await Post("/relay/devices", new { name = "Isolated Windows Manager acceptance" });
            var token = device.GetProperty("token").GetString()!;
            var database = Path.Combine(AppPaths.RelayDataRoot, "retained-device.sqlite");
            var workspace = Path.Combine(AppPaths.UserHome, "selected-workspace"); Directory.CreateDirectory(workspace);
            var saved = new Dictionary<string, object>
            {
                ["REMOTE_CODEX_RELAY_SERVER_URL"] = origin.Replace("http:", "ws:"),
                ["REMOTE_CODEX_RELAY_AGENT_TOKEN"] = token,
                ["REMOTE_CODEX_RELAY_SUPERVISOR_PORT"] = devicePort.ToString(),
                ["REMOTE_CODEX_DATABASE_PATH"] = database,
                ["REMOTE_CODEX_ADMIN_USERNAME"] = "admin",
                ["REMOTE_CODEX_ADMIN_PASSWORD"] = Guid.NewGuid().ToString("N"),
                ["REMOTE_CODEX_SESSION_SECRET"] = Guid.NewGuid().ToString("N"),
                ["retainedCustomSetting"] = "keep",
                ["WORKSPACE_ROOT"] = workspace
            };
            File.WriteAllText(AppPaths.RelayConfigPath, JsonSerializer.Serialize(saved));
            var configuration = new DeviceConfiguration(origin, token, workspace, devicePort, AccountKey: publicKey, EnrollmentSecret: RandomKey(32), WebOrigin: origin);
            logger.Info("Native acceptance: verified account-bound setup.");
            using var setupDeadline = new CancellationTokenSource(TimeSpan.FromMinutes(2));
            var provisioner = new RuntimeProvisioner(logger, runner);
            runtime = await provisioner.SetupAsync(configuration, new Progress<ProvisioningProgress>(), setupDeadline.Token, legacyFixture: true);
            var state = await service.GetStateAsync(runtime, CancellationToken.None); Require(state == SupervisorState.Running, "Native setup connects Relay");
            logger.Info("Native acceptance: apply workspace through maintenance.");
            await service.ConfigureWorkspaceAsync(workspace, CancellationToken.None);
            Require(RelaySupervisorService.Saved("POCKYMOE_WORKSPACE_ROOT") == workspace, "Workspace preference applied");
            var status = await service.ManagementAsync("/check", true, CancellationToken.None);
            Require(status.GetProperty("canUpdate").GetBoolean(), "Native updates available");
            logger.Info("Native acceptance: authenticated Check and restart.");
            var beforePid = (await service.ManagementAsync("", false, CancellationToken.None)).GetProperty("processId").GetInt32();
            var identity = Directory.GetFiles(AppPaths.RelayDataRoot, "*.transport-identity").Single();
            var identityBytes = File.ReadAllBytes(identity);
            Require(runtime.RemoteCodexVersion == "0.13.45", "Old Windows setup fixture");
            var controller = new DeviceManagerController(logger, provisioner, service, new StartupRegistrationService());
            await controller.InitializeAsync();
            Require(controller.AvailableRemoteCodexVersion == WindowsBundle.Release, "Offer bundled Windows build on launch");
            var steps = new List<int>();
            controller.Changed += (_, _) => { if (controller.IsBusy) steps.Add(controller.Progress.Percent); };
            await controller.UpdateRemoteCodexAsync();
            Require(controller.CurrentRemoteCodexVersion == WindowsBundle.Release && controller.State == SupervisorState.Running, "Old Supervisor upgraded and reconnected");
            Require(steps.Contains(5) && steps.Contains(95) && steps.Last() == 100 && controller.Updates.Job?.Phase == "completed", "Progress reaches completion after native verification");
            await controller.CheckRemoteCodexUpdateAsync();
            Require(controller.AvailableRemoteCodexVersion == null, "No incompatible updates offered after upgrade");
            Require(File.ReadAllBytes(identity).SequenceEqual(identityBytes), "Device identity retained after upgrade");
            beforePid = (await service.ManagementAsync("", false, CancellationToken.None)).GetProperty("processId").GetInt32();
            logger.Info("Upgraded 0.13.45 to the verified Windows release.");
            var updateLock = Path.Combine(Path.GetDirectoryName(database)!, "updates", "supervisor-update.lock");
            await WaitForLauncherAsync(() => !Directory.Exists(updateLock), "Upgrade worker released the maintenance lock");
            var restart = await service.ManagementAsync("/restart", true, CancellationToken.None);
            await service.WaitForMaintenanceAsync(restart, "restart", controller.CurrentRemoteCodexVersion, beforePid, controller.Updates.Job?.Key, null, CancellationToken.None);
            Require(File.ReadAllBytes(identity).SequenceEqual(identityBytes), "Device identity preserved after maintenance");
            await service.StopAsync(runtime, CancellationToken.None);
            // Prove relaunch follows current.json, rather than the stale RuntimeState binary.
            var installed = RuntimeState.ResolveNative()!; var next = Path.Combine(Path.GetDirectoryName(installed.Executable)!, "next-launch.exe");
            File.Copy(installed.Executable, next, true);
            File.WriteAllText(AppPaths.NativeCurrentPath, JsonSerializer.Serialize(installed with { Executable = next }, RuntimeState.JsonOptions));
            logger.Info("Native acceptance: reconnect using current.json.");
            await service.StartAsync(runtime, configuration, CancellationToken.None);
            var relaunched = await service.ManagementAsync("", false, CancellationToken.None);
            Require(string.Equals(relaunched.GetProperty("path").GetString(), next, StringComparison.OrdinalIgnoreCase), "Launch follows installed current.json");
            Require(RelaySupervisorService.Saved("POCKYMOE_DATABASE_PATH") == database && RelaySupervisorService.Saved("retainedCustomSetting") == "keep", "Legacy config/database retained");
            Require(File.ReadAllBytes(identity).SequenceEqual(identityBytes), "Device identity retained on tray reconnect");
            await service.StopAsync(runtime, CancellationToken.None); runtime = null;
            logger.Info("Native acceptance passed: setup, account binding, auth, Check, restart, reconnect, identity preservation.");
            return 0;
        }
        catch (Exception e)
        {
            logger.Error("Native acceptance failed", e);
            if (File.Exists(AppPaths.RelayLogPath))
                foreach (var line in File.ReadLines(AppPaths.RelayLogPath).TakeLast(20))
                    logger.Warning("Isolated Supervisor: " + line);
            return 1;
        }
        finally
        {
            if (runtime is not null) try { await service.StopAsync(runtime, CancellationToken.None); } catch { }
            if (relay is not null) { if (!relay.HasExited) relay.Kill(true); relay.Dispose(); }
        }
    }

    public static int RenderPreview(string outputPath)
    {
        try
        {
            Require(AppPaths.IsTestEnvironment, "Preview requires a test root.");
            ApplicationConfiguration.Initialize();
            var logger = new AppLogger(); var runner = new ProcessRunner(logger);
            var directory = Path.GetDirectoryName(Path.GetFullPath(outputPath))!; Directory.CreateDirectory(directory);
            foreach (var language in new[] { "en-US", "zh-CN" })
                foreach (var scale in new[] { 1F, 1.5F, 2F })
                {
                    var controller = new DeviceManagerController(logger, new RuntimeProvisioner(logger, runner), new RelaySupervisorService(runner, logger), new StartupRegistrationService());
                    System.Globalization.CultureInfo.CurrentUICulture = new System.Globalization.CultureInfo(language);
                    Task.Run(() => controller.InitializeAsync()).GetAwaiter().GetResult();
                    Require(controller.Runtime?.RemoteCodexVersion == WindowsBundle.Release && !controller.HasSavedToken, "Fresh offline preinstallation");
                    controller.Updates.Observe(FailedUpdate());
                    using var form = new MainForm(controller);
                    form.StartPosition = FormStartPosition.Manual; form.Location = new Point(-20000, -20000); form.ShowInTaskbar = false;
                    form.Scale(new SizeF(scale, scale)); form.Show(); Application.DoEvents(); form.PerformLayout(); form.Refresh(); Application.DoEvents();
                    var command = Descendants(form).OfType<TextBox>().Single(box => box.AccessibleName == "Device setup command");
                    var token = Descendants(form).OfType<TextBox>().Single(box => box.AccessibleName == "Device token");
                    Require(command.Visible && command.UseSystemPasswordChar && token.UseSystemPasswordChar, "First use opens masked connection fields");
                    var viewport = Descendants(form).OfType<Panel>().Single(panel => panel.AutoScroll);
                    Require(viewport.ClientSize.Height >= 120 * scale, $"Page viewport too short at {scale}: {viewport.ClientSize.Height}");
                    foreach (var page in new[] { "Overview", "Connection" })
                    {
                        Descendants(form).OfType<Button>().Single(button => button.Name == "connection").PerformClick();
                        form.PerformLayout(); Application.DoEvents();
                        using var bitmap = new Bitmap(form.Width, form.Height);
                        form.DrawToBitmap(bitmap, new Rectangle(Point.Empty, form.Size));
                        bitmap.Save(Path.Combine(directory, $"manager-{language}-{page}-{scale * 100:0}.png"), System.Drawing.Imaging.ImageFormat.Png);
                        Require(command.Visible == (page == "Connection"), "Connection page visibility");
                        var visible = Descendants(form).Where(child => child.Visible).ToArray();
                        Require(visible.OfType<Button>().Any(button => button.Name == "update") == (page == "Overview"), "Updates on overview");
                        foreach (var child in visible.Where(control => control.Parent is TableLayoutPanel))
                            Require(child.Left >= -1 && child.Right <= child.Parent!.ClientSize.Width + 1, $"Horizontal overflow ({language}, {scale}): {child.GetType().Name} {child.Left}/{child.Right} parent {child.Parent!.ClientSize.Width}");
                        foreach (var button in visible.OfType<Button>())
                            Require(button.Width >= 40 * scale && button.Height >= 20 * scale, $"Action too small: {button.Text} {button.Size} at {scale}");
                    }
                    form.FocusSetupCommand();
                    command.Text = "setup -Relay https://relay.example.test -Token synthetic";
                    Require(command.TextLength == 0 && token.Text == "synthetic" && token.UseSystemPasswordChar, "Paste consumes and masks credentials");
                    form.Hide();
                }
            return 0;
        }
        catch (Exception e) { new AppLogger().Error("Preview failed", e); return 1; }
    }
    private static IEnumerable<Control> Descendants(Control root)
    {
        foreach (Control child in root.Controls) { yield return child; foreach (var next in Descendants(child)) yield return next; }
    }
}
