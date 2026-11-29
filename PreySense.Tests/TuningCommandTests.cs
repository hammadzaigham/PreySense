using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
public class TuningCommandTests
{
    [TestMethod]
    public void ParsesCombinedLimits()
    {
        Assert.IsTrue(TuningCommand.TryParse(
            ["--tune", "--pl1", "35", "--pl2", "55", "--tau", "28", "--gpu-power-limit", "100"], out var command));
        Assert.AreEqual(new TuningCommand(35, 55, 28, 100), command);
    }

    [TestMethod]
    public void ParsesInlineEqualsSyntax()
    {
        Assert.IsTrue(TuningCommand.TryParse(
            ["--tune", "--pl1=35", "--pl2=55", "--tau=28", "--gpu-power-limit=105"], out var inlineCommand));
        Assert.AreEqual(new TuningCommand(35, 55, 28, 105), inlineCommand);
    }

    [TestMethod]
    public void ParsesClearGpuPowerLimitStandaloneAndWithCpuLimits()
    {
        Assert.IsTrue(TuningCommand.TryParse(
            ["--tune", "--clear-gpu-power-limit"], out var standalone));
        Assert.AreEqual(new TuningCommand(null, null, null, null, ClearGpuPowerLimit: true), standalone);

        Assert.IsTrue(TuningCommand.TryParse(
            ["--tune", "--pl1=45", "--clear-gpu-power-limit"], out var combined));
        Assert.AreEqual(new TuningCommand(45, null, null, null, ClearGpuPowerLimit: true), combined);
    }

    [TestMethod]
    public void RejectsDuplicateConflictingOrInvalidArguments()
    {
        Assert.IsFalse(TuningCommand.TryParse(["--tune", "--pl1", "50", "--pl1", "55"], out _));
        Assert.IsFalse(TuningCommand.TryParse(["--tune", "--pl1", "55", "--pl2", "50"], out _));
        Assert.IsFalse(TuningCommand.TryParse(["--tune", "--gpu-power-limit", "0"], out _));
        Assert.IsFalse(TuningCommand.TryParse(["--tune", "--gpu-power-limit", "100", "--gpu-power-limit", "105"], out _));
        Assert.IsFalse(TuningCommand.TryParse(["--tune", "--gpu-power-limit", "100", "--clear-gpu-power-limit"], out _));
        Assert.IsFalse(TuningCommand.TryParse(["--tune", "--clear-gpu-power-limit", "--clear-gpu-power-limit"], out _));
        Assert.IsFalse(TuningCommand.TryParse(["--tune", "--clear-gpu-power-limit=true"], out _));
        Assert.IsFalse(TuningCommand.TryParse(["--tune", "--unknown", "1"], out _));
        Assert.IsFalse(TuningCommand.TryParse(["--tune"], out _));
    }

    [TestMethod]
    public void RecognizesHelpVersionAndCliInvocations()
    {
        foreach (string flag in new[] { "--help", "-h", "-?" })
        {
            Assert.IsTrue(TuningCommand.IsHelpFlag(flag));
            Assert.IsTrue(TuningCommand.IsHelpRequest([flag]));
            Assert.IsTrue(TuningCommand.IsHelpRequest(["--tune", flag]));
            Assert.IsTrue(TuningCommand.IsCliInvocation([flag]));
        }

        Assert.IsTrue(TuningCommand.IsVersionFlag("--version"));
        Assert.IsTrue(TuningCommand.IsVersionRequest(["--version"]));
        Assert.IsTrue(TuningCommand.IsCliInvocation(["--version"]));
        Assert.IsTrue(TuningCommand.IsCliInvocation(["--tune", "--clear-gpu-power-limit"]));

        Assert.IsFalse(TuningCommand.IsHelpRequest(["--tune"]));
        Assert.IsFalse(TuningCommand.IsVersionRequest(["--tune", "--version"]));
        Assert.IsFalse(TuningCommand.IsCliInvocation(["--minimized"]));
        Assert.IsFalse(TuningCommand.IsCliInvocation([]));
    }
}
