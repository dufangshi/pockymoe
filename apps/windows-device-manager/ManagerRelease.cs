namespace RemoteCodex.DeviceManager;

internal static class ManagerRelease
{
    public static string Version => typeof(ManagerRelease).Assembly.GetName().Version!.ToString(3);
    public static readonly Uri Downloads = new($"{ProductManifest.ReleaseRepository}/releases?q=windows-device-manager-v0.");
    public static readonly Uri Devices = new(ProductManifest.RelayPortalUri, "/desktop/devices");
}
