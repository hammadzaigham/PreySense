using System.ComponentModel;
using System.Runtime.InteropServices;
using System.ServiceProcess;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Helpers;

namespace PreySense.Mode;

public interface IPowerSchemeStore
{
    bool TryGetActiveScheme(out Guid scheme);
    bool TryGetEffectiveOverlayScheme(out Guid scheme);
    bool TryReadAcDc(Guid scheme, Guid setting, out uint ac, out uint dc);
    bool TryWriteAcDc(Guid scheme, Guid setting, uint ac, uint dc);
    bool TryApplyActiveScheme(Guid scheme);
    bool TryGetSchemePersonality(Guid scheme, out Guid personality)
    {
        personality = scheme;
        return true;
    }
    bool IsIntelEpoActive();
}

public sealed class PowrProfSchemeStore : IPowerSchemeStore
{
    private static readonly Guid ProcessorSubgroup = new("54533251-82be-4824-96c1-47b60b740d00");
    private static readonly Guid BalancedScheme = new("381b4222-f694-41f0-9685-ff5bb260df2e");
    private static readonly Guid NoSubgroup = new("fea3413e-7e05-4911-9a71-700331f1c294");
    private static readonly Guid PowerSchemePersonality = new("245d8541-3943-4422-b025-13a784f679b7");
    private const int ErrorServiceDoesNotExist = 1060;

    private readonly IPowerSchemeStore? _schemeStore;
    private readonly Func<string, bool> _isServiceRunning;

    public PowrProfSchemeStore()
        : this(null, null)
    {
    }

    internal PowrProfSchemeStore(IPowerSchemeStore? schemeStore, Func<string, bool>? isServiceRunning = null)
    {
        _schemeStore = schemeStore;
        _isServiceRunning = isServiceRunning ?? IsServiceRunning;
    }

    public bool TryGetActiveScheme(out Guid scheme)
    {
        if (_schemeStore is not null)
            return _schemeStore.TryGetActiveScheme(out scheme);

        scheme = Guid.Empty;
        if (!OperatingSystem.IsWindows())
            return false;

        uint error = PowerGetActiveScheme(0, out nint pointer);
        if (error != 0 || pointer == 0)
            return false;

        try
        {
            scheme = Marshal.PtrToStructure<Guid>(pointer);
            return true;
        }
        finally
        {
            LocalFree(pointer);
        }
    }

    public bool TryGetEffectiveOverlayScheme(out Guid scheme)
    {
        if (_schemeStore is not null)
            return _schemeStore.TryGetEffectiveOverlayScheme(out scheme);

        scheme = Guid.Empty;
        if (!OperatingSystem.IsWindows())
            return false;

        try
        {
            return PowerGetEffectiveOverlayScheme(out scheme) == 0;
        }
        catch (EntryPointNotFoundException)
        {
            try { return PowerGetActualOverlayScheme(out scheme) == 0; }
            catch (EntryPointNotFoundException) { return false; }
        }
    }

    public bool TryReadAcDc(Guid scheme, Guid setting, out uint ac, out uint dc)
    {
        if (_schemeStore is not null)
            return _schemeStore.TryReadAcDc(scheme, setting, out ac, out dc);

        ac = dc = 0;
        if (!OperatingSystem.IsWindows())
            return false;

        return PowerReadACValueIndex(0, in scheme, in ProcessorSubgroup, in setting, out ac) == 0
            && PowerReadDCValueIndex(0, in scheme, in ProcessorSubgroup, in setting, out dc) == 0;
    }

    public bool TryWriteAcDc(Guid scheme, Guid setting, uint ac, uint dc)
    {
        if (_schemeStore is not null)
            return _schemeStore.TryWriteAcDc(scheme, setting, ac, dc);

        if (!OperatingSystem.IsWindows())
            return false;

        uint acError = PowerWriteACValueIndex(0, in scheme, in ProcessorSubgroup, in setting, ac);
        uint dcError = PowerWriteDCValueIndex(0, in scheme, in ProcessorSubgroup, in setting, dc);
        if (acError == 0 && dcError == 0)
            return true;

        AppLogger.Log($"Windows processor policy write failed for {setting} (AC={acError}, DC={dcError}).");
        return false;
    }

