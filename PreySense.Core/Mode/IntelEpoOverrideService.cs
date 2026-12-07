using System.Security.Cryptography;
using System.ServiceProcess;
using PreySense.Core.Configuration;

namespace PreySense.Mode;

public enum IntelEpoOverrideStatus
{
    NotAvailable = 0,
    Inactive = 1,
    ActiveUpToDate = 2,
    StaleDriverUpdated = 3,
    ModifiedExternally = 4
}

public sealed record IntelEpoOverrideOperationResult(
    bool Success,
    bool Changed,
    bool ServicesRestarted,
    IntelEpoOverrideStatus Status,
    string Message);

public interface IIntelDttServiceController
{
    bool IsAnyServiceInstalled();
    bool RestartRunningServices(out string? error);
}

public sealed class WindowsIntelDttServiceController : IIntelDttServiceController
{
    private static readonly string[] ServiceNames = ["dptftcs", "ipfsvc"];
    private static readonly string[] StartOrder = ["ipfsvc", "dptftcs"];

    public bool IsAnyServiceInstalled()
    {
        if (!OperatingSystem.IsWindows())
            return false;

        foreach (string name in ServiceNames)
        {
            try
            {
                using var sc = new ServiceController(name);
                _ = sc.Status;
                return true;
            }
            catch
            {
                // Service not installed
            }
        }
        return false;
    }

    public bool RestartRunningServices(out string? error)
    {
        if (!OperatingSystem.IsWindows())
        {
            error = "Intel DTT services are only available on Windows.";
            return false;
        }

        var stopped = new List<string>();
        try
        {
            foreach (string name in ServiceNames)
            {
                try
                {
                    using var sc = new ServiceController(name);
                    if (sc.Status == ServiceControllerStatus.Running)
                    {
                        sc.Stop();
                        sc.WaitForStatus(ServiceControllerStatus.Stopped, TimeSpan.FromSeconds(15));
                        stopped.Add(name);
                    }
                }
                catch (InvalidOperationException)
                {
                    // Service not present
                }
            }

            foreach (string name in StartOrder)
            {
                if (!stopped.Contains(name, StringComparer.OrdinalIgnoreCase))
                    continue;

                using var sc = new ServiceController(name);
                sc.Start();
                sc.WaitForStatus(ServiceControllerStatus.Running, TimeSpan.FromSeconds(15));
            }

            error = null;
            return true;
        }
        catch (Exception ex)
        {
            error = $"Failed to restart Intel DTT services: {ex.Message}";
            return false;
        }
    }
}

/// <summary>
/// Manages reversible, idempotent, checksum-validated granular <c>epo.config</c> overrides in
/// <c>DriverData\Intel\DTT\configuration\epo.config</c>, preserving pre-existing OEM overrides
/// and detecting Intel driver updates.
/// </summary>
public sealed class IntelEpoOverrideService
{
    public const string DefaultDriverDataPath = @"C:\Windows\System32\drivers\DriverData\Intel\DTT\configuration\epo.config";
    public const string DefaultDriverStoreRoot = @"C:\Windows\System32\DriverStore\FileRepository";

    private readonly string _driverDataPath;
    private readonly string _driverStoreRoot;
    private readonly Func<IntelEpoOverrideState?> _loadState;
    private readonly Action<IntelEpoOverrideState?> _saveState;
    private readonly IIntelDttServiceController _serviceController;

    public IntelEpoOverrideService()
        : this(
            DefaultDriverDataPath,
            DefaultDriverStoreRoot,
            () => ConfigurationService.Instance.GetCurrent().Tuning.IntelEpoOverride?.Clone(),
            state => ConfigurationService.Instance.Update(cfg => cfg.Tuning.IntelEpoOverride = state?.Clone()),
            new WindowsIntelDttServiceController())
    {
    }

    internal IntelEpoOverrideService(
        string driverDataPath,
        string driverStoreRoot,
        Func<IntelEpoOverrideState?> loadState,
        Action<IntelEpoOverrideState?> saveState,
        IIntelDttServiceController serviceController)
    {
        _driverDataPath = driverDataPath;
        _driverStoreRoot = driverStoreRoot;
        _loadState = loadState;
        _saveState = saveState;
        _serviceController = serviceController;
    }

