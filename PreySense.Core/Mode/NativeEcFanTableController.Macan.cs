using System.Text.Json;
using PreySense.Core.Diagnostics;
using PreySense.Core.Hardware;
using PreySense.Helpers;

namespace PreySense.Mode;

public static partial class NativeEcFanTableController
{
    // The probe can only raise one active normal-stage target. It preserves every other byte.
    internal static bool TryCompileMacanProbe(FactoryFanTable factory, int stage, out byte[] candidate)
    {
        candidate = [];
        if (stage < 1 || stage >= factory.LastNormalStageIndex())
            return false;

        int original = factory.Stages[stage].CpuTargetRpm;
        int target = Math.Min(original + 300, factory.Stages[stage + 1].CpuTargetRpm);
        if (original <= 0 || target - original < 150)
            return false;

        var stages = factory.Stages.Take(WritableStageCount).Select(s => new NativeEcStageConfig
        {
            CpuRiseC = s.CpuRiseC,
            CpuFallC = s.CpuFallC,
            GpuRiseC = s.GpuRiseC,
            GpuFallC = s.GpuFallC,
            CpuTargetRpm = s.Index == stage ? target : s.CpuTargetRpm,
            GpuTargetRpm = s.GpuTargetRpm,
            TransitionCounter = s.TransitionCounterRaw,
            FilterEnabled = s.FilterFlagRaw != 0
        }).ToArray();

        if (!TryEncodeNativeStages(stages, factory, out candidate))
            return false;

        byte[] baseline = EncodeFactoryTable(factory);
        int offset = stage * RecordSize + 6;
        return candidate.AsSpan(0, offset).SequenceEqual(baseline.AsSpan(0, offset)) &&
            candidate.AsSpan(offset + 2).SequenceEqual(baseline.AsSpan(offset + 2));
    }

