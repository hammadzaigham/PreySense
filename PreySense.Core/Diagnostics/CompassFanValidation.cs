using System.Diagnostics;
using System.Text.Json;
using PreySense.Core.Hardware;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Core.Diagnostics;

public static class CompassFanValidation
{
    private const ushort Chip = 0x5570;
    private const byte Performance = 4;
    private const byte PerformanceSlot = 2;
    private const byte CpuStage = 5;

    public static int Run(string reportPath)
    {
        var samples = new List<object>();
        var writes = new List<object>();
        var snapshots = new List<object>();
        using var report = new StreamWriter(new FileStream(reportPath, FileMode.CreateNew, FileAccess.Write));
        var identity = new SystemHardwareDiagnosticsProbe();
        var signature = new FanReferenceIdentity(identity.ReadModel(), identity.ReadBiosVersion(), identity.ReadEcFirmwareVersion());
        var result = Execute();
        report.WriteLine(JsonSerializer.Serialize(new { signature, result, samples, writes, snapshots },
            new JsonSerializerOptions { WriteIndented = true }));
        return result.WriteVerified && result.SamplingCompleted && result.Restored ? 0 : 1;

        CompassFanProbeTransaction.Result Execute()
        {
            if (!CompassFanReference.Matches(signature))
                return new(false, false, false, "Requires PHN16-71 BIOS V1.20 / EC 1.05.");
            if (OtherControllersRunning())
                return new(false, false, false, "Another fan-control application is running.");

            using var wmi = new WmiController();
            var backend = CpuDriverRuntime.Backend;
            if (backend is null)
                return new(false, false, false, CpuDriverRuntime.Status);

            bool ReadState(out byte stage)
            {
                stage = 0;
                return wmi.TryGetPowerProfileWmi(out byte mode) && mode == Performance &&
                    backend.TryReadIteEcChipId(out ushort chip, out _, out _) && chip == Chip &&
                    backend.TryReadIteEcXramByte(0x0554, out byte slot, out _) && slot == PerformanceSlot &&
                    backend.TryReadIteEcXramByte(0x0555, out stage, out _);
            }

            CompassFanProbeTransaction.Snapshot? ReadCoherent()
            {
                var first = new byte[132];
                var second = new byte[132];
                if (!ReadState(out byte stage) ||
                    !backend.TryReadIteEcXramBytes(0x0800, first, out _) ||
                    !backend.TryReadIteEcXramBytes(0x0800, second, out _) ||
                    !ReadState(out byte after) || after != stage || !first.AsSpan().SequenceEqual(second))
                    return null;
                snapshots.Add(new { mode = Performance, stage, table = Convert.ToHexString(first) });
                return new(Performance, stage, first);
            }

            bool Sample(string phase)
            {
                bool ac = wmi.TryGetPowerStatus(out bool onAc, out _) && onAc;
                int cpu = wmi.CpuTemp, gpu = wmi.GpuTemp;
                bool tach = EcDiagnosticsReader.TryReadFanRpmsEram(backend, signature.Model, out int cpuRpm, out int gpuRpm);
                samples.Add(new { phase, ac, cpu, gpu, cpuRpm, gpuRpm, tach });
                return ac && cpu is > 0 and < 75 && gpu is > 0 and < 75 && tach &&
                    cpuRpm is > 0 and < 10000 && gpuRpm is >= 0 and < 10000;
            }

            if (!wmi.BothFansReadBackAuto() || !Sample("baseline"))
                return new(false, false, false, "Both fans must be in OEM Auto on AC with valid, cool telemetry.");

            bool Write(ushort address, byte value, byte[] expectedTable)
            {
                bool applying = value == 0xC4;
                string detail = "Probe write preconditions failed.";
                bool success = address == 0x0839 && (value is 0x92 or 0xC4) &&
                    (!applying || (Sample("prewrite") && wmi.BothFansReadBackAuto())) &&
                    ReadCoherent() is { } fresh && (!applying || fresh.CpuStage == CpuStage) &&
                    fresh.Table.AsSpan().SequenceEqual(expectedTable) &&
                    backend.TryWriteIteEcXramBytes(address, [value], out detail, requiredChipId: Chip);
                writes.Add(new { address, value, success, detail });
                return success;
            }

            bool Observe()
            {
                var timer = Stopwatch.StartNew();
                while (timer.Elapsed < TimeSpan.FromSeconds(4))
                {
                    if (!ReadState(out byte stage) || stage != CpuStage || !Sample("modified"))
                        return false;
                    Thread.Sleep(250);
                }
                return true;
            }

            return CompassFanProbeTransaction.Run(ReadCoherent, Write, Observe);
        }
    }

    private static bool OtherControllersRunning()
    {
        var processes = Process.GetProcesses();
        try
        {
            return processes.Any(process => process.Id != Environment.ProcessId &&
                (process.ProcessName.StartsWith("PreySense", StringComparison.OrdinalIgnoreCase) ||
                 process.ProcessName.StartsWith("PredatorSense", StringComparison.OrdinalIgnoreCase) ||
                 process.ProcessName.StartsWith("NitroSense", StringComparison.OrdinalIgnoreCase)));
        }
        finally
        {
            foreach (var process in processes) process.Dispose();
        }
    }
}