    public string? FindInstalledDriverStoreEpoConfig()
    {
        if (!Directory.Exists(_driverStoreRoot))
            return null;

        string? bestPath = null;
        DateTime bestTime = DateTime.MinValue;

        foreach (string dir in Directory.EnumerateDirectories(_driverStoreRoot, "dtt_sw.inf_*"))
        {
            string candidate = Path.Combine(dir, "configuration", "epo.config");
            if (!File.Exists(candidate))
                continue;

            DateTime mtime = File.GetLastWriteTimeUtc(candidate);
            if (bestPath is null || mtime > bestTime)
            {
                bestPath = candidate;
                bestTime = mtime;
            }
        }

        return bestPath;
    }

    public IntelEpoOverrideStatus GetStatus()
    {
        string? driverStorePath = FindInstalledDriverStoreEpoConfig();
        if (driverStorePath is null)
            return IntelEpoOverrideStatus.NotAvailable;

        IntelEpoOverrideState? state = _loadState();
        if (state is null || string.IsNullOrEmpty(state.GeneratedOverrideSha256))
            return IntelEpoOverrideStatus.Inactive;

        string currentOemSha = ComputeFileSha256Hex(driverStorePath);
        if (!string.Equals(currentOemSha, state.SourceOemSha256, StringComparison.OrdinalIgnoreCase))
            return IntelEpoOverrideStatus.StaleDriverUpdated;

        if (!File.Exists(_driverDataPath))
            return IntelEpoOverrideStatus.ModifiedExternally;

        string currentDriverDataSha = ComputeFileSha256Hex(_driverDataPath);
        if (!string.Equals(currentDriverDataSha, state.GeneratedOverrideSha256, StringComparison.OrdinalIgnoreCase))
            return IntelEpoOverrideStatus.ModifiedExternally;

        return IntelEpoOverrideStatus.ActiveUpToDate;
    }

    public IntelEpoOverrideOperationResult Apply(IReadOnlySet<string>? targetCpuIds = null)
    {
        IntelEpoOverrideStatus currentStatus = GetStatus();
        if (currentStatus == IntelEpoOverrideStatus.NotAvailable)
        {
            return new(false, false, false, currentStatus,
                "Installed Intel DTT OEM epo.config was not found in DriverStore.");
        }

        if (currentStatus == IntelEpoOverrideStatus.ActiveUpToDate)
        {
            return new(true, false, false, currentStatus,
                "Granular Intel EPO override is already active and up to date.");
        }

        string driverStorePath = FindInstalledDriverStoreEpoConfig()!;
        byte[] driverStoreBytes = File.ReadAllBytes(driverStorePath);
        string driverStoreSha = ComputeSha256Hex(driverStoreBytes);

        IntelEpoOverrideState? existingState = _loadState();
        bool hasDriverDataFile = File.Exists(_driverDataPath);
        byte[]? existingDriverDataBytes = hasDriverDataFile ? File.ReadAllBytes(_driverDataPath) : null;

        bool hadPreExistingExternal = existingState?.HadPreExistingExternalOverride ?? false;
        string? preExistingExternalBase64 = existingState?.PreExistingExternalOverrideBase64;

        // If DriverData has an unowned/external override (or was modified externally), preserve it as source + backup.
        byte[] sourceBytes;
        if (existingDriverDataBytes is not null &&
            (existingState is null || !string.Equals(ComputeSha256Hex(existingDriverDataBytes), existingState.GeneratedOverrideSha256, StringComparison.OrdinalIgnoreCase)))
        {
            hadPreExistingExternal = true;
            preExistingExternalBase64 = Convert.ToBase64String(existingDriverDataBytes);
            sourceBytes = existingDriverDataBytes;
        }
        else if (hadPreExistingExternal && !string.IsNullOrEmpty(preExistingExternalBase64) && currentStatus != IntelEpoOverrideStatus.StaleDriverUpdated)
        {
            sourceBytes = Convert.FromBase64String(preExistingExternalBase64);
        }
        else
        {
            sourceBytes = driverStoreBytes;
            if (currentStatus == IntelEpoOverrideStatus.StaleDriverUpdated)
            {
                // DriverStore updated: drop stale pre-existing override backup if it came from an older driver
                hadPreExistingExternal = false;
                preExistingExternalBase64 = null;
            }
        }

        IReadOnlyList<string> segments = IntelDttConfigCodec.DecodeSegments(sourceBytes);
        var (modifiedSegments, strippedCount) = IntelDttConfigCodec.StripConflictingEpoProcessorSettings(segments, targetCpuIds);
        if (strippedCount == 0)
        {
            return new(false, false, false, currentStatus,
                "No conflicting FrequencyCap* or EnergyPerfPreference* entries were found in OEM epo.config.");
        }

        byte[] encoded = IntelDttConfigCodec.EncodeSegments(modifiedSegments);
        if (!IntelDttConfigCodec.ValidateModifiedEpoConfig(encoded, segments.Count, targetCpuIds, out string? validationError))
        {
            return new(false, false, false, currentStatus,
                $"Generated epo.config failed validation: {validationError}");
        }

        WriteFileAtomic(_driverDataPath, encoded);

        if (!_serviceController.RestartRunningServices(out string? svcError))
        {
            // Roll back DriverData file on service restart failure
            RestoreFileState(existingDriverDataBytes);
            return new(false, false, false, GetStatus(),
                svcError ?? "Failed to restart Intel DTT services after writing epo.config.");
        }

        var nextState = new IntelEpoOverrideState
        {
            SourceDriverStorePath = driverStorePath,
            SourceOemSha256 = driverStoreSha,
            GeneratedOverrideSha256 = ComputeSha256Hex(encoded),
            HadPreExistingExternalOverride = hadPreExistingExternal,
            PreExistingExternalOverrideBase64 = preExistingExternalBase64
        };
        _saveState(nextState);

        return new(true, true, true, IntelEpoOverrideStatus.ActiveUpToDate,
            $"Applied granular Intel EPO override ({strippedCount} conflicting PPM entries removed; WindowsOsSettings and remaining EPO features preserved).");
    }

