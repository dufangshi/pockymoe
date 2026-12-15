namespace RemoteCodex.DeviceManager;

internal static class ProductManifest
{
    public const string ProductName = "Pockymoe Device Manager";
    public const string DefaultRelayUrl = "https://remote.lnz-study.com";
    public const int DefaultSupervisorPort = 45680;
    public const string RemoteCodexVersion = "0.13.3";
    public const string MinimumNativeRuntimeVersion = "0.13.3";
    public const string ReleaseRepository = "https://github.com/dufangshi/pockymoe";
    public static string ManagerVersion => typeof(ProductManifest).Assembly.GetName().Version!.ToString(3);
    public static readonly Uri RelayPortalUri = new("https://app.lnz-study.com/desktop/devices");
    public static readonly Uri ManagerReleases = new($"{ReleaseRepository}/releases?q=windows-device-manager-v");
}
