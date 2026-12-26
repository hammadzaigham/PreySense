using PreySense.GpuPower.Runtime;
using PreySense.GpuPower.Runtime.Windows;
using PreySense.GpuPower.Core;
using System.Text.Json;

namespace PreySense.GpuPower.Windows;

public sealed class NativeRuntimeTransport : IRuntimeTransport
{
    private readonly ReadOnlyReader reader = new();
    private bool disposed;
    private readonly bool authorizedExperiment;
    private readonly bool allowWake;

    public NativeRuntimeTransport(bool authorizedExperiment = false, bool allowWake = false)
    {
        this.authorizedExperiment = authorizedExperiment;
        this.allowWake = allowWake;
    }

    private async Task<PowerSnapshot> ReadSingleGpuAsync(string? identity, CancellationToken token)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        var rows = await reader.ReadAsync(token, allowWake);
        var matches = rows.Where(row => row.Binding.Readable &&
            (identity == null || row.Binding.Physical?.InstanceHash == identity)).ToArray();
        if (matches.Length != 1)
            throw new InvalidOperationException(DescribeBindingFailure(rows, matches.Length, identity is not null));
        return matches[0];
    }

    public async Task<RuntimeObservation> ReadAsync(string? identity, CancellationToken token)
    {
        var gpu = await ReadSingleGpuAsync(identity, token);
        string id = gpu.Binding.Physical?.InstanceHash ?? "";
        uint? f7 = null, f8 = null, fe = null;
        uint? pcfRuntimeMw = null;
        uint? unoverriddenBaselineMw = null;
        uint? bank6OverrideMw = null;
        uint? bank7OverrideMw = null;
        RuntimeQualification qualification;
        string details = "PCF V2 Type 4 Bank 5 PCF Runtime path.";
        try
        {
            using var native = new WindowsRawRmSession(new(gpu.Binding.Physical!.Bdf, gpu.Binding.Physical.DriverBinding ?? ""));
            var (pcf, legacyF7, legacyF8, legacyFe) = ProbePcf(native.TryReadPcfTelemetrySummary, native.Read);
            (f7, f8, fe) = (legacyF7, legacyF8, legacyFe);
            bool elevated = IsElevated();
            if (pcf.Bank5OverrideMw.HasValue)
                pcfRuntimeMw = pcf.Bank5OverrideMw;
            unoverriddenBaselineMw = pcf.UnoverriddenBank0 is { TargetMw: > 0 }
                ? pcf.UnoverriddenBank0.TargetMw
                : pcf.UnoverriddenBank0 is { TotalMw: > 0 }
                    ? pcf.UnoverriddenBank0.TotalMw
                    : null;
            bank6OverrideMw = pcf.Bank6OverrideMw is > 0 and < uint.MaxValue ? pcf.Bank6OverrideMw : null;
            bank7OverrideMw = pcf.Bank7OverrideMw is > 0 and < uint.MaxValue ? pcf.Bank7OverrideMw : null;
            bool setInterfacePresent = native.HasPcfSetInterface;
            bool canWrite = pcfRuntimeMw.HasValue && setInterfacePresent && authorizedExperiment && elevated;
            string qualDetails = !pcfRuntimeMw.HasValue
                ? "PCF V2 Bank 5 Runtime readback unavailable: " + pcf.Details
                : !setInterfacePresent
                ? "PCF V2 Runtime SET interface is unavailable."
                : !elevated
                ? "Administrator elevation is required to apply or clear."
                : !authorizedExperiment
                    ? "Write access is disabled on this read-only session."
                    : "PCF V2 Type 4 Bank 5 Runtime control ready.";
            qualification = new(canWrite, qualDetails, true, pcf.InitializationStatus);
        }
        catch (Exception ex) when (ex is not OutOfMemoryException)
        {
            qualification = new(false, "Raw Runtime transport unavailable: " + ex.Message);
        }
        decimal? minWatts = gpu.AdditionalMetrics?.GetValueOrDefault("PowerMinimumWatts");
        return new(id, gpu.Name, gpu.Driver, gpu.Vbios, gpu.ActiveMax, f7, f8, fe,
            gpu.Enforced, gpu.Draw, gpu.Temperature, qualification, details,
            PcfRuntimeMw: pcfRuntimeMw,
            MinimumWatts: minWatts,
            UnoverriddenBaselineMw: unoverriddenBaselineMw,
            Bank6OverrideMw: bank6OverrideMw,
            Bank7OverrideMw: bank7OverrideMw,
            Bdf: gpu.Binding.Physical?.Bdf,
            DriverBinding: gpu.Binding.Physical?.DriverBinding);
    }

    internal static (PcfTelemetryReadout Pcf, uint? F7, uint? F8, uint? FE) ProbePcf(
        Func<PcfTelemetryReadout> readPcf, Func<byte, uint> readSupplemental)
    {
        // Bank 5 discovery precedes and is independent of the optional legacy selectors.
        return (readPcf(), TryRead(0xF7), TryRead(0xF8), TryRead(0xFE));

        uint? TryRead(byte selector)
        {
            try { return readSupplemental(selector); }
            catch (Exception ex) when (ex is not (OutOfMemoryException or OperationCanceledException)) { return null; }
        }
    }

    internal static string DescribeBindingFailure(IReadOnlyList<PowerSnapshot> rows, int matches, bool requestedIdentity)
    {
        if (rows.Count == 0) return "Windows reported no NVIDIA adapters.";
        if (matches > 1) return "Multiple awake NVIDIA adapters matched; a unique GPU is required.";
        if (requestedIdentity && rows.Any(row => row.Binding.Readable))
            return "The requested NVIDIA adapter is no longer bound.";
        return string.Join(" ", rows.Select(row => row.Binding.Reason).Distinct());
    }

    /// <summary>Emits only capability observations and omits unique adapter identifiers.</summary>
    public async Task WriteCapabilityReportAsync(Stream destination, CancellationToken token)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        var rows = await reader.ReadAsync(token, allowWake);
        var bound = rows.Where(row => row.Binding.Readable).ToArray();
        PcfTelemetryReadout? pcf = null;
        bool? setInterfacePresent = null;
        bool? legacyRmQualified = null;
        string? sessionError = null;
        if (bound is [var gpu])
        {
            try
            {
                using var native = new WindowsRawRmSession(new(gpu.Binding.Physical!.Bdf, gpu.Binding.Physical.DriverBinding ?? ""));
                pcf = native.TryReadPcfTelemetrySummary();
                setInterfacePresent = native.HasPcfSetInterface;
                legacyRmQualified = native.Contract is not null;
            }
            catch (Exception ex) when (ex is not (OutOfMemoryException or OperationCanceledException))
            {
                sessionError = ex.Message.StartsWith("Raw RM ", StringComparison.Ordinal) ||
                    ex.Message.StartsWith("NVAPI interface ", StringComparison.Ordinal) ||
                    ex.Message.StartsWith("NVAPI initialization returned ", StringComparison.Ordinal) ||
                    ex.Message.StartsWith("NVAPI physical GPU enumeration returned ", StringComparison.Ordinal)
                    ? ex.Message : $"{ex.GetType().Name} (0x{ex.HResult:X8})";
            }
        }
        bool hasRange = bound is [var selected] && HasOperatingRange(selected);
        bool elevated = IsElevated();
        string outcome = bound.Length != 1 ? DescribeBindingFailure(rows, bound.Length, false)
            : sessionError is not null ? "NVIDIA runtime session could not open."
            : pcf?.Bank5OverrideMw is null ? "PCF V2 Bank 5 readback unavailable."
            : setInterfacePresent != true ? "PCF V2 Runtime SET interface is unavailable."
            : !hasRange ? "NVML direct power constraints are missing or invalid."
            : !elevated ? "PCF Bank 5 and the NVML range are readable. An elevated session is required for control."
            : "PCF Bank 5 and the NVML operating range are readable.";
        await JsonSerializer.SerializeAsync(destination, new
        {
            outcome,
            capturedUtc = DateTimeOffset.UtcNow,
            elevated,
            sessionError,
            setInterfacePresent,
            legacyRmQualified,
            pcfDetails = pcf?.Details,
            pcfBank5Status = pcf?.Bank5Status,
            pcfBank5OverrideMw = pcf?.Bank5OverrideMw,
            pcfBank0Status = pcf?.Bank0Status,
            pcfBank0MinMw = pcf?.Bank0?.MinMw,
            pcfBank0TotalMw = pcf?.Bank0?.TotalMw,
            adapters = rows.Select(row => new
            {
                row.Name, row.Driver, row.Vbios, row.Binding.Readable, row.Binding.Reason,
                nvmlConstraintsStatus = row.AdditionalMetrics?.GetValueOrDefault("PowerConstraintsStatus"),
                directMinimumWatts = row.AdditionalMetrics?.GetValueOrDefault("PowerMinimumWatts"),
                directMaximumWatts = row.ActiveMax,
                row.Enforced,
                fieldMinimumStatus = row.AdditionalMetrics?.GetValueOrDefault("NvmlFiPowerMinLimitStatus"),
                fieldMaximumStatus = row.AdditionalMetrics?.GetValueOrDefault("NvmlFiPowerMaxLimitStatus"),
                fieldMinimumWatts = row.AdditionalMetrics?.GetValueOrDefault("NvmlFiPowerMinLimitWatts"),
                fieldMaximumWatts = row.AdditionalMetrics?.GetValueOrDefault("NvmlFiPowerMaxLimitWatts"),
            })
        }, new JsonSerializerOptions { WriteIndented = true }, token);
    }

    internal static bool HasOperatingRange(PowerSnapshot gpu) =>
        gpu.AdditionalMetrics?.GetValueOrDefault("PowerMinimumWatts") is > 0 and decimal min &&
        gpu.ActiveMax is decimal max && max >= min;

    private static bool IsElevated()
    {
        using var identity = System.Security.Principal.WindowsIdentity.GetCurrent();
        return new System.Security.Principal.WindowsPrincipal(identity)
            .IsInRole(System.Security.Principal.WindowsBuiltInRole.Administrator);
    }

    public async Task<NativeGpuPowerLimits> GetNativeGpuPowerLimitsAsync(string? identity, CancellationToken token)
    {
        var gpu = await ReadSingleGpuAsync(identity, token);
        var extras = gpu.AdditionalMetrics;

        uint? f7 = null, f8 = null, fe = null;
        PcfTelemetryReadout? pcf = null;
        string rmFailure = "";
        try
        {
            using var native = new WindowsRawRmSession(new(gpu.Binding.Physical!.Bdf, gpu.Binding.Physical.DriverBinding ?? ""));
            try { f7 = native.Read(0xF7); } catch (Exception ex) when (ex is not OutOfMemoryException) { rmFailure = ex.Message; }
            try { f8 = native.Read(0xF8); } catch (Exception ex) when (ex is not OutOfMemoryException) { }
            try { fe = native.Read(0xFE); } catch (Exception ex) when (ex is not OutOfMemoryException) { }
            pcf = native.TryReadPcfTelemetrySummary();
        }
        catch (Exception ex) when (ex is not OutOfMemoryException)
        {
            rmFailure = ex.Message;
        }

        decimal? FiWatts(string key) => extras?.GetValueOrDefault(key + "Watts");
        int? FiStatus(string key) => extras?.GetValueOrDefault(key + "Status") is decimal d ? (int)d : null;

        PowerLimitField<decimal> ReconcileNvmlWatts(
            decimal? directValue,
            string directApiName,
            string fiKey,
            uint fiId,
            string extraDetails = "")
        {
            decimal? fiValue = FiWatts(fiKey);
            int? fiStatus = FiStatus(fiKey);
            string source = $"{directApiName} + NVML_FI_DEV_POWER_* ({fiId})";
            if (directValue.HasValue && fiValue.HasValue)
            {
                bool match = Math.Abs(directValue.Value - fiValue.Value) <= 0.001m;
                return new(
                    directValue,
                    source,
                    match ? TelemetryConfidence.Verified : TelemetryConfidence.Observed,
                    (match ? "Direct NVML and FieldId readback agree." : $"Direct={directValue} W, FieldId={fiValue} W.") +
                        (string.IsNullOrEmpty(extraDetails) ? "" : " " + extraDetails));
            }
            if (directValue.HasValue || fiValue.HasValue)
            {
                string activeSource = directValue.HasValue ? directApiName : $"NVML FieldId {fiId}";
                return new(directValue ?? fiValue, activeSource, TelemetryConfidence.Observed, extraDetails);
            }
            string unavailableDetail = fiStatus.HasValue
                ? $"Direct query and FieldId {fiId} unavailable (nvmlReturn={fiStatus.Value})."
                : $"Direct query and FieldId {fiId} unavailable.";
            return new(null, source, TelemetryConfidence.Unavailable, unavailableDetail);
        }

        var enforcedField = ReconcileNvmlWatts(gpu.Enforced, "nvmlDeviceGetEnforcedPowerLimit", "NvmlFiPowerCurrentLimit", 190);
        var defaultField = ReconcileNvmlWatts(gpu.Default, "nvmlDeviceGetPowerManagementDefaultLimit", "NvmlFiPowerDefaultLimit", 189);
        var maxField = ReconcileNvmlWatts(gpu.ActiveMax, "nvmlDeviceGetPowerManagementLimitConstraints(max)", "NvmlFiPowerMaxLimit", 188);
        var minField = ReconcileNvmlWatts(extras?.GetValueOrDefault("PowerMinimumWatts"),
            "nvmlDeviceGetPowerManagementLimitConstraints(min)", "NvmlFiPowerMinLimit", 187);

        decimal? instantDraw = FiWatts("NvmlFiPowerInstant");
        string instantNote = instantDraw.HasValue ? $"Instantaneous draw (FieldId 186): {instantDraw.Value:0.###} W." : "";
        var drawField = ReconcileNvmlWatts(gpu.Draw, "nvmlDeviceGetPowerUsage", "NvmlFiPowerAverage", 185, instantNote);

        var rawF7Field = f7 is > 0 and < uint.MaxValue
            ? new PowerLimitField<uint>(
                f7,
                "Raw RM 0x2080A632 (0xF7)",
                enforcedField.Value.HasValue && RuntimeSampling.EnforcedMatches(enforcedField.Value, f7.Value / 1000m)
                    ? TelemetryConfidence.Verified
                    : TelemetryConfidence.Observed,
                enforcedField.Value.HasValue ? $"NVML enforced = {enforcedField.Value:0.###} W." : "")
            : new PowerLimitField<uint>(null, "Raw RM 0x2080A632 (0xF7)", TelemetryConfidence.Unavailable,
                string.IsNullOrEmpty(rmFailure) ? "Raw F7 query returned invalid or unavailable value." : rmFailure);

        var rawF8Field = f8.HasValue
            ? new PowerLimitField<uint>(f8, "Raw RM 0x2080A632 (0xF8)", TelemetryConfidence.Observed,
                f8.Value == uint.MaxValue ? "Inactive sentinel (0xFFFFFFFF)." : $"Finite external cap {f8.Value / 1000m:0.###} W.")
            : new PowerLimitField<uint>(null, "Raw RM 0x2080A632 (0xF8)", TelemetryConfidence.Unavailable, rmFailure);

        var rawFeField = fe.HasValue
            ? new PowerLimitField<uint>(fe, "Raw RM 0x2080A632 (0xFE)", TelemetryConfidence.Observed,
                fe.Value == uint.MaxValue ? "Inactive sentinel (0xFFFFFFFF)." : $"Finite external cap {fe.Value / 1000m:0.###} W.")
            : new PowerLimitField<uint>(null, "Raw RM 0x2080A632 (0xFE)", TelemetryConfidence.Unavailable, rmFailure);

        uint? ToMw(decimal? watts) => watts.HasValue ? (uint?)Math.Round(watts.Value * 1000m) : null;
        var oemCeilingField = RuntimePcfPacket.InferOemModeCeiling(
            ToMw(defaultField.Value),
            ToMw(minField.Value),
            ToMw(maxField.Value),
            pcf?.Bank0,
            pcf?.Bank3,
            pcf?.Bank0Status ?? -1,
            pcf?.Bank3Status ?? -1);

        var pcfTotalConfidence = pcf?.Bank0 is { TotalMw: > 0 }
            ? (oemCeilingField.Confidence == TelemetryConfidence.Verified ? TelemetryConfidence.Verified : TelemetryConfidence.Observed)
            : TelemetryConfidence.Unavailable;
        var pcfTotalField = new PowerLimitField<uint>(
            pcf?.Bank0?.TotalMw,
            "PCF V2 GET Bank 0 Total (rec+0x08)",
            pcfTotalConfidence,
            pcf?.Details ?? rmFailure);

        var pcfTargetConfidence = pcf?.Bank0 is { TargetMw: > 0 }
            ? (oemCeilingField.Confidence == TelemetryConfidence.Verified ? TelemetryConfidence.Verified : TelemetryConfidence.Observed)
            : TelemetryConfidence.Unavailable;
        var pcfTargetField = new PowerLimitField<uint>(
            pcf?.Bank0?.TargetMw,
            "PCF V2 GET Bank 0 Target (rec+0x14)",
            pcfTargetConfidence,
            pcf?.Details ?? rmFailure);

        TelemetryConfidence bank5Confidence;
        if (pcf?.Bank5OverrideMw is not uint b5Value)
            bank5Confidence = TelemetryConfidence.Unavailable;
        else if (b5Value == 0 || (f7.HasValue && RuntimeSampling.Matches(f7, b5Value)))
            bank5Confidence = TelemetryConfidence.Verified;
        else
            bank5Confidence = TelemetryConfidence.Observed;

        var pcfBank5Field = new PowerLimitField<uint>(
            pcf?.Bank5OverrideMw,
            "PCF V2 GET Bank 5 Runtime Override (rec+0x80)",
            bank5Confidence,
            pcf?.Bank5OverrideMw is uint ov
                ? (ov == 0 ? "Inactive (0 mW; dynamic Bank 4 controls F7)." : $"Active override {ov} mW.")
                : (pcf?.Details ?? rmFailure));

        return new(
            gpu.Binding.Physical?.InstanceHash ?? "",
            gpu.Name,
            DateTimeOffset.UtcNow,
            enforcedField,
            rawF7Field,
            defaultField,
            maxField,
            minField,
            pcfTotalField,
            pcfTargetField,
            pcfBank5Field,
            rawF8Field,
            rawFeField,
            oemCeilingField,
            drawField);
    }

    public async Task SetPcfRuntimeAsync(string identity, uint target, CancellationToken token)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        if (!authorizedExperiment)
            throw new InvalidOperationException("Live PCF Runtime SET has not been authorized.");
        var rows = await reader.ReadAsync(token, allowWake);
        var bound = rows.Single(row => row.Binding.Readable && row.Binding.Physical?.InstanceHash == identity);
        if (!HasOperatingRange(bound) || bound.ActiveMax is not decimal max ||
            bound.AdditionalMetrics?.GetValueOrDefault("PowerMinimumWatts") is not decimal minimum ||
            target / 1000m < minimum || target / 1000m > max)
            throw new InvalidOperationException("Runtime target exceeds the freshly read active GPU limits.");
        token.ThrowIfCancellationRequested();
        using var native = new WindowsRawRmSession(new(bound.Binding.Physical!.Bdf, bound.Binding.Physical.DriverBinding ?? ""));
        _ = native.SetPcfBank5RuntimeOverride(target, authorizedExperiment, expectedExistingOverrideMw: null);
    }

    public async Task ClearPcfRuntimeAsync(string identity, CancellationToken token)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        if (!authorizedExperiment)
            throw new InvalidOperationException("Live PCF Runtime clear has not been authorized.");
        var rows = await reader.ReadAsync(token, allowWake);
        var bound = rows.Single(row => row.Binding.Readable && row.Binding.Physical?.InstanceHash == identity);
        token.ThrowIfCancellationRequested();
        using var native = new WindowsRawRmSession(new(bound.Binding.Physical!.Bdf, bound.Binding.Physical.DriverBinding ?? ""));
        _ = native.ClearPcfBank5RuntimeOverride(authorizedExperiment, expectedExistingOverrideMw: null);
    }

    public Task<SleepSafeWriteResult> SetPcfRuntimeSleepSafeAsync(SleepSafePcfContext context, uint targetMw, CancellationToken token) =>
        ExecutePcfRuntimeSleepSafeAsync(context, targetMw, isClear: false, token);

    public Task<SleepSafeWriteResult> ClearPcfRuntimeSleepSafeAsync(SleepSafePcfContext context, CancellationToken token) =>
        ExecutePcfRuntimeSleepSafeAsync(context, targetMw: null, isClear: true, token);

    private Task<SleepSafeWriteResult> ExecutePcfRuntimeSleepSafeAsync(
        SleepSafePcfContext context, uint? targetMw, bool isClear, CancellationToken token)
    {
        ObjectDisposedException.ThrowIf(disposed, this);
        token.ThrowIfCancellationRequested();
        if (!authorizedExperiment)
            return Task.FromResult(new SleepSafeWriteResult(RuntimeState.RejectedNoMutation,
                "Live PCF Runtime write has not been authorized.", targetMw, AppliedInD3: false, AdapterAwake: false));
        if (!IsElevated())
            return Task.FromResult(new SleepSafeWriteResult(RuntimeState.RejectedNoMutation,
                "Administrator elevation is required to apply or clear.", targetMw, AppliedInD3: false, AdapterAwake: false));
        if (!isClear && (targetMw is not uint mw || mw / 1000m < context.MinimumWatts || mw / 1000m > context.MaximumWatts))
            return Task.FromResult(new SleepSafeWriteResult(RuntimeState.ExternalConstraint,
                "Runtime target exceeds the qualified GPU limits.", targetMw, AppliedInD3: false, AdapterAwake: false));

        // Passive Windows SetupAPI check only (no NVML, no PCF GET, no wake).
        var adapters = WindowsAdapters.Read();
        var matches = adapters.Where(a => a.Identity.InstanceHash == context.Identity).ToArray();
        if (matches.Length != 1)
            return Task.FromResult(new SleepSafeWriteResult(RuntimeState.ExternalStateChanged,
                "Bound NVIDIA adapter is no longer uniquely present.", targetMw, AppliedInD3: false, AdapterAwake: false));

        var match = matches[0];
        if (!string.Equals(match.Identity.Bdf, context.Bdf, StringComparison.OrdinalIgnoreCase) ||
            !string.Equals(match.Identity.DriverBinding ?? "", context.DriverBinding, StringComparison.OrdinalIgnoreCase))
            return Task.FromResult(new SleepSafeWriteResult(RuntimeState.ExternalStateChanged,
                "Adapter PCI location or driver binding changed since qualification.", targetMw, AppliedInD3: false, AdapterAwake: false));

        if (match.PowerState == 1)
            return Task.FromResult(new SleepSafeWriteResult(RuntimeState.RejectedNoMutation,
                "NVIDIA adapter is awake in D0; use verified D0 transaction.", targetMw, AppliedInD3: false, AdapterAwake: true));

        if (match.PowerState is not (>= 2 and <= 4))
            return Task.FromResult(new SleepSafeWriteResult(RuntimeState.RejectedNoMutation,
                $"NVIDIA adapter power state ({match.PowerState?.ToString() ?? "unknown"}) is not a sleeping D-state.",
                targetMw, AppliedInD3: false, AdapterAwake: false));

        token.ThrowIfCancellationRequested();
        if (isClear)
            _ = WindowsRawRmSession.ClearPcfBank5RuntimeOverrideSleepSafe(authorizedExperiment);
        else
            _ = WindowsRawRmSession.SetPcfBank5RuntimeOverrideSleepSafe(targetMw!.Value, authorizedExperiment);

        return Task.FromResult(new SleepSafeWriteResult(
            RuntimeState.Verified,
            isClear
                ? "Sleep-safe PCF Bank 5 CLEAR dispatched in D3 (D0 verification pending)."
                : $"Sleep-safe PCF Bank 5 SET ({targetMw} mW) dispatched in D3 (D0 verification pending).",
            targetMw,
            AppliedInD3: true,
            AdapterAwake: false));
    }

    public Task SetRawF7Async(string identity, uint target, CancellationToken token) =>
        throw new NotSupportedException("Direct raw Runtime writes are unavailable.");

    public void Dispose()
    {
        if (disposed) return;
        disposed = true;
        NativeGpuMetrics.Release();
    }
}