    public bool TryApplyActiveScheme(Guid scheme)
    {
        if (_schemeStore is not null)
            return _schemeStore.TryApplyActiveScheme(scheme);

        if (!OperatingSystem.IsWindows())
            return false;

        uint error = PowerSetActiveScheme(0, in scheme);
        if (error == 0)
            return true;

        AppLogger.Log($"Windows processor policy could not refresh the active scheme (Win32 {error}).");
        return false;
    }

    public bool TryGetSchemePersonality(Guid scheme, out Guid personality)
    {
        if (_schemeStore is not null)
            return _schemeStore.TryGetSchemePersonality(scheme, out personality);

        personality = Guid.Empty;
        if (!OperatingSystem.IsWindows())
            return false;
        if (scheme == BalancedScheme)
        {
            personality = BalancedScheme;
            return true;
        }

        byte[] buffer = new byte[16];
        uint size = (uint)buffer.Length;
        uint error = PowerReadACValue(0, in scheme, in NoSubgroup, in PowerSchemePersonality, out _, buffer, ref size);
        if (error != 0 || size != 16)
            return false;

        personality = new Guid(buffer);
        return true;
    }

    private static bool IsServiceRunning(string serviceName)
    {
        try
        {
            using var service = new ServiceController(serviceName);
            return service.Status == ServiceControllerStatus.Running;
        }
        catch (InvalidOperationException ex) when (ex.InnerException is Win32Exception error)
        {
            if (error.NativeErrorCode != ErrorServiceDoesNotExist)
                AppLogger.Log($"Windows processor policy could not query {serviceName} (Win32 {error.NativeErrorCode}).");
            return false;
        }
    }

    public bool IsIntelEpoActive()
    {
        if (_schemeStore is null && !OperatingSystem.IsWindows())
            return false;

        // ipfsvc (ipf_uf.exe) hosts the PowrProf writer and dptftcs drives Intel DTT EPO.
        // EPO only applies to Balanced-personality schemes and enforces non-zero AC frequency/EPP settings.
        if (!_isServiceRunning("ipfsvc") || !_isServiceRunning("dptftcs"))
            return false;

        if (!TryGetActiveScheme(out Guid activeScheme))
            return false;

        bool isBalanced = activeScheme == BalancedScheme
            || (TryGetSchemePersonality(activeScheme, out Guid personality) && personality == BalancedScheme);
        if (!isBalanced)
            return false;

        return HasNonZeroAcSetting(activeScheme, WindowsProcessorPolicy.MaxFrequency)
            || HasNonZeroAcSetting(activeScheme, WindowsProcessorPolicy.MaxFrequencyClass1)
            || HasNonZeroAcSetting(activeScheme, WindowsProcessorPolicy.Epp)
            || HasNonZeroAcSetting(activeScheme, WindowsProcessorPolicy.EppClass1);
    }

    private bool HasNonZeroAcSetting(Guid scheme, Guid setting) =>
        TryReadAcDc(scheme, setting, out uint ac, out _) && ac > 0;

    [DllImport("powrprof.dll")]
    private static extern uint PowerGetActiveScheme(nint rootKey, out nint scheme);

    [DllImport("kernel32.dll")]
    private static extern nint LocalFree(nint allocation);

    [DllImport("powrprof.dll")]
    private static extern uint PowerGetEffectiveOverlayScheme(out Guid scheme);

    [DllImport("powrprof.dll")]
    private static extern uint PowerGetActualOverlayScheme(out Guid scheme);

