using System.Diagnostics;
using System.Security.Cryptography;

namespace RemoteCodex.DeviceManager.Infrastructure;

internal static class SelfInstaller
{
    public static void InstallAndRestart(string installedPath, IReadOnlyList<string> originalArguments)
    {
        var sourcePath = Environment.ProcessPath
            ?? throw new InvalidOperationException("The executable path is unavailable.");
        Directory.CreateDirectory(Path.GetDirectoryName(installedPath)!);
        if (!SameBuild(sourcePath, installedPath))
        {
            StopExistingInstalledInstance(installedPath);
            var temporaryPath = $"{installedPath}.{Environment.ProcessId}.new";
            File.Copy(sourcePath, temporaryPath, overwrite: true);
            File.Move(temporaryPath, installedPath, overwrite: true);
        }

        var startInfo = new ProcessStartInfo
        {
            FileName = installedPath,
            UseShellExecute = true,
            WorkingDirectory = Path.GetDirectoryName(installedPath)!,
        };
        startInfo.ArgumentList.Add("--installed");
        foreach (var argument in originalArguments.Where(value => !value.Equals("--installed", StringComparison.OrdinalIgnoreCase)))
        {
            startInfo.ArgumentList.Add(argument);
        }

        _ = Process.Start(startInfo)
            ?? throw new InvalidOperationException("The installed application could not be started.");
    }

    internal static bool SameBuild(string sourcePath, string installedPath)
    {
        if (!File.Exists(installedPath) || new FileInfo(sourcePath).Length != new FileInfo(installedPath).Length) return false;
        using var source = File.OpenRead(sourcePath);
        using var installed = File.OpenRead(installedPath);
        return SHA256.HashData(source).SequenceEqual(SHA256.HashData(installed));
    }

    private static void StopExistingInstalledInstance(string installedPath)
    {
        foreach (var process in Process.GetProcessesByName("RemoteCodex.DeviceManager"))
        {
            using (process)
            {
                if (process.Id == Environment.ProcessId)
                {
                    continue;
                }
                string? processPath;
                try
                {
                    processPath = process.MainModule?.FileName;
                }
                catch
                {
                    continue;
                }
                if (!string.Equals(
                    Path.GetFullPath(processPath ?? string.Empty),
                    Path.GetFullPath(installedPath),
                    StringComparison.OrdinalIgnoreCase))
                {
                    continue;
                }
                process.Kill(entireProcessTree: false);
                if (!process.WaitForExit(10_000))
                {
                    throw new TimeoutException("The previous Device Manager did not exit during update.");
                }
            }
        }
    }
}
