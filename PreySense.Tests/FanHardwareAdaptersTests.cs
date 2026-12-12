using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class FanHardwareAdaptersTests
{
    public static IEnumerable<object[]> AdapterEncodingCases()
    {
        yield return [FanFamilyId.Neo16S, FactoryFanReference.GetTable(5, 0), 132];
        yield return [FanFamilyId.Macan, MacanFanReference.GetFactoryTable(5, 0)!, 132];
        yield return [FanFamilyId.Compass, FactoryFanReference.CreateCompassTable(5), 110];
        yield return [FanFamilyId.Zpc, ZpcFanReference.GetFactoryTable(0, 0)!.ToFactoryFanTable("Turbo", 5, 0, 0), 132];
        yield return [FanFamilyId.Zpc, ZpdFanReference.GetFactoryTable(0, 0).ToFactoryFanTable("Turbo", 5, 0, 0), 132];
        yield return [FanFamilyId.Discovery, DiscoveryFanReference.GetFactoryTable(5, 0)!, 120];
    }

    private static IFanHardwareAdapter CreateAdapter(FanFamilyId family) => family switch
    {
        FanFamilyId.Neo16S or FanFamilyId.Macan =>
            new Neo16SMacanFanAdapter(family, () => null, () => null, () => (false, 0xFF)),
        FanFamilyId.Compass =>
            new CompassFanAdapter(() => null, () => null, () => (false, 0xFF)),
        FanFamilyId.Zpc =>
            new ZpcFanAdapter(
                new ZpcFirmwareFanController(() => null, () => null, (out byte m) => { m = 0xFF; return false; }, () => false)),
        FanFamilyId.Discovery =>
            new DiscoveryFanAdapter(
                new DiscoveryFirmwareFanController(() => null, () => null, (out byte m) => { m = 0xFF; return false; }, () => false),
                () => (false, 0xFF)),
        _ => throw new ArgumentOutOfRangeException(nameof(family))
    };

    [TestMethod]
    [DynamicData(nameof(AdapterEncodingCases))]
    public void Adapters_EncodeDefaultFirmwareProfile_MatchesExpectedWireSize(
        FanFamilyId family,
        FactoryFanTable factory,
        int expectedByteLength)
    {
        var adapter = CreateAdapter(family);
        Assert.AreEqual(family, adapter.Family);

        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            NativeStages = FanCurveProfile.CreateDefaultNativeStages(factory)
        };

        bool ok = adapter.TryEncodeFirmwareProfile(profile, factory, out byte[] bytes, out string? error);
        Assert.IsTrue(ok, $"Family {family} failed to encode: {error}");
        Assert.HasCount(expectedByteLength, bytes);
    }

    [TestMethod]
    [DynamicData(nameof(AdapterEncodingCases))]
    public void Adapters_WithNoDriverBackend_FailClosedWithoutOwningTable(
        FanFamilyId family,
        FactoryFanTable unusedFactory,
        int unusedSize)
    {
        var adapter = CreateAdapter(family);
        Assert.IsFalse(adapter.HasOwnedTable);
        Assert.IsFalse(adapter.TryReadLiveFactoryTable(5, 0, out FactoryFanTable? table, out _));
        Assert.IsNull(table);
        Assert.IsFalse(adapter.TryApplyTable(5, new byte[132], out _));
        Assert.IsFalse(adapter.HasOwnedTable);
    }
}