    public IntelEpoOverrideOperationResult Restore()
    {
        IntelEpoOverrideState? state = _loadState();
        if (state is null)
        {
            return new(true, false, false, GetStatus(),
                "No PreySense Intel EPO override is active.");
        }

        if (state.HadPreExistingExternalOverride && !string.IsNullOrEmpty(state.PreExistingExternalOverrideBase64))
        {
            byte[] backupBytes = Convert.FromBase64String(state.PreExistingExternalOverrideBase64);
            WriteFileAtomic(_driverDataPath, backupBytes);
        }
        else if (File.Exists(_driverDataPath))
        {
            File.Delete(_driverDataPath);
        }

        if (!_serviceController.RestartRunningServices(out string? svcError))
        {
            return new(false, true, false, GetStatus(),
                svcError ?? "Restored DriverData state, but failed to restart Intel DTT services.");
        }

        _saveState(null);
        return new(true, true, true, GetStatus(),
            state.HadPreExistingExternalOverride
                ? "Restored pre-existing external Intel EPO configuration override."
                : "Removed PreySense Intel EPO override and restored OEM configuration.");
    }

    private void RestoreFileState(byte[]? previousBytes)
    {
        try
        {
            if (previousBytes is not null)
                WriteFileAtomic(_driverDataPath, previousBytes);
            else if (File.Exists(_driverDataPath))
                File.Delete(_driverDataPath);
        }
        catch
        {
            // Best-effort rollback
        }
    }

    private static void WriteFileAtomic(string path, byte[] bytes)
    {
        string? dir = Path.GetDirectoryName(path);
        if (!string.IsNullOrEmpty(dir))
            Directory.CreateDirectory(dir);

        string tempPath = path + ".preysense.tmp";
        File.WriteAllBytes(tempPath, bytes);
        File.Move(tempPath, path, overwrite: true);
    }

    private static string ComputeFileSha256Hex(string path) =>
        ComputeSha256Hex(File.ReadAllBytes(path));

    private static string ComputeSha256Hex(byte[] bytes) =>
        Convert.ToHexString(SHA256.HashData(bytes));
}