    [DllImport("powrprof.dll")]
    private static extern uint PowerReadACValue(
        nint rootKey,
        in Guid scheme,
        in Guid subgroup,
        in Guid setting,
        out uint type,
        [Out] byte[] buffer,
        ref uint bufferSize);

    [DllImport("powrprof.dll")]
    private static extern uint PowerReadACValueIndex(nint rootKey, in Guid scheme, in Guid subgroup, in Guid setting, out uint value);

    [DllImport("powrprof.dll")]
    private static extern uint PowerReadDCValueIndex(nint rootKey, in Guid scheme, in Guid subgroup, in Guid setting, out uint value);

    [DllImport("powrprof.dll")]
    private static extern uint PowerWriteACValueIndex(nint rootKey, in Guid scheme, in Guid subgroup, in Guid setting, uint value);

    [DllImport("powrprof.dll")]
    private static extern uint PowerWriteDCValueIndex(nint rootKey, in Guid scheme, in Guid subgroup, in Guid setting, uint value);

    [DllImport("powrprof.dll")]
    private static extern uint PowerSetActiveScheme(nint rootKey, in Guid scheme);
}

public sealed record ProcessorPolicyRequest(
    bool ApplyEnabled,
    int? PCoreMaxFrequencyMhz = null,
    int? ECoreMaxFrequencyMhz = null,
    int? PCoreEpp = null,
    int? ECoreEpp = null,
    int? SchedulingPolicy = null,
    int? ShortSchedulingPolicy = null);

public sealed class ProcessorPolicySnapshot
{
    internal Dictionary<(Guid Scheme, Guid Setting), (OwnedValue? Ac, OwnedValue? Dc)> Entries { get; } = new();
    internal bool RefreshPending { get; set; }

    internal readonly record struct OwnedValue(uint Original, uint Applied, uint? PriorApplied = null)
    {
        internal OwnedValue? Match(uint current) =>
            current == Applied || current == PriorApplied ? new(Original, current) : null;
    }

    public static ProcessorPolicySnapshotState? ToState(ProcessorPolicySnapshot? snapshot)
    {
        if (snapshot is null)
            return null;

        var entries = snapshot.Entries
            .Where(kvp => kvp.Value.Ac is not null || kvp.Value.Dc is not null)
            .OrderBy(kvp => kvp.Key.Scheme)
            .ThenBy(kvp => kvp.Key.Setting)
            .Select(kvp => new ProcessorPolicySnapshotEntryState
            {
                Scheme = kvp.Key.Scheme,
                Setting = kvp.Key.Setting,
                Ac = ToOwnedValueState(kvp.Value.Ac),
                Dc = ToOwnedValueState(kvp.Value.Dc)
            })
            .ToList();

        if (entries.Count == 0 && !snapshot.RefreshPending)
            return null;

        return new ProcessorPolicySnapshotState
        {
            Entries = entries,
            RefreshPending = snapshot.RefreshPending
        };
    }

    public static ProcessorPolicySnapshot? FromState(ProcessorPolicySnapshotState? state)
    {
        if (state is null)
            return null;

        var snapshot = new ProcessorPolicySnapshot
        {
            RefreshPending = state.RefreshPending
        };

        if (state.Entries is not null)
        {
            foreach (var entry in state.Entries)
            {
                if (entry is null || entry.Scheme == Guid.Empty || entry.Setting == Guid.Empty)
                    continue;

                var ac = FromOwnedValueState(entry.Ac);
                var dc = FromOwnedValueState(entry.Dc);
                if (ac is null && dc is null)
                    continue;

                snapshot.Entries[(entry.Scheme, entry.Setting)] = (ac, dc);
            }
        }

        return snapshot.Entries.Count != 0 || snapshot.RefreshPending ? snapshot : null;
    }

    private static ProcessorPolicyOwnedValueState? ToOwnedValueState(OwnedValue? value) =>
        value is { } owned
            ? new ProcessorPolicyOwnedValueState
            {
                Original = owned.Original,
                Applied = owned.Applied,
                PriorApplied = owned.PriorApplied
            }
            : null;

