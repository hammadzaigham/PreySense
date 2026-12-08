using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.ServiceProcess;
using Microsoft.Win32;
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
    bool IsAnyServiceRunning() => false;
    bool? IsEpoPolicyLoaded() => null;
    bool RestartRunningServices(out string? error);
}

public sealed class WindowsIntelDttServiceController : IIntelDttServiceController
{
    private static readonly string[] ServiceNames = ["dptftcs", "ipfsvc"];
    private static readonly string[] StartOrder = ["ipfsvc", "dptftcs"];
    private const uint CmGetIdListFilterService = 0x00000002;
    private const uint CmGetIdListFilterPresent = 0x00000100;
    private const int CrSuccess = 0;

    public bool IsAnyServiceInstalled()
    {
        if (!OperatingSystem.IsWindows())
            return false;

        if (FindIntelDttUmdfDeviceIds().Count > 0)
            return true;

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

    public bool IsAnyServiceRunning()
    {
        if (!OperatingSystem.IsWindows())
            return false;

        foreach (string name in ServiceNames)
        {
            try
            {
                using var sc = new ServiceController(name);
                if (sc.Status != ServiceControllerStatus.Running)
                    return false;
            }
            catch
            {
                return false;
            }
        }
        return true;
    }

    public bool? IsEpoPolicyLoaded()
    {
        if (!OperatingSystem.IsWindows())
            return null;

        bool sawDptfHost = false;
        foreach (Process process in Process.GetProcessesByName("WUDFHost"))
        {
            using (process)
            {
                try
                {
                    bool hasDptf = false;
                    bool hasEpo = false;
                    foreach (ProcessModule module in process.Modules)
                    {
                        string name = module.ModuleName;
                        if (string.Equals(name, "dptf.dll", StringComparison.OrdinalIgnoreCase))
                            hasDptf = true;
                        else if (string.Equals(name, "DptfPolicyEnergyPerformanceOptimizer.dll", StringComparison.OrdinalIgnoreCase))
                            hasEpo = true;

                        if (hasDptf && hasEpo)
                            return true;
                    }

                    if (hasDptf)
                        sawDptfHost = true;
                }
                catch (Exception ex) when (ex is Win32Exception or InvalidOperationException or NotSupportedException)
                {
                    // Process exited or module list is inaccessible without elevation.
                }
            }
        }

        return sawDptfHost ? false : null;
    }

    public bool RestartRunningServices(out string? error)
    {
        if (!OperatingSystem.IsWindows())
        {
            error = "Intel DTT services are only available on Windows.";
            return false;
        }

        try
        {
            // Dptf.dll and DptfPolicyEnergyPerformanceOptimizer.dll run inside WUDFHost.exe
            // under the DTTEXTCOMPONENT UMDF PnP device (WUDFRd), not inside dptftcs/ipfsvc.
            // Restarting only the UMDF device reloads epo.config without redundant service restarts.
            IReadOnlyList<string> umdfDevices = FindIntelDttUmdfDeviceIds();
            if (umdfDevices.Count > 0)
            {
                foreach (string deviceId in umdfDevices)
                {
                    if (!RestartPnpDevice(deviceId, out error))
                        return false;
                }

                // Wait briefly for WUDFHost.exe to finish reloading Dptf.dll and its active policies.
                if (IsAnyServiceRunning())
                {
                    for (int attempt = 0; attempt < 20 && IsEpoPolicyLoaded() is null; attempt++)
                        Thread.Sleep(50);
                }

                error = null;
                return true;
            }

            var stopped = new List<string>();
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

    internal static IReadOnlyList<string> FindIntelDttUmdfDeviceIds()
    {
        if (!OperatingSystem.IsWindows())
            return [];

        if (CM_Get_Device_ID_List_SizeW(out uint len, "WUDFRd", CmGetIdListFilterService | CmGetIdListFilterPresent) != CrSuccess || len <= 1)
            return [];

        char[] buffer = new char[len];
        if (CM_Get_Device_ID_ListW("WUDFRd", buffer, len, CmGetIdListFilterService | CmGetIdListFilterPresent) != CrSuccess)
            return [];

        var matches = new List<string>();
        int start = 0;
        for (int i = 0; i < buffer.Length; i++)
        {
            if (buffer[i] != '\0')
                continue;
            if (i == start)
                break;

            string id = new(buffer, start, i - start);
            if (id.Contains("DTTEXTCOMPONENT", StringComparison.OrdinalIgnoreCase))
                matches.Add(id);
            start = i + 1;
        }

        return matches;
    }

    private static bool RestartPnpDevice(string deviceId, out string? error)
    {
        int locateResult = CM_Locate_DevNodeW(out uint devInst, deviceId, 0);
        if (locateResult != CrSuccess)
        {
            error = $"CM_Locate_DevNodeW failed with code 0x{locateResult:X} for '{deviceId}'.";
            return false;
        }

        int disableResult = CM_Disable_DevNode(devInst, 0);
        if (disableResult != CrSuccess)
        {
            error = $"CM_Disable_DevNode failed with code 0x{disableResult:X} for '{deviceId}'.";
            return false;
        }

        int enableResult = CM_Enable_DevNode(devInst, 0);
        if (enableResult != CrSuccess)
        {
            error = $"CM_Enable_DevNode failed with code 0x{enableResult:X} for '{deviceId}'.";
            return false;
        }

        error = null;
        return true;
    }

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    private static extern int CM_Get_Device_ID_List_SizeW(out uint pulLen, string pszFilter, uint ulFlags);

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    private static extern int CM_Get_Device_ID_ListW(string pszFilter, [Out] char[] buffer, uint bufferLen, uint ulFlags);

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    private static extern int CM_Locate_DevNodeW(out uint pdnDevInst, string pDeviceID, uint ulFlags);

    [DllImport("cfgmgr32.dll")]
    private static extern int CM_Disable_DevNode(uint dnDevInst, uint ulFlags);

    [DllImport("cfgmgr32.dll")]
    private static extern int CM_Enable_DevNode(uint dnDevInst, uint ulFlags);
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
    private readonly object _cacheLock = new();
    private (string SourcePath, long LastWriteUtcTicks, long Length, string? CpuId, bool? Value)? _policyCache;
    private (string SourceKey, string? CpuId, string? MatchedCpuId, IReadOnlyDictionary<string, IntelEpoControlReference> Refs)? _oemRefsCache;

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

        if (OperatingSystem.IsWindows() &&
            string.Equals(_driverStoreRoot, DefaultDriverStoreRoot, StringComparison.OrdinalIgnoreCase))
        {
            if (TryFindActiveServiceEpoConfig() is { } activePath)
                return activePath;
        }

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

    public IReadOnlyDictionary<string, IntelEpoControlReference> ReadOemEpoReferences(
        out string? detectedCpuId,
        out string? matchedCpuId,
        string? cpuIdOverride = null)
    {
        detectedCpuId = !string.IsNullOrWhiteSpace(cpuIdOverride)
            ? cpuIdOverride.Trim()
            : IntelDttConfigCodec.GetCurrentPlatformCpuId();
        matchedCpuId = null;

        if (string.IsNullOrWhiteSpace(detectedCpuId))
            return new Dictionary<string, IntelEpoControlReference>(StringComparer.Ordinal);

        string? sourceKey = null;
        byte[]? oemBytes = null;
        IntelEpoOverrideState? state = _loadState();
        if (state is { HadPreExistingExternalOverride: true } &&
            !string.IsNullOrEmpty(state.PreExistingExternalOverrideBase64))
        {
            sourceKey = "ext:" + ComputeSha256Hex(System.Text.Encoding.UTF8.GetBytes(state.PreExistingExternalOverrideBase64));
            lock (_cacheLock)
            {
                if (_oemRefsCache is { } cached &&
                    string.Equals(cached.SourceKey, sourceKey, StringComparison.Ordinal) &&
                    string.Equals(cached.CpuId, detectedCpuId, StringComparison.OrdinalIgnoreCase))
                {
                    matchedCpuId = cached.MatchedCpuId;
                    return cached.Refs;
                }
            }

            try { oemBytes = Convert.FromBase64String(state.PreExistingExternalOverrideBase64); }
            catch { oemBytes = null; }
        }

        if (oemBytes is null)
        {
            string? driverStorePath = FindInstalledDriverStoreEpoConfig();
            if (driverStorePath is not null && File.Exists(driverStorePath))
            {
                var info = new FileInfo(driverStorePath);
                sourceKey = $"file:{driverStorePath}|{info.LastWriteTimeUtc.Ticks}|{info.Length}";
                lock (_cacheLock)
                {
                    if (_oemRefsCache is { } cached &&
                        string.Equals(cached.SourceKey, sourceKey, StringComparison.Ordinal) &&
                        string.Equals(cached.CpuId, detectedCpuId, StringComparison.OrdinalIgnoreCase))
                    {
                        matchedCpuId = cached.MatchedCpuId;
                        return cached.Refs;
                    }
                }

                try { oemBytes = File.ReadAllBytes(driverStorePath); }
                catch { oemBytes = null; }
            }
        }

        if (oemBytes is not null &&
            IntelDttConfigCodec.TryReadOemEpoReferences(oemBytes, detectedCpuId, out matchedCpuId, out var refs))
        {
            if (sourceKey is not null)
            {
                lock (_cacheLock)
                    _oemRefsCache = (sourceKey, detectedCpuId, matchedCpuId, refs);
            }
            return refs;
        }

        return new Dictionary<string, IntelEpoControlReference>(StringComparer.Ordinal);
    }

    private string? TryFindActiveServiceEpoConfig()
    {
        if (!OperatingSystem.IsWindows())
            return null;

        try
        {
            using var key = Registry.LocalMachine.OpenSubKey(@"SYSTEM\CurrentControlSet\Services\dptftcs");
            string? imagePath = key?.GetValue("ImagePath") as string;
            if (string.IsNullOrWhiteSpace(imagePath))
                return null;

            string expanded = Environment.ExpandEnvironmentVariables(imagePath).Trim().Trim('"');
            string? dir = Path.GetDirectoryName(expanded);
            if (string.IsNullOrEmpty(dir))
                return null;

            string candidate = Path.Combine(dir, "configuration", "epo.config");
            return File.Exists(candidate) ? candidate : null;
        }
        catch
        {
            return null;
        }
    }

    internal bool? ReadConfiguredEpoPolicy(string? knownDriverStoreEpoPath = null)
    {
        try
        {
            string? external = Path.Combine(Path.GetDirectoryName(_driverDataPath)!, "dtt.config");
            string? source = File.Exists(external) ? external : null;
            if (source is null)
            {
                string? oem = knownDriverStoreEpoPath ?? FindInstalledDriverStoreEpoConfig();
                if (oem is not null)
                    source = Path.Combine(Path.GetDirectoryName(oem)!, "dtt.config");
            }
            if (source is null || !File.Exists(source))
                return null;

            string? cpuId = IntelDttConfigCodec.GetCurrentPlatformCpuId();
            var info = new FileInfo(source);
            long mtimeTicks = info.LastWriteTimeUtc.Ticks;
            long length = info.Length;
            lock (_cacheLock)
            {
                if (_policyCache is { } cached &&
                    string.Equals(cached.SourcePath, source, StringComparison.OrdinalIgnoreCase) &&
                    cached.LastWriteUtcTicks == mtimeTicks &&
                    cached.Length == length &&
                    string.Equals(cached.CpuId, cpuId, StringComparison.OrdinalIgnoreCase))
                {
                    return cached.Value;
                }
            }

            var segments = IntelDttConfigCodec.DecodeSegments(File.ReadAllBytes(source));
            bool? configured = IntelDttConfigCodec.ReadEpoDefaultPolicy(segments, cpuId);
            lock (_cacheLock)
                _policyCache = (source, mtimeTicks, length, cpuId, configured);
            return configured;
        }
        catch
        {
            // An unreadable or unfamiliar policy file is not proof EPO is absent.
            return null;
        }
    }

    internal bool? IsEpoPolicyEffective(string? knownDriverStoreEpoPath = null) =>
        _serviceController.IsEpoPolicyLoaded() ?? ReadConfiguredEpoPolicy(knownDriverStoreEpoPath);

    public bool IsEpoStackRunning() =>
        _serviceController.IsAnyServiceRunning() && IsEpoPolicyEffective() != false;

    public IntelEpoOverrideStatus GetStatus()
    {
        string? driverStorePath = FindInstalledDriverStoreEpoConfig();
        if (driverStorePath is null)
            return IntelEpoOverrideStatus.NotAvailable;

        IntelEpoOverrideState? state = _loadState();
        if (state is null || string.IsNullOrEmpty(state.GeneratedOverrideSha256))
            return _serviceController.IsAnyServiceInstalled() && IsEpoPolicyEffective(driverStorePath) != false
                ? IntelEpoOverrideStatus.Inactive : IntelEpoOverrideStatus.NotAvailable;

        if (!File.Exists(_driverDataPath))
            return IntelEpoOverrideStatus.ModifiedExternally;

        string currentDriverDataSha = ComputeFileSha256Hex(_driverDataPath);
        if (!string.Equals(currentDriverDataSha, state.GeneratedOverrideSha256, StringComparison.OrdinalIgnoreCase))
            return IntelEpoOverrideStatus.ModifiedExternally;

        string currentOemSha = ComputeFileSha256Hex(driverStorePath);
        return string.Equals(currentOemSha, state.SourceOemSha256, StringComparison.OrdinalIgnoreCase)
            ? IntelEpoOverrideStatus.ActiveUpToDate
            : IntelEpoOverrideStatus.StaleDriverUpdated;
    }

    public IntelEpoOverrideOperationResult Apply(IReadOnlySet<string>? targetCpuIds = null)
    {
        IntelEpoOverrideStatus currentStatus = GetStatus();
        if (currentStatus == IntelEpoOverrideStatus.NotAvailable)
        {
            return new(false, false, false, currentStatus,
                "Intel EPO override is unavailable: no installed EPO policy or OEM epo.config was found.");
        }

        if (currentStatus == IntelEpoOverrideStatus.ActiveUpToDate)
        {
            if (_loadState() is { PendingApply: true } pending)
            {
                var completed = pending.Clone();
                completed.PendingApply = false;
                _saveState(completed);
            }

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
        // When recovering from an interrupted pre-write journal (PendingApply), preserve the original pre-apply backup.
        byte[] sourceBytes;
        bool matchesRecordedPendingPreState = existingState is { PendingApply: true } && MatchesPreApplyBackup(existingDriverDataBytes, existingState);
        if (matchesRecordedPendingPreState)
        {
            sourceBytes = hadPreExistingExternal && !string.IsNullOrEmpty(preExistingExternalBase64)
                ? Convert.FromBase64String(preExistingExternalBase64)
                : driverStoreBytes;
        }
        else if (existingDriverDataBytes is not null &&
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
        }

        IReadOnlyList<string> segments = IntelDttConfigCodec.DecodeSegments(sourceBytes);
        var (modifiedSegments, strippedCount) = IntelDttConfigCodec.StripConflictingEpoProcessorSettings(segments, targetCpuIds);
        if (strippedCount == 0 && !sourceBytes.AsSpan().SequenceEqual(driverStoreBytes))
        {
            sourceBytes = driverStoreBytes;
            segments = IntelDttConfigCodec.DecodeSegments(sourceBytes);
            (modifiedSegments, strippedCount) = IntelDttConfigCodec.StripConflictingEpoProcessorSettings(segments, targetCpuIds);
        }
        if (strippedCount == 0)
        {
            return new(false, false, false, currentStatus,
                "No conflicting FrequencyCap* entries were found in OEM epo.config.");
        }

        byte[] encoded = IntelDttConfigCodec.EncodeSegments(modifiedSegments);
        if (!IntelDttConfigCodec.ValidateModifiedEpoConfig(encoded, segments.Count, targetCpuIds, out string? validationError))
        {
            return new(false, false, false, currentStatus,
                $"Generated epo.config failed validation: {validationError}");
        }

        string encodedSha = ComputeSha256Hex(encoded);
        var pendingState = new IntelEpoOverrideState
        {
            SourceDriverStorePath = driverStorePath,
            SourceOemSha256 = driverStoreSha,
            GeneratedOverrideSha256 = encodedSha,
            HadPreExistingExternalOverride = hadPreExistingExternal,
            PreExistingExternalOverrideBase64 = preExistingExternalBase64,
            PendingApply = true
        };
        _saveState(pendingState);

        WriteFileAtomic(_driverDataPath, encoded);

        if (!_serviceController.RestartRunningServices(out string? svcError))
        {
            string message = RollBackAfterRestartFailure(existingDriverDataBytes, svcError);
            _saveState(existingState);
            return new(false, false, false, GetStatus(), message);
        }

        var nextState = pendingState.Clone();
        nextState.PendingApply = false;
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

        byte[]? currentBytes = File.Exists(_driverDataPath) ? File.ReadAllBytes(_driverDataPath) : null;
        if (state.PendingApply && MatchesPreApplyBackup(currentBytes, state))
        {
            _saveState(null);
            return new(true, false, false, GetStatus(),
                "No PreySense Intel EPO override is active.");
        }

        if (currentBytes is not null &&
            !string.Equals(ComputeSha256Hex(currentBytes), state.GeneratedOverrideSha256, StringComparison.OrdinalIgnoreCase))
        {
            return new(false, false, false, IntelEpoOverrideStatus.ModifiedExternally,
                "Intel EPO configuration changed outside PreySense. The current file and saved backup were preserved.");
        }

        byte[]? backupBytes = state.HadPreExistingExternalOverride && !string.IsNullOrEmpty(state.PreExistingExternalOverrideBase64)
            ? Convert.FromBase64String(state.PreExistingExternalOverrideBase64)
            : null;
        RestoreFileState(backupBytes);

        if (!_serviceController.RestartRunningServices(out string? svcError))
        {
            string message = RollBackAfterRestartFailure(currentBytes, svcError);
            return new(false, false, false, GetStatus(), message);
        }

        _saveState(null);
        return new(true, true, true, GetStatus(),
            state.HadPreExistingExternalOverride
                ? "Restored pre-existing external Intel EPO configuration override."
                : "Removed PreySense Intel EPO override and restored OEM configuration.");
    }

    private static bool MatchesPreApplyBackup(byte[]? currentBytes, IntelEpoOverrideState state)
    {
        if (!state.HadPreExistingExternalOverride)
            return currentBytes is null;
        if (currentBytes is null || string.IsNullOrEmpty(state.PreExistingExternalOverrideBase64))
            return false;
        byte[] expected = Convert.FromBase64String(state.PreExistingExternalOverrideBase64);
        return currentBytes.AsSpan().SequenceEqual(expected);
    }

    private string RollBackAfterRestartFailure(byte[]? previousBytes, string? error)
    {
        string failure = error ?? "Failed to restart the Intel DTT stack.";
        try
        {
            RestoreFileState(previousBytes);
            return _serviceController.RestartRunningServices(out string? rollbackError)
                ? $"{failure} Restored and reloaded the previous EPO configuration."
                : $"{failure} Restored the previous EPO file, but reload failed: {rollbackError}";
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            return $"{failure} Could not restore the previous EPO file: {ex.Message}";
        }
    }

    private void RestoreFileState(byte[]? previousBytes)
    {
        if (previousBytes is not null)
            WriteFileAtomic(_driverDataPath, previousBytes);
        else if (File.Exists(_driverDataPath))
            File.Delete(_driverDataPath);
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
