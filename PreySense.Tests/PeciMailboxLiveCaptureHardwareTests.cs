using System.Text;
using PreySense.Core.Hardware;
using PreySense.Helpers;

namespace PreySense.Tests;

/// <summary>
/// Read-only PECI mailbox / platform staging capture on PHN16S-71. No PSYS or MSR writes.
/// Opt-in via PREYSENSE_RUN_HARDWARE_TESTS=1.
/// </summary>
[TestClass]
[DoNotParallelize]
[TestCategory("Hardware")]
public class PeciMailboxLiveCaptureHardwareTests
{
    [TestMethod]
    public void Hardware_PeciMailbox_ReadOnlyStagingAndHost65C()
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

        byte ReadXram(ushort addr)
        {
            Assert.IsTrue(backend.TryReadIteEcXramByte(addr, out byte value, out string detail), detail);
            return value;
        }

        byte cmd = ReadXram(PeciMailboxLayout.StagingCommand);
        byte desc = ReadXram(PeciMailboxLayout.StagingDescriptorIndex);
        byte s756 = ReadXram(0x0756);
        byte s757 = ReadXram(PeciMailboxLayout.StagingIndexCandidate);
        byte s758 = ReadXram(0x0758);
        byte s759 = ReadXram(0x0759);
        byte s75a = ReadXram(0x075A);
        byte s75b = ReadXram(PeciMailboxLayout.StagingClientAddress);
        byte m763 = ReadXram(PeciMailboxLayout.MailboxClientOrIndex);
        byte redirect = ReadXram(PeciMailboxLayout.RedirectIndexScratch);

        PeciMailboxLayout.TryExplainShortPathMailboxByte(m763, out string shortMeaning);
        PeciMailboxLayout.TryExplainLongPathStagingByte(s757, out string longMeaning);

        sb.AppendLine($"0x0754(cmd)=0x{cmd:X2} longWrPkg={PeciMailboxLayout.IsLongWrPkgConfigCommand(cmd)}");
        sb.AppendLine($"0x0755(descIdx)=0x{desc:X2}");
        sb.AppendLine($"staging 0756..075B={s756:X2} {s757:X2} {s758:X2} {s759:X2} {s75a:X2} {s75b:X2}");
        sb.AppendLine($"mailbox 0763=0x{m763:X2} shortExplain={shortMeaning}");
        sb.AppendLine($"0757 explain={longMeaning}");
        sb.AppendLine($"0x08B2 redirectScratch=0x{redirect:X2}");

        var peciBytes = new byte[2];
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x08C2, peciBytes, out _), "08C2");
        ushort raw08c2 = (ushort)((peciBytes[0] << 8) | peciBytes[1]);
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x08C4, peciBytes, out _), "08C4");
        ushort raw08c4 = (ushort)((peciBytes[0] << 8) | peciBytes[1]);
        Assert.IsTrue(backend.TryReadIteEcXramBytes(0x08C6, peciBytes, out _), "08C6");
        ushort raw08c6 = (ushort)((peciBytes[0] << 8) | peciBytes[1]);
        sb.AppendLine($"EC staging 08C2/C4/C6 raw=0x{raw08c2:X4}/0x{raw08c4:X4}/0x{raw08c6:X4} => {raw08c2 * 0.125:0.#}/{raw08c4 * 0.125:0.#}/{raw08c6 * 0.125:0.#} W");

        var pl = new CpuPowerLimitController(backend);
        var host = pl.ReadMsrPlatformPowerLimits();
        sb.AppendLine(host.Success
            ? $"host MSR 0x65C PL1/PL2={host.Pl1Watts}/{host.Pl2Watts} W locked={host.MsrLocked} raw=0x{host.RawMsrValue:X16}"
            : "host MSR 0x65C unread");

        string report = sb.ToString();
        Console.WriteLine(report);

        string outDir = Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", "artifacts", "ec-research");
        Directory.CreateDirectory(outDir);
        string path = Path.Combine(outDir, $"2026-12-01-peci-mailbox-live-capture-{DateTime.UtcNow:yyyyMMdd-HHmmss}Z.txt");
        File.WriteAllText(path, report);
        Console.WriteLine($"Wrote {path}");

        Assert.IsTrue(host.Success, "MSR 0x65C should be readable with the PreySense driver");
    }
}
