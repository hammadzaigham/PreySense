using System.Text;
using PreySense.Core.Hardware;
using PreySense.Helpers;

namespace PreySense.Tests;

/// <summary>
/// Read-only USB-C / UCSI / EUBC live capture on PHN16S-71. No PD or charger writes.
/// Opt-in via PREYSENSE_RUN_HARDWARE_TESTS=1.
/// Run once on barrel power and once on USB-C-only power, then compare the artifact files.
/// </summary>
[TestClass]
[DoNotParallelize]
[TestCategory("Hardware")]
public class UsbCPdLiveCaptureHardwareTests
{
    [TestMethod]
    public void Hardware_UsbCPd_ReadOnlyEubcAndArbitrationSnapshot()
    {
        if (!string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_RUN_HARDWARE_TESTS"), "1", StringComparison.Ordinal))
            Assert.Inconclusive("Set PREYSENSE_RUN_HARDWARE_TESTS=1 to run physical hardware tests.");

        AcerEramRegion.Reset();
        var backend = CpuDriverRuntime.Backend;
        Assert.IsNotNull(backend, CpuDriverRuntime.Status);
        Assert.IsTrue(backend.IsInitialized, CpuDriverRuntime.Status);

        using var wmi = new WmiController();
        string model = wmi.GetSystemIdentity().Model ?? string.Empty;
        Assert.IsTrue(model.Contains("PHN16S-71", StringComparison.OrdinalIgnoreCase), model);

        var sb = new StringBuilder();
        sb.AppendLine($"capturedUtc={DateTime.UtcNow:yyyy-MM-dd HH:mm:ss}Z");
        sb.AppendLine($"model={model}");
        sb.AppendLine($"powerSource={wmi.ReadPowerSource()}");
        sb.AppendLine($"ucsiPnP=ACPI\\USBC000\\0 (see companion ucsi-pnp capture)");

        Assert.IsTrue(
            EcDiagnosticsReader.TryResolveVerifiedPredatorEramBase(backend, model, out ulong eramBase, out string eramEvidence),
            eramEvidence);
        ulong eubcBase = eramBase - 0x500UL + 0xB00UL; // ERAM 0xFE800500 -> EUBC 0xFE800B00
        sb.AppendLine($"eramBase=0x{eramBase:X8} eubcBase=0x{eubcBase:X8} ({eramEvidence})");

        byte ReadEubc(byte offset)
        {
            Assert.IsTrue(backend.ReadPhysicalByte(eubcBase + offset, out byte value), $"EUBC+0x{offset:X2}");
            return value;
        }

        ushort ReadEubcBe16(byte offset) => (ushort)((ReadEubc(offset) << 8) | ReadEubc((byte)(offset + 1)));

        ushort ReadXramBe16(ushort addr)
        {
            var bytes = new byte[2];
            Assert.IsTrue(backend.TryReadIteEcXramBytes(addr, bytes, out _), $"XRAM 0x{addr:X4}");
            return (ushort)((bytes[0] << 8) | bytes[1]);
        }

        byte pd0 = ReadEubc(0x16);
        byte pd1 = ReadEubc(0x27);
        byte typec0Lo = ReadEubc(0x17);
        byte typec0Hi = ReadEubc(0x18);
        byte typec1Lo = ReadEubc(0x28);
        byte typec1Hi = ReadEubc(0x29);
        byte src = ReadEubc(0x4D);
        byte srcMirror = ReadEubc(0x4A);
        byte tcp0 = ReadEubc(0x48);
        byte tcp1 = ReadEubc(0x49);
        byte trace = ReadEubc(0x4C);
        byte siliconId = ReadEubc(0x32);
        ushort i0 = ReadEubcBe16(0x40);
        ushort v0 = ReadEubcBe16(0x44);
        ushort i1 = ReadEubcBe16(0x42);
        ushort v1 = ReadEubcBe16(0x46);

        string session = src switch
        {
            0 => "battery",
            1 => "usb-c-pd0",
            2 => "usb-c-pd1",
            3 => "barrel",
            _ => $"unknown-{src}"
        };

        double Port0Volts = v0 * 0.05;
        double Port0Amps = i0 * 0.01;
        double Port1Volts = v1 * 0.05;
        double Port1Amps = i1 * 0.01;
        double Port0CalcW = Port0Volts * Port0Amps;
        double Port1CalcW = Port1Volts * Port1Amps;

        sb.AppendLine($"sessionClass={session}");
        sb.AppendLine($"usbCIsActiveSource={src is 1 or 2}");
        sb.AppendLine($"0x0B16(PD0)={pd0:X2} attached={(pd0 & 1) != 0} nibble={(pd0 & 0x1C):X2}");
        sb.AppendLine($"0x0B27(PD1)={pd1:X2} attached={(pd1 & 1) != 0} nibble={(pd1 & 0x1C):X2}");
        sb.AppendLine($"0x0B17/18 TYPEC0={typec0Lo:X2}{typec0Hi:X2}");
        sb.AppendLine($"0x0B28/29 TYPEC1={typec1Lo:X2}{typec1Hi:X2}");
        sb.AppendLine($"0x0B4D(activeSrc)={src} (0=bat 1=PD0 2=PD1 3=barrel) mirror0x0B4A={srcMirror} trace0x0B4C={trace:X2}");
        sb.AppendLine($"0x0B48/49 TCP watts={tcp0}/{tcp1}");
        sb.AppendLine($"0x0B32 siliconIdCandidate={siliconId:X2}");
        sb.AppendLine($"Port0 I/V raw BE={i0}/{v0} => {i0 * 10} mA / {v0 * 50} mV ({Port0Volts:0.###} V / {Port0Amps:0.###} A / calc {Port0CalcW:0.#} W)");
        sb.AppendLine($"Port1 I/V raw BE={i1}/{v1} => {i1 * 10} mA / {v1 * 50} mV ({Port1Volts:0.###} V / {Port1Amps:0.###} A / calc {Port1CalcW:0.#} W)");

        Assert.IsTrue(backend.ReadPhysicalByte(eramBase + 0x6D, out byte actp), "ACTP");
        Assert.IsTrue(EcDiagnosticsReader.TryReadEramUInt16Le(backend, eramBase + 0xDE, out ushort inputCurrent), "0x05DE");
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0A0C, out byte a0c, out string a0cDetail), a0cDetail);
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0130, out byte adapterId, out _), "0x0130");
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x013C, out byte hybridFlags, out _), "0x013C");
        var barrelLabelBytes = new byte[2];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x012E, barrelLabelBytes, out _), "0x012E");
        ushort barrelWattsLabel = (ushort)((barrelLabelBytes[0] << 8) | barrelLabelBytes[1]);
        ushort pdMinThreshold = ReadXramBe16(0x01CC);

        sb.AppendLine($"ACTP=0x{actp:X2} ({EcDiagnosticsReader.DecodeAdapterWattageFromActp(actp)} W label)");
        sb.AppendLine($"0x05DE InputCurrent staging raw={inputCurrent} (BQ sense units; wall watts unproven)");
        sb.AppendLine($"0x0A0C={a0c:X2} bit4(PD0 attach mirror)={(a0c & 0x10) != 0}");
        sb.AppendLine($"0x0130={adapterId:X2} barrelLabelWatts={barrelWattsLabel} pdMinThresholdWatts={pdMinThreshold}");
        sb.AppendLine($"0x013C hybridFlags=0x{hybridFlags:X2} hybridThrottleBit5={(hybridFlags & 0x20) != 0}");

        // Battery / charge status (MCUR signed LE at ERAM 0x7E).
        var snap = EcDiagnosticsReader.ReadSnapshot(backend, model);
        sb.AppendLine($"batteryTempC={snap.BatteryTemperatureC?.ToString("0.#") ?? "n/a"}");
        sb.AppendLine($"batteryVoltageMv={snap.BatteryVoltageMv?.ToString() ?? "n/a"}");
        sb.AppendLine($"batteryCurrentMa={snap.BatteryCurrentMa?.ToString() ?? "n/a"} (neg=discharge / hybrid supplement)");
        sb.AppendLine($"batteryChargeState={(snap.BatteryCurrentMa is int ma ? (ma < -50 ? "discharging" : ma > 50 ? "charging" : "idle") : "n/a")}");

        // Platform PECI staging + host MSR 0x65C.
        ushort raw08c2 = ReadXramBe16(0x08C2);
        ushort raw08c4 = ReadXramBe16(0x08C4);
        ushort raw08c6 = ReadXramBe16(0x08C6);
        ushort raw05a4 = 0;
        if (EcDiagnosticsReader.TryReadEramUInt16Le(backend, eramBase + 0xA4, out ushort hybridRaw))
            raw05a4 = hybridRaw;
        // 05A4 is stored BE in diagnostics reader path via XRAM — ERAM LE read may differ; also try BE from XRAM if mapped.
        // Prefer the diagnostic snapshot values when present.
        sb.AppendLine($"EC PL1/PL2 requestedW={snap.EcRequestedPl1Watts?.ToString("0.#") ?? "n/a"}/{snap.EcRequestedPl2Watts?.ToString("0.#") ?? "n/a"}");
        sb.AppendLine($"platformPeci08C2/C4/C6 raw=0x{raw08c2:X4}/0x{raw08c4:X4}/0x{raw08c6:X4} => {raw08c2 * 0.125:0.#}/{raw08c4 * 0.125:0.#}/{raw08c6 * 0.125:0.#} W");
        sb.AppendLine($"hybridPeci05A4 snapRaw={snap.HybridPeciLimit05A4Raw?.ToString("X4") ?? "n/a"} eramLeProbe=0x{raw05a4:X4}");

        var pl = new CpuPowerLimitController(backend);
        var pkg = pl.ReadMsrPowerLimits();
        var platform = pl.ReadMsrPlatformPowerLimits();
        sb.AppendLine(pkg.Success
            ? $"host MSR 0x610 PKG PL1/PL2={pkg.Pl1Watts}/{pkg.Pl2Watts} W locked={pkg.MsrLocked}"
            : "host MSR 0x610 unread");
        sb.AppendLine(platform.Success
            ? $"host MSR 0x65C PLATFORM PL1/PL2={platform.Pl1Watts}/{platform.Pl2Watts} W locked={platform.MsrLocked}"
            : "host MSR 0x65C unread");

        // GPU enforced limit (read-only; may be unavailable if dGPU asleep).
        try
        {
            var gpu = new PreySense.Gpu.NvidiaGpuControl();
            var metrics = gpu.ReadMetrics(PreySense.Core.Services.TelemetryMetrics.GpuPowerLimit);
            sb.AppendLine($"gpuPowerLimitW={metrics.PowerLimitWatts?.ToString() ?? "n/a"} gpuPowerW={metrics.PowerWatts?.ToString("0.#") ?? "n/a"}");
        }
        catch (Exception ex)
        {
            sb.AppendLine($"gpuPowerLimitW=n/a ({ex.GetType().Name})");
        }

        // Expected shapes for comparison (soft guidance only).
        if (src == 3)
        {
            sb.AppendLine("verdict=BARREL_ACTIVE — unplug barrel DC to observe USB-C-only firmware path");
            sb.AppendLine("expect=barrel: PD attach clear, TCP watts 0, 0x0B4D=3");
        }
        else if (src is 1 or 2)
        {
            sb.AppendLine($"verdict=USB_C_ACTIVE port={(src == 1 ? 0 : 1)}");
            sb.AppendLine("expect=usb-c-only: matching PD attach bit set, non-zero TCP watts likely, 0x0B4D in {1,2}");
            if (tcp0 == 0 && tcp1 == 0)
                sb.AppendLine("note=USB-C active source but TCP watt bytes still 0 — capture may be pre-contract or sink-only");
            bool attachOk = src == 1 ? (pd0 & 1) != 0 : (pd1 & 1) != 0;
            sb.AppendLine($"attachMatchesActivePort={attachOk}");
            int activeTcp = src == 1 ? tcp0 : tcp1;
            double activeCalc = src == 1 ? Port0CalcW : Port1CalcW;
            sb.AppendLine($"activePortTcpW={activeTcp} activePortCalcW={activeCalc:0.#} tcpVsCalcDeltaW={activeTcp - activeCalc:0.#}");
        }
        else
        {
            sb.AppendLine("verdict=BATTERY_OR_UNKNOWN");
        }

        string report = sb.ToString();
        Console.WriteLine(report);

        string outDir = Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", "artifacts", "ec-research");
        Directory.CreateDirectory(outDir);
        string path = Path.Combine(outDir, $"2026-12-01-usbc-pd-live-capture-{session}-{DateTime.UtcNow:yyyyMMdd-HHmmss}Z.txt");
        File.WriteAllText(path, report);
        Console.WriteLine($"Wrote {path}");

        Assert.IsLessThanOrEqualTo((byte)3, src);
        Assert.IsLessThanOrEqualTo(240, tcp0);
        Assert.IsLessThanOrEqualTo(240, tcp1);
    }
}
