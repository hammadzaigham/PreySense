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
    public void OpenBmcPlatformIndices_RemainHypothesisOnly()
    {
        Assert.IsTrue(PeciMailboxLayout.IsOpenBmcPlatformPsysHypothesisIndex(58));
        Assert.IsTrue(PeciMailboxLayout.IsOpenBmcPlatformPsysHypothesisIndex(59));
        // Confirmed client addresses must not be mislabeled as OpenBMC PSYS indices.
        Assert.IsFalse(PeciMailboxLayout.IsOpenBmcPlatformPsysHypothesisIndex(0xA0));
        Assert.IsFalse(PeciMailboxLayout.IsOpenBmcPlatformPsysHypothesisIndex(0x01));
    }

    [TestMethod]
    public void MailboxConstants_MatchDisassemblyAnchors()
    {
        byte cmd = PeciMailboxLayout.WrPkgConfigCommand;
        ushort mailbox = PeciMailboxLayout.MailboxClientOrIndex;
        ushort client = PeciMailboxLayout.StagingClientAddress;
        ushort indexCandidate = PeciMailboxLayout.StagingIndexCandidate;
        Assert.AreEqual((byte)0xA5, cmd);
        Assert.AreEqual((ushort)0x0763, mailbox);
        Assert.AreEqual((ushort)0x075B, client);
        Assert.AreEqual((ushort)0x0757, indexCandidate);
    }
}
