using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class CompassFanCaptureTests
{
    [TestMethod]
    [DataRow(0, 65, 65)]
    [DataRow(68, 79, 79)]
    [DataRow(79, 68, 79)]
    [DataRow(0, 0, -1)]
    public void ThermalGateUsesTheHottestValidProvider(int wmi, int ec, int expected)
    {
        int? selected = PreySense.Core.Diagnostics.CompassFanValidation.SelectTemperature(wmi, ec);
        Assert.AreEqual(expected, selected ?? -1);
    }

    [TestMethod]
    public void MeasuredOemMaxInPerformanceExceedsTerminalFactoryTargets()
    {
        var stages = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode(0x04)];
        var terminal = stages[^1];
        Assert.AreEqual(4450, terminal.CpuTargetRpm);
        Assert.AreEqual(4500, terminal.GpuTargetRpm);
        Assert.IsGreaterThan(terminal.CpuTargetRpm, 6417);
        Assert.IsGreaterThan(terminal.GpuTargetRpm, 6023);
    }

    // Full raw0800Hex captures from https://github.com/hammadzaigham/PreySense/issues/91#issuecomment-7361234875
    [TestMethod]
    [DataRow(0x00, 2550, 2550, "00ff0f004000000006d6010a3701443b06d606d6020a3c32483f076c076c030a7f374b4307d00802040a7f7f4e4608ca08ca050a7f7f7f4909f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f600000000000000000000000000000000000000000000")]
    [DataRow(0x01, 3350, 3400, "00ff0f003a00000006d6010a37013d3506d606d6020a3c324038076c076c030a4037433b07d00802040a443b463e08ca08ca050a483f494109f609f606057f434c440a8c0abe07057f7f4f470bea0bea08ff7f7f7f4a0d160d4809ff7f7f7f7f0d160d480aff7f7f7f7f0d160d4800000000000000000000000000000000000000000000")]
    [DataRow(0x04, 4450, 4500, "00ff0f003700000006d6010a2f013a3206d606d6020a332b3d35076c076c030a362f403807d00802040a3933433b08ca08ca050a3c36463e099209c406053f3949410a8c0a8c0705423c4c440bea0bea08ff453f4f470d160d4809ff7f42524a0ed80ed80aff7f7f7f4d1162119400000000000000000000000000000000000000000000")]
    [DataRow(0x05, 6050, 6100, "00ff0f003400000006d6010a2e01392f06d606d6020a342b3e3407d00802030a3a2e433909f609f6040a3f34483e0bea0bea050a433a4d430ed80ed80605473f7f4a1162119407057f437f7f17a217d408ff7f7f7f7f17a217d409ff7f7f7f7f17a217d40aff7f7f7f7f17a217d400000000000000000000000000000000000000000000")]
    [DataRow(0x06, 2550, 2550, "00ff0f004000000006d6010a3701443b06d606d6020a3c32483f076c076c030a7f374b4307d00802040a7f7f4e4608ca08ca050a7f7f7f4909f609f606ff7f7f7f7f09f609f607ff7f7f7f7f09f609f608ff7f7f7f7f09f609f609ff7f7f7f7f09f609f60aff7f7f7f7f09f609f600000000000000000000000000000000000000000000")]
    public void CoherentModeCaptureMatchesBundledFactoryReference(int mode, int cpuMax, int gpuMax, string rawHex)
    {
        byte[] capture = Convert.FromHexString(rawHex);
        Assert.HasCount(132, capture);
        Assert.AreEqual(-1, capture.AsSpan(110).IndexOfAnyExcept((byte)0));
        var stages = CompassFanReference.DecodeTable(capture.AsSpan(0, 110));
        var bundled = CompassFanReference.Tables[CompassFanReference.FactorySlotForMode((byte)mode)];
        CollectionAssert.AreEqual(bundled.ToArray(), stages.ToArray());
        CollectionAssert.AreEqual(capture[..110], CompassFanTableCompiler.Compile(bundled));
        Assert.IsTrue(CompassFanTableCompiler.MatchesFactorySnapshot(capture, (byte)mode));
        Assert.IsFalse(CompassFanTableCompiler.MatchesFactorySnapshot(capture, mode == 4 ? (byte)5 : (byte)4));
        byte[] paddedDifferently = capture.ToArray();
        paddedDifferently[^1] = 1;
        Assert.IsFalse(CompassFanTableCompiler.MatchesFactorySnapshot(paddedDifferently, (byte)mode));
        Assert.AreEqual(cpuMax, stages.Max(stage => stage.CpuTargetRpm));
        Assert.AreEqual(gpuMax, stages.Max(stage => stage.GpuTargetRpm));
        if (mode != 0x04) return;

        Assert.IsTrue(CompassFanReference.TryPlanPerformanceCpuProbe(capture, (byte)mode, 5,
            out ushort address, out byte original, out byte proposed));
        Assert.AreEqual((ushort)0x0839, address);
        Assert.AreEqual((byte)0x92, original);
        Assert.AreEqual((byte)0xC4, proposed);
        Assert.IsFalse(CompassFanReference.TryPlanPerformanceCpuProbe(capture, (byte)mode, 10, out _, out _, out _));
        VerifyTransaction(capture, address);
        capture[address - 0x0800] = proposed;
        Assert.IsFalse(CompassFanReference.TryPlanPerformanceCpuProbe(capture, (byte)mode, 5, out _, out _, out _));
        Assert.IsFalse(CompassFanTableCompiler.MatchesFactorySnapshot(capture, (byte)mode));
    }

    private static void VerifyTransaction(byte[] baseline, ushort address)
    {
        foreach (string scenario in new[] { "success", "thermal-abort", "blocked", "no-mutation", "partial-write", "mode-changed", "restore-failed", "oem-reload" })
        {
            byte[] live = baseline.ToArray();
            byte mode = 4;
            int writes = 0;
            var result = CompassFanProbeTransaction.Run(
                () => new(mode, 5, live.ToArray()),
                (target, value, expectedTable) =>
                {
                    Assert.AreEqual(address, target);
                    CollectionAssert.AreEqual(live, expectedTable, scenario);
                    if (scenario == "blocked") return null;
                    writes++;
                    if (scenario == "no-mutation") return false;
                    if (scenario == "restore-failed" && writes == 2) return false;
                    live[target - 0x0800] = value;
                    return scenario != "partial-write" || writes != 1;
                },
                expected =>
                {
                    CollectionAssert.AreEqual(live, expected, scenario);
                    if (scenario == "mode-changed") mode = 5;
                    if (scenario == "oem-reload") baseline.CopyTo(live, 0);
                    return scenario is "success" or "oem-reload";
                });

            bool restored = scenario is not ("mode-changed" or "restore-failed" or "blocked");
            Assert.AreEqual(restored, result.Restored, scenario);
            Assert.AreEqual(scenario is not ("blocked" or "no-mutation"), result.WriteVerified, scenario);
            Assert.AreEqual(scenario == "success", result.SamplingCompleted, scenario);
            Assert.AreEqual(scenario == "blocked" ? 0 :
                scenario is "mode-changed" or "oem-reload" or "no-mutation" ? 1 : 2, writes, scenario);
            if (restored) CollectionAssert.AreEqual(baseline, live, scenario);
        }
    }
}