    private static OwnedValue? FromOwnedValueState(ProcessorPolicyOwnedValueState? state) =>
        state is not null
            ? new OwnedValue(state.Original, state.Applied, state.PriorApplied)
            : null;
}

public sealed record ProcessorPolicyApplyResult(
    bool Success,
    bool ReadbackVerified,
    bool IntelEpoConflictDetected,
    IReadOnlyList<string> Warnings,
    string Summary,
    bool ObservedPolicyOverride = false);

public static class WindowsProcessorPolicy
{
    internal static readonly Guid MaxFrequency = new("75b0ae3f-bce0-45a7-8c89-c9611c25e100");
    internal static readonly Guid MaxFrequencyClass1 = new("75b0ae3f-bce0-45a7-8c89-c9611c25e101");
    internal static readonly Guid Epp = new("36687f9e-e3a5-4dbf-b1dc-15eb381c6863");
    internal static readonly Guid EppClass1 = new("36687f9e-e3a5-4dbf-b1dc-15eb381c6864");
    private static readonly Guid Scheduling = new("93b8b6dc-0698-4d1c-9ee4-0644e900c85d");
    private static readonly Guid ShortScheduling = new("bae08b81-2d5e-4688-ad6a-13243356654b");
    private static readonly IPowerSchemeStore DefaultStore = new PowrProfSchemeStore();
    private static readonly object Gate = new();

    public static ProcessorPolicyApplyResult Apply(ProcessorPolicyRequest request, ref ProcessorPolicySnapshot? snapshot) =>
        Apply(request, CpuEfficiencyTopology.Detect(), DefaultStore, ref snapshot);

    public static ProcessorPolicyApplyResult Apply(
        ProcessorPolicyRequest request, CpuTopologyInfo topology, ref ProcessorPolicySnapshot? snapshot) =>
        Apply(request, topology, DefaultStore, ref snapshot);

    public static ProcessorPolicyApplyResult Apply(
        ProcessorPolicyRequest request, CpuTopologyInfo topology, IPowerSchemeStore store, ref ProcessorPolicySnapshot? snapshot)
    {
        if (!request.ApplyEnabled)
            return RestoreAll(store, ref snapshot);

        var settings = new Dictionary<Guid, uint>();
        Add(topology.IsHybrid ? MaxFrequencyClass1 : MaxFrequency, request.PCoreMaxFrequencyMhz, 10000, nameof(request.PCoreMaxFrequencyMhz));
        Add(topology.IsHybrid ? EppClass1 : Epp, request.PCoreEpp, 100, nameof(request.PCoreEpp));
        if (topology.IsHybrid)
        {
            Add(MaxFrequency, request.ECoreMaxFrequencyMhz, 10000, nameof(request.ECoreMaxFrequencyMhz));
            Add(Epp, request.ECoreEpp, 100, nameof(request.ECoreEpp));
            Add(Scheduling, request.SchedulingPolicy, 5, nameof(request.SchedulingPolicy));
            Add(ShortScheduling, request.ShortSchedulingPolicy, 5, nameof(request.ShortSchedulingPolicy));
        }

        lock (Gate)
        {
            var operation = new Operation(store, snapshot ?? new());
            operation.IntelEpoConflictDetected =
                (request.PCoreMaxFrequencyMhz.HasValue || request.ECoreMaxFrequencyMhz.HasValue
                || request.PCoreEpp.HasValue || request.ECoreEpp.HasValue)
                && store.IsIntelEpoActive();
            operation.RestoreUnrequested(settings);
            if (settings.Count == 0)
                return operation.Finish(ref snapshot);

            if (store.TryGetActiveScheme(out Guid scheme))
            {
                bool hasOverlay = store.TryGetEffectiveOverlayScheme(out Guid overlay)
                    && overlay != scheme
                    && (overlay == AcerWmi.WindowsPowerOverlayEfficiency || overlay == AcerWmi.WindowsPowerOverlayPerformance);

                foreach (var (setting, value) in settings)
                {
                    operation.ApplySetting(scheme, setting, value, optional: false);
                    if (hasOverlay)
                        operation.ApplySetting(overlay, setting, value, optional: true);
                }
            }
            else
            {
                operation.ReportReadFailure("Could not read the active Windows power scheme.");
            }

            return operation.Finish(ref snapshot);
        }

        void Add(Guid setting, int? value, int maximum, string parameter)
        {
            if (value is not int index)
                return;
            ArgumentOutOfRangeException.ThrowIfNegative(index, parameter);
            ArgumentOutOfRangeException.ThrowIfGreaterThan(index, maximum, parameter);
            settings.Add(setting, (uint)index);
        }
    }

