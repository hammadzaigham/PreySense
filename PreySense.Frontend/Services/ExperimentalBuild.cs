namespace PreySense.Frontend.Services;

internal static class ExperimentalBuild
{
    internal static bool IsDiagnosticCommand(string? command) => command?.ToLowerInvariant() is
        "--diagnose-gpu-power" or "--diagnose-wmi-fans" or "--validate-compass-ec" or "--recover-compass-ec" or "--validate-macan-ec" or
        Core.Diagnostics.ZpcFanValidation.ValidateFlag or Core.Diagnostics.ZpcFanValidation.RecoverFlag or
        Core.Diagnostics.ZpcFanValidation.DiagnoseActpFlag;

    internal static bool IsEnabled =>
#if PREYSENSE_EXPERIMENTAL
        true;
#else
        false;
#endif
}
