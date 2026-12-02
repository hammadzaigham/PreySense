using PreySense.Core.Hardware;

namespace PreySense.Tests;

[TestClass]
public class PeciMailboxLayoutTests
{
    [TestMethod]
    public void ConfirmedClientAddresses_MatchFirmwareImmediatesInto075B()
    {
        foreach (byte addr in new byte[] { 0xA0, 0xA1, 0xA2, 0xB0, 0xB1, 0xB2 })
        {
            Assert.IsTrue(PeciMailboxLayout.IsConfirmedPeciClientAddress(addr), $"0x{addr:X2}");
            Assert.IsTrue(PeciMailboxLayout.TryExplainShortPathMailboxByte(addr, out string meaning));
            StringAssert.Contains(meaning, "PECI client address");
        }

        Assert.IsFalse(PeciMailboxLayout.IsConfirmedPeciClientAddress(0x30));
        Assert.IsFalse(PeciMailboxLayout.TryExplainShortPathMailboxByte(0x3A, out _));
    }

    [TestMethod]
    public void LongPath_RouteCode01_TargetsMsr65C()
    {
        Assert.IsTrue(PeciMailboxLayout.IsLongWrPkgConfigCommand(0xA5));
        Assert.IsFalse(PeciMailboxLayout.IsLongWrPkgConfigCommand(0x01));
        Assert.IsTrue(PeciMailboxLayout.TryExplainLongPathStagingByte(0x01, out string meaning));
        StringAssert.Contains(meaning, "0x65C");
        StringAssert.Contains(meaning, "IAMSR");
    }

    [TestMethod]
    public void LongPath_RedirectSentinel9E_PointsAt08B2()
    {
        Assert.IsTrue(PeciMailboxLayout.TryExplainLongPathStagingByte(0x9E, out string meaning));
        StringAssert.Contains(meaning, "0x08B2");
    }

    [TestMethod]
    public void OpenBmcPlatformIndices_RemainHypothesisOnly()
    {
        Assert.IsTrue(PeciMailboxLayout.IsOpenBmcPlatformPsysHypothesisIndex(58));
        Assert.IsTrue(PeciMailboxLayout.IsOpenBmcPlatformPsysHypothesisIndex(59));
        // Confirmed client addresses must not be mislabeled as OpenBMC PSYS indices.
        Assert.IsFalse(PeciMailboxLayout.IsOpenBmcPlatformPsysHypothesisIndex(0xA0));
        Assert.IsFalse(PeciMailboxLayout.IsOpenBmcPlatformPsysHypothesisIndex(0x01));
        // Primary descriptor field values are not treated as confirmed PSYS indices.
        Assert.IsFalse(PeciMailboxLayout.TryExplainLongPathStagingByte(0x16, out string meaning16));
        StringAssert.Contains(meaning16, "not a confirmed OpenBMC PSYS index");
        Assert.IsFalse(PeciMailboxLayout.TryExplainLongPathStagingByte(58, out string meaning58));
        StringAssert.Contains(meaning58, "hypothesis only");
    }

    [TestMethod]
    public void MailboxConstants_MatchDisassemblyAnchors()
    {
        Assert.IsTrue(PeciMailboxLayout.IsLongWrPkgConfigCommand(0xA5));
        Assert.IsFalse(PeciMailboxLayout.IsLongWrPkgConfigCommand(0xA4));
        (uint cmd, uint client, uint stageClient, uint stageIdx, uint stageCmd, uint msr, uint tblBase, uint stride, uint cpuMsr) actual =
        (
            PeciMailboxLayout.WrPkgConfigCommand,
            PeciMailboxLayout.MailboxClientOrIndex,
            PeciMailboxLayout.StagingClientAddress,
            PeciMailboxLayout.StagingIndexCandidate,
            PeciMailboxLayout.StagingCommand,
            PeciMailboxLayout.PlatformPowerLimitMsr,
            PeciMailboxLayout.DescriptorTableBase,
            PeciMailboxLayout.DescriptorTableStride,
            CpuPowerLimitController.MSR_PLATFORM_POWER_LIMIT
        );
        Assert.AreEqual((0xA5u, 0x0763u, 0x075Bu, 0x0757u, 0x0754u, 0x65Cu, 0x8300u, 15u, 0x65Cu), actual);
    }
}