    public static ProcessorPolicyApplyResult RestoreAll(ref ProcessorPolicySnapshot? snapshot) =>
        RestoreAll(DefaultStore, ref snapshot);

    public static ProcessorPolicyApplyResult RestoreAll(IPowerSchemeStore store, ref ProcessorPolicySnapshot? snapshot)
    {
        lock (Gate)
        {
            var operation = new Operation(store, snapshot ?? new());
            operation.RestoreUnrequested();
            return operation.Finish(ref snapshot);
        }
    }

    private sealed class Operation(IPowerSchemeStore store, ProcessorPolicySnapshot state)
    {
        private readonly List<string> _warnings = [];
        private readonly Dictionary<(Guid Scheme, Guid Setting), uint> _appliedTargets = [];
        private bool _success = true;
        private bool _readbackVerified = true;
        private bool _observedPolicyOverride;

        public bool IntelEpoConflictDetected { get; set; }

        public void ApplySetting(Guid scheme, Guid setting, uint requested, bool optional)
        {
            var key = (scheme, setting);
            if (!store.TryReadAcDc(scheme, setting, out uint ac, out uint dc))
            {
                if (!optional || state.Entries.ContainsKey(key))
                    ReportReadFailure($"Could not read Windows processor setting {setting} before applying it.");
                return;
            }

            var previous = state.Entries.GetValueOrDefault(key);
            var ownedAc = previous.Ac?.Match(ac);
            var ownedDc = previous.Dc?.Match(dc);
            if (ac == requested && dc == requested)
            {
                Save(key, ownedAc, ownedDc);
                return;
            }

            var actual = WriteAndRead(key, (ac, dc), (requested, requested), out bool wrote);
            if (!optional)
                _appliedTargets[key] = requested;
            Save(key,
                CaptureApplied(ownedAc, ac, requested, actual?.Ac, wrote),
                CaptureApplied(ownedDc, dc, requested, actual?.Dc, wrote));
        }

        public void RestoreUnrequested(IReadOnlyDictionary<Guid, uint>? requested = null)
        {
            foreach (var (key, previous) in state.Entries.ToArray())
            {
                if (requested?.ContainsKey(key.Setting) == true)
                    continue;
                if (!store.TryReadAcDc(key.Scheme, key.Setting, out uint ac, out uint dc))
                {
                    ReportReadFailure($"Could not read Windows processor setting {key.Setting} before restoring it.");
                    continue;
                }

                var ownedAc = previous.Ac?.Match(ac);
                var ownedDc = previous.Dc?.Match(dc);
                if (ownedAc is not null || ownedDc is not null)
                {
                    var actual = WriteAndRead(key, (ac, dc), (ownedAc?.Original ?? ac, ownedDc?.Original ?? dc), out _);
                    if (actual is { } readback)
                    {
                        ownedAc = ownedAc?.Match(readback.Ac);
                        ownedDc = ownedDc?.Match(readback.Dc);
                    }
                }
                Save(key, ownedAc, ownedDc);
            }
        }

        public void ReportReadFailure(string warning)
        {
            _readbackVerified = false;
            ReportFailure(warning);
        }