    /// <summary>Runs a bounded, opt-in Macan target and restoration probe on a worker thread.</summary>
    public static int RunMacanFanValidation(string reportPath)
    {
#if PREYSENSE_EXPERIMENTAL
        using var report = new FileStream(reportPath, FileMode.CreateNew, FileAccess.Write);
        using var wmi = new WmiController();
        var identity = wmi.GetSystemIdentity();
        var readings = new List<object>();
        bool attempted = false, applied = false, restored = false;
        string result;
        try { result = Execute(); }
        catch (Exception ex)
        {
            result = attempted && !restored
                ? $"Validation failed: {ex.Message}. Restart the laptop to reload the firmware table."
                : $"Validation failed: {ex.Message}";
        }
        JsonSerializer.Serialize(report, new { identity, attempted, applied, restored, result, readings },
            new JsonSerializerOptions { WriteIndented = true });
        return applied && restored ? 0 : 1;

        string Execute()
        {
            if (!MacanFanReference.Matches(identity))
                return "Requires Predator PHN16-73 / Macan_ARX / BIOS V1.28 / EC 1.08.";
            if (CompassFanValidation.OtherControllersRunning())
                return "Close PreySense and other fan-control applications before testing.";
            var backend = CpuDriverRuntime.Backend;
            if (backend is null || !backend.IsInitialized)
                return "PreySenseDriver is unavailable.";
            if (!MacanFanReference.TryReadCoolingGroup(backend, out int group, out var selectorDetail))
                return selectorDetail ?? "Macan cooling group could not be read.";
            var power = EcDiagnosticsReader.ReadSnapshot(backend, identity.Model);
            readings.Add(new { power.RawActpCode, power.FirmwareCalculatedAdapterWatts, power.ChargerInputCurrentRegister });
            if (!wmi.BothFansReadBackAuto() || !wmi.TryGetPowerProfileWmi(out byte mode))
                return "Select Auto fans and confirm the current performance mode before testing.";
            var factory = MacanFanReference.GetFactoryTable(mode, group);
            if (factory is null || !backend.TryReadIteEcXramByte(FanmAddress, out byte fanm, out _) ||
                fanm != MacanFanReference.GetRelativeSlot(mode))
                return "Recognized Macan factory performance mode required.";
            int slot = group * 5 + fanm;
            byte[] baseline = EncodeFactoryTable(factory);
            if (!SameSelection() || !MacanFanReference.MatchesFactoryRecords(slot, baseline) ||
                !VerifyRestoredBytes(backend, baseline, fanm))
                return "The complete running table and selectors must match the Macan factory baseline.";
            if (!ReadThermals(out var initial) || initial.FanStage is not int stage ||
                !TryCompileMacanProbe(factory, stage, out byte[] candidate))
                return "The current CPU stage does not provide room for a bounded fan increase. Try Performance on AC at idle.";

            int targetOffset = stage * RecordSize + 6;
            readings.Add(new { mode, group, slot, stage, initial, factoryCpuTarget = factory.Stages[stage].CpuTargetRpm,
                requestedCpuTarget = (candidate[targetOffset] << 8) | candidate[targetOffset + 1],
                baselineTable = Convert.ToHexString(baseline), proposedTable = Convert.ToHexString(candidate) });
            if (!Sample("baseline", stage, 3) || CompassFanValidation.OtherControllersRunning() ||
                !wmi.BothFansReadBackAuto() || !VerifyRestoredBytes(backend, baseline, fanm) || !SameSelection())
                return "Factory state or CPU fan stage changed before the probe. No write was attempted.";

            attempted = true;
            string detail;
            try
            {
                applied = TryWriteRpmWord(backend, baseline, candidate, targetOffset, fanm, raising: true, out detail) &&
                    VerifyRestoredBytes(backend, candidate, fanm) && SameSelection();
                if (applied)
                {
                    bool sameStage = Sample("modified", stage, 15);
                    detail = sameStage ? "Write readback verified." : "Write readback verified. Tach comparison inconclusive.";
                }
            }
            finally
            {
                byte[] live = new byte[TableSizeBytes];
                restored = SameSelection() &&
                    (VerifyRestoredBytes(backend, baseline, fanm) ||
                     (backend.TryReadIteEcXramBytes(TableBaseAddress, live, out _) &&
                      live.AsSpan(0, targetOffset).SequenceEqual(baseline.AsSpan(0, targetOffset)) &&
                      live.AsSpan(targetOffset + 2).SequenceEqual(baseline.AsSpan(targetOffset + 2)) &&
                      (live[targetOffset] == baseline[targetOffset] || live[targetOffset] == candidate[targetOffset]) &&
                      (live[targetOffset + 1] == baseline[targetOffset + 1] || live[targetOffset + 1] == candidate[targetOffset + 1]) &&
                      SameSelection() &&
                      TryWriteRpmWord(backend, live, baseline, targetOffset, fanm,
                          raising: ((live[targetOffset] << 8) | live[targetOffset + 1]) <
                              factory.Stages[stage].CpuTargetRpm, out _) &&
                      VerifyRestoredBytes(backend, baseline, fanm) && SameSelection()));
            }
            if (restored)
            {
                Sample("restored", stage, 6);
                return detail + " Exact 132-byte factory restoration verified.";
            }
            return detail + " Factory restoration could not be verified. Restart the laptop to reload the firmware table.";

            bool SameSelection() =>
                backend.TryReadIteEcXramByte(MacanFanReference.LoadedSlotAddress, out byte actualSlot, out _) &&
                actualSlot == slot &&
                backend.TryReadIteEcXramByte(MacanFanReference.VariantSelectorAddress, out byte selector, out _) &&
                MacanFanReference.DecodeCoolingGroup(selector) == group &&
                CheckActiveMode(backend, fanm, out _);

            bool ReadThermals(out EcThermalTelemetry telemetry) =>
                EcDiagnosticsReader.TryReadThermalTelemetryEram(backend, identity.Model, out telemetry) &&
                telemetry.CpuTempC is > 0 and < 75 && telemetry.GpuTempC is null or < 75 &&
                telemetry.CpuRpm is > 0;

            bool Sample(string phase, int expectedStage, int count)
            {
                for (int i = 0; i < count; i++)
                {
                    if (!SameSelection() || !ReadThermals(out var sample) || sample.FanStage != expectedStage)
                        return false;
                    readings.Add(new { phase, sample });
                    if (i + 1 < count) Thread.Sleep(300);
                }
                return true;
            }
        }
#else
        throw new InvalidOperationException("Macan EC validation requires an experimental build.");
#endif
    }
}
