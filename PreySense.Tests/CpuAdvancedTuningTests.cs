using System.Text.Json;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;

namespace PreySense.Tests;

[TestClass]
public sealed class CpuAdvancedTuningTests
{
    private static readonly CpuAdvancedTuning.Target Target = new(23, 88);
    private static readonly CpuAdvancedTuning.Target OtherTarget = new(22, 80);

    [TestMethod]
    public void ConfigurationLoadsOptionalMaxRatioAndRejectsUnknownFields()
    {
        var root = JsonSerializer.Deserialize<PreySenseConfig>(
            """{"SchemaVersion":4,"AdvancedCpuTuning":{"PCores":{"7":{"MaxRatio":48}}}}""",
            ConfigurationService.SerializerOptions)!;
        var settings = root.Clone().AdditionalSettings![CpuAdvancedTuning.ConfigurationKey]
            .Deserialize<CpuAdvancedTuning.Settings>(ConfigurationService.SerializerOptions)!;

        Assert.AreEqual(48, settings.PCores!["7"]!.MaxRatio);
        Assert.IsFalse(JsonSerializer.Serialize(new PreySenseConfig(), ConfigurationService.SerializerOptions)
            .Contains(CpuAdvancedTuning.ConfigurationKey, StringComparison.Ordinal));

        var withUnknown = JsonSerializer.Deserialize<PreySenseConfig>(
            """{"SchemaVersion":4,"AdvancedCpuTuning":{"PCores":{"7":{"MaxRatio":48,"ThermalVelocityBoost":{"Temperature1":65}}}}}""",
            ConfigurationService.SerializerOptions)!;
        Assert.ThrowsExactly<JsonException>(() =>
            withUnknown.AdditionalSettings![CpuAdvancedTuning.ConfigurationKey]
                .Deserialize<CpuAdvancedTuning.Settings>(ConfigurationService.SerializerOptions));
    }

    [TestMethod]
    public void RatioPlanningSkipsUnchangedAndPreservesUpperBits()
    {
        var plan = new List<CpuAdvancedTuning.Change>();
        CpuAdvancedTuning.PlanRatio(plan, Target, 53, 4, 0x00003535);
        Assert.IsEmpty(plan);

        CpuAdvancedTuning.PlanRatio(plan, Target, 48, 4, 0x00123535);
        Assert.HasCount(1, plan);
        Assert.AreEqual(new CpuAdvancedTuning.Change(Target, 0x00123535, 0x00123530), plan[0]);
    }

    [TestMethod]
    public void OutOfRangeRatioIsRejectedBeforeAnyChangeIsPlanned()
    {
        var plan = new List<CpuAdvancedTuning.Change>();
        Assert.ThrowsExactly<IOException>(() => CpuAdvancedTuning.PlanRatio(plan, Target, 3, 4, 0x3535));
        Assert.ThrowsExactly<IOException>(() => CpuAdvancedTuning.PlanRatio(plan, Target, 54, 4, 0x3535));
        Assert.ThrowsExactly<IOException>(() => CpuAdvancedTuning.PlanRatio(plan, Target, 48, 4, 0x3035));
        Assert.IsEmpty(plan);
    }

    [TestMethod]
    public void FailureRestoresAttemptedChangesInReverseOrder()
    {
        var plan = new List<CpuAdvancedTuning.Change>();
        CpuAdvancedTuning.PlanRatio(plan, OtherTarget, 50, 4, 0x3535);
        CpuAdvancedTuning.PlanRatio(plan, Target, 48, 4, 0x3535);
        var attempts = new List<(int ApicId, uint After)>();

        Assert.ThrowsExactly<IOException>(() => CpuAdvancedTuning.ApplyPlan(plan, change =>
        {
            attempts.Add((change.Target.ApicId, change.After));
            if (change.Target == Target && (byte)change.After == 48)
                throw new IOException("Simulated failure after submission.");
        }));

        CollectionAssert.AreEqual(new (int, uint)[]
            { (80, 0x3532), (88, 0x3530), (88, 0x3535), (80, 0x3535) }, attempts);
    }
}
