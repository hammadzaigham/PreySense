using System.Text;
using PreySense.Core.Hardware;
using PreySense.Helpers;

namespace PreySense.Tests;

/// <summary>
/// Read-only USB-C / UCSI / EUBC live capture on PHN16S-71. No PD or charger writes.
/// Opt-in via PREYSENSE_RUN_HARDWARE_TESTS=1.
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
        sb.AppendLine($"model={model}");
        sb.AppendLine($"powerSource={wmi.ReadPowerSource()}");
        sb.AppendLine($"ucsiPnP=ACPI\\USBC000\\0 (enumerate externally)");

        // EUBC lives at Predator SystemMemory 0xFE800B00 (XRAM 0x0B00). Prefer MMIO when ERAM base verified.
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

        byte pd0 = ReadEubc(0x16);
        byte pd1 = ReadEubc(0x27);
        byte src = ReadEubc(0x4D);
        byte srcMirror = ReadEubc(0x4A);
        byte tcp0 = ReadEubc(0x48);
        byte tcp1 = ReadEubc(0x49);
        byte trace = ReadEubc(0x4C);
        ushort i0 = ReadEubcBe16(0x40);
        ushort v0 = ReadEubcBe16(0x44);
        ushort i1 = ReadEubcBe16(0x42);
        ushort v1 = ReadEubcBe16(0x46);

        sb.AppendLine($"0x0B16(PD0)={pd0:X2} attached={(pd0 & 1) != 0} nibble={(pd0 & 0x1C):X2}");
        sb.AppendLine($"0x0B27(PD1)={pd1:X2} attached={(pd1 & 1) != 0} nibble={(pd1 & 0x1C):X2}");
        sb.AppendLine($"0x0B4D(activeSrc)={src} (0=bat 1=PD0 2=PD1 3=barrel) mirror0x0B4A={srcMirror} trace0x0B4C={trace:X2}");
        sb.AppendLine($"0x0B48/49 TCP watts={tcp0}/{tcp1}");
        sb.AppendLine($"Port0 I/V raw BE={i0}/{v0} => {i0 * 10} mA / {v0 * 50} mV");
        sb.AppendLine($"Port1 I/V raw BE={i1}/{v1} => {i1 * 10} mA / {v1 * 50} mV");

        // Related ERAM / XRAM (read-only).
        Assert.IsTrue(backend.ReadPhysicalByte(eramBase + 0x6D, out byte actp), "ACTP");
        Assert.IsTrue(EcDiagnosticsReader.TryReadEramUInt16Le(backend, eramBase + 0xDE, out ushort inputCurrent), "0x05DE");
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0A0C, out byte a0c, out string a0cDetail), a0cDetail);
        Assert.IsTrue(backend.TryReadIteEcXramByte(0x0130, out byte adapterId, out _), "0x0130");
        var barrelLabelBytes = new byte[2];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x012E, barrelLabelBytes, out _), "0x012E");
        ushort barrelWattsLabel = (ushort)((barrelLabelBytes[0] << 8) | barrelLabelBytes[1]);

        sb.AppendLine($"ACTP=0x{actp:X2} ({EcDiagnosticsReader.DecodeAdapterWattageFromActp(actp)} W label)");
        sb.AppendLine($"0x05DE InputCurrent staging raw={inputCurrent} (BQ sense units; wall watts unproven)");
        sb.AppendLine($"0x0A0C={a0c:X2} bit4(PD0 attach mirror)={(a0c & 0x10) != 0}");
        sb.AppendLine($"0x0130={adapterId:X2} barrelLabelWatts={barrelWattsLabel}");

        string report = sb.ToString();
        Console.WriteLine(report);

        string outDir = Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", "artifacts", "ec-research");
        Directory.CreateDirectory(outDir);
        string path = Path.Combine(outDir, $"2026-12-01-usbc-pd-live-capture-{DateTime.UtcNow:yyyyMMdd-HHmmss}Z.txt");
        File.WriteAllText(path, report);
        Console.WriteLine($"Wrote {path}");

        // Soft assertions: values are in documented ranges; do not invent PD contracts.
        Assert.IsTrue(src <= 3, $"active source enum out of range: {src}");
        Assert.IsTrue(tcp0 <= 240 && tcp1 <= 240, "TCP watt bytes unexpectedly large");
    }
}