        public ProcessorPolicyApplyResult Finish(ref ProcessorPolicySnapshot? snapshot)
        {
            if (state.RefreshPending)
            {
                // Reload the currently selected plan without reselecting a previous plan or an overlay.
                if (store.TryGetActiveScheme(out Guid scheme) && store.TryApplyActiveScheme(scheme))
                {
                    state.RefreshPending = false;
                    VerifyPostRefreshTargets();
                }
                else
                {
                    ReportFailure("Could not refresh the active Windows power scheme.");
                }
            }

            if (_observedPolicyOverride)
                _warnings.Add("Intel EPO or Windows overwrote one or more requested AC processor policy values.");
            else if (IntelEpoConflictDetected)
                _warnings.Add("Intel EPO is active and may override Windows processor frequency or EPP.");

            snapshot = state.Entries.Count != 0 || state.RefreshPending ? state : null;
            string summary = _success
                ? "Windows processor policy is up to date."
                : "Windows processor policy could not be fully applied or restored.";
            return new ProcessorPolicyApplyResult(
                _success,
                _readbackVerified,
                IntelEpoConflictDetected,
                _warnings.AsReadOnly(),
                summary,
                _observedPolicyOverride);
        }

        private void VerifyPostRefreshTargets()
        {
            foreach (var (key, expected) in _appliedTargets)
            {
                if (!store.TryReadAcDc(key.Scheme, key.Setting, out uint ac, out uint dc))
                    continue;
                if (ac == expected && dc == expected)
                    continue;

                _observedPolicyOverride = true;
                ReportReadFailure($"Windows processor setting {key.Setting} changed to AC={ac}/DC={dc} after scheme refresh (expected {expected}).");
                if (state.Entries.TryGetValue(key, out var entry))
                    Save(key, entry.Ac?.Match(ac), entry.Dc?.Match(dc));
            }
        }

        private (uint Ac, uint Dc)? WriteAndRead(
            (Guid Scheme, Guid Setting) key, (uint Ac, uint Dc) before, (uint Ac, uint Dc) target, out bool wrote)
        {
            wrote = store.TryWriteAcDc(key.Scheme, key.Setting, target.Ac, target.Dc);
            bool read = store.TryReadAcDc(key.Scheme, key.Setting, out uint ac, out uint dc);
            if (!wrote)
                ReportFailure($"Windows reported a partial or failed write for processor setting {key.Setting}.");
            if (!read || (ac, dc) != target)
            {
                if (wrote && read)
                    _observedPolicyOverride = true;
                ReportReadFailure($"Readback did not verify the AC and DC values for processor setting {key.Setting}.");
            }
            state.RefreshPending |= !read || (ac, dc) != before;
            return read ? (ac, dc) : null;
        }

        private static ProcessorPolicySnapshot.OwnedValue? CaptureApplied(
            ProcessorPolicySnapshot.OwnedValue? owned, uint before, uint requested, uint? actual, bool wrote)
        {
            if (actual.HasValue && actual != requested)
                return owned?.Match(actual.Value);
            if (before == requested)
                return owned;

            // A failed write with no readback can leave either the previous or the requested index stored.
            bool uncertain = !wrote && !actual.HasValue;
            uint original = owned?.Original ?? before;
            if (requested == original)
                return uncertain ? owned : null;
            return new ProcessorPolicySnapshot.OwnedValue(original, requested, uncertain ? owned?.Applied : null);
        }

        private void Save((Guid Scheme, Guid Setting) key, ProcessorPolicySnapshot.OwnedValue? ac, ProcessorPolicySnapshot.OwnedValue? dc)
        {
            if (ac is null && dc is null)
                state.Entries.Remove(key);
            else
                state.Entries[key] = (ac, dc);
        }

        private void ReportFailure(string warning)
        {
            _success = false;
            _warnings.Add(warning);
        }
    }
}
