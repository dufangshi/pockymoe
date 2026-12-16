using System.IO.Compression;
using System.Security.Cryptography;
using System.Text.Json;
using RemoteCodex.DeviceManager.Infrastructure;
using RemoteCodex.DeviceManager.Models;

namespace RemoteCodex.DeviceManager.Services;

internal static class WindowsBundle
{
    private const string Binary = "remote-codex-win32-x64-msvc-cli.exe";
    private const string Web = "remote-codex-web.zip";
    private static Stream Resource(string name) => typeof(WindowsBundle).Assembly.GetManifestResourceStream("seed." + name)
        ?? throw new InvalidDataException($"Missing Windows bundle resource {name}.");

    private static string Text(string name)
    {
        using var reader = new StreamReader(Resource(name));
        return reader.ReadToEnd().Trim();
    }

    public static string? Release { get; } = typeof(WindowsBundle).Assembly.GetManifestResourceInfo("seed.runtime-version.txt") == null
        ? null : Version.Parse(Text("runtime-version.txt")).ToString(3);

    private static void Verify(Stream stream, string name)
    {
        var expected = RuntimeProvisioner.Checksum(Text("SHA256SUMS"), name);
        if (!Convert.ToHexString(SHA256.HashData(stream)).Equals(expected, StringComparison.OrdinalIgnoreCase))
            throw new InvalidDataException($"Windows bundle checksum mismatch for {name}.");
    }

    public static async Task<NativeInstallation> StageAsync(ProcessRunner runner, CancellationToken cancellationToken)
    {
        var version = Release ?? throw new InvalidOperationException("Install the Windows Manager from Manager releases to upgrade this device.");
        var root = Path.Combine(AppPaths.NativeRoot, "releases");
        var target = Path.Combine(root, version);
        var files = new NativeInstallation(version, Path.Combine(target, "remote-codex.exe"), Path.Combine(target, "web"));
        await Task.Run(() =>
        {
            if (!Directory.Exists(target))
            {
                var stage = Path.Combine(root, $"stage-{Guid.NewGuid():N}");
                Directory.CreateDirectory(stage);
                try
                {
                    using (var binary = Resource(Binary))
                    {
                        Verify(binary, Binary);
                        binary.Position = 0;
                        using var destination = File.Create(Path.Combine(stage, "remote-codex.exe"));
                        binary.CopyTo(destination);
                    }
                    using var web = Resource(Web);
                    Verify(web, Web);
                    web.Position = 0;
                    using var archive = new ZipArchive(web);
                    if (archive.Entries.Count > 5000 || archive.Entries.Sum(entry => entry.Length) > 256L * 1024 * 1024
                        || archive.Entries.Any(entry => (entry.ExternalAttributes >> 16 & 0xf000) == 0xa000) || archive.GetEntry("index.html") == null)
                        throw new InvalidDataException("Invalid Supervisor Web bundle.");
                    archive.ExtractToDirectory(Path.Combine(stage, "web"));
                    File.WriteAllText(Path.Combine(stage, "installed.json"), JsonSerializer.Serialize(files, RuntimeState.JsonOptions));
                    cancellationToken.ThrowIfCancellationRequested();
                    Directory.Move(stage, target);
                }
                finally { if (Directory.Exists(stage)) Directory.Delete(stage, true); }
            }
            var metadata = JsonSerializer.Deserialize<NativeInstallation>(File.ReadAllText(Path.Combine(target, "installed.json")), RuntimeState.JsonOptions);
            if (metadata != files || !File.Exists(Path.Combine(files.WebDist, "index.html"))) throw new InvalidDataException("Incomplete local Windows installation.");
            using var installed = File.OpenRead(files.Executable);
            Verify(installed, Binary);
        }, cancellationToken);
        var actual = await runner.RunAsync(files.Executable, ["version"], TimeSpan.FromSeconds(20), cancellationToken: cancellationToken);
        if (!actual.Success || actual.StandardOutput.Trim() != version) throw new InvalidDataException("Bundled Supervisor version mismatch.");
        return files;
    }
}
