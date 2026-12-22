using System.Collections.Frozen;

namespace PreySense.Tests;

[TestClass]
public class EnekRgbSelectionTests
{
    [TestMethod]
    public void SelectCompatibleCollection_Phn16s71SingleFf5aCollection_IsSelected()
    {
        var candidates = new[]
        {
            new EnekRgbClient.EnekCollectionCandidate(
                @"\\?\hid#enek5130#inst#{4d1e55b2-f16f-11cf-88cb-001111000030}",
                UsagePage: 0xFF5A,
                FeatureReportByteLength: 11,
                HasReportA4: true,
                AdvertisedTargets: new byte[] { 0x65, 0x21, 0x83 }.ToFrozenSet())
        };

        var selected = EnekRgbClient.SelectCompatibleCollection(candidates);
        Assert.IsNotNull(selected);
        Assert.AreEqual(candidates[0].Path, selected.Path);
        Assert.IsTrue(EnekRgbClient.IsTargetSupported(selected.AdvertisedTargets, 0x21));
        Assert.IsTrue(EnekRgbClient.IsTargetSupported(selected.AdvertisedTargets, 0x83));
    }

    [TestMethod]
    public void SelectCompatibleCollection_Ph1673MultiCollectionModeKeyOnly_ReturnsNullInsteadOfWrongCollection()
    {
        // Models PH16-73 (issue #94): ENEK5130 exposes Col01..Col04; keyboard is Sunrex USB (667B),
        // so the FF5A collection advertises Mode Key (0x65) only and neither keyboard (0x21) nor logo (0x83).
        var candidates = new[]
        {
            new EnekRgbClient.EnekCollectionCandidate(@"\\?\hid#enek5130&col01#inst#guid", 0x0001, 0, false, null),
            new EnekRgbClient.EnekCollectionCandidate(@"\\?\hid#enek5130&col02#inst#guid", 0x000C, 0, false, null),
            new EnekRgbClient.EnekCollectionCandidate(@"\\?\hid#enek5130&col03#inst#guid", 0xFF00, 65, false, null),
            new EnekRgbClient.EnekCollectionCandidate(
                @"\\?\hid#enek5130&col04#inst#guid",
                UsagePage: 0xFF5A,
                FeatureReportByteLength: 11,
                HasReportA4: true,
                AdvertisedTargets: new byte[] { 0x65 }.ToFrozenSet())
        };

        var selected = EnekRgbClient.SelectCompatibleCollection(candidates);
        Assert.IsNull(selected);
    }

    [TestMethod]
    public void SelectCompatibleCollection_MultiCollectionWithFf5aOnCol03_SkipsCol01AndSelectsCol03()
    {
        var candidates = new[]
        {
            new EnekRgbClient.EnekCollectionCandidate(@"\\?\hid#enek5130&col01#inst#guid", 0xFF00, 3, false, null),
            new EnekRgbClient.EnekCollectionCandidate(@"\\?\hid#enek5130&col02#inst#guid", 0xFF5A, 64, true, new byte[] { 0x21 }.ToFrozenSet()),
            new EnekRgbClient.EnekCollectionCandidate(
                @"\\?\hid#enek5130&col03#inst#guid",
                UsagePage: 0xFF5A,
                FeatureReportByteLength: 11,
                HasReportA4: true,
                AdvertisedTargets: new byte[] { 0x21 }.ToFrozenSet())
        };

        var selected = EnekRgbClient.SelectCompatibleCollection(candidates);
        Assert.IsNotNull(selected);
        Assert.AreEqual(@"\\?\hid#enek5130&col03#inst#guid", selected.Path);
        Assert.IsTrue(EnekRgbClient.IsTargetSupported(selected.AdvertisedTargets, 0x21));
        Assert.IsFalse(EnekRgbClient.IsTargetSupported(selected.AdvertisedTargets, 0x83));
    }

    [TestMethod]
    public void SelectCompatibleCollection_LegacyFf5aWithoutReadableA1_RemainsCompatible()
    {
        var candidates = new[]
        {
            new EnekRgbClient.EnekCollectionCandidate(
                @"\\?\hid#enek5130#inst#guid",
                UsagePage: 0xFF5A,
                FeatureReportByteLength: 11,
                HasReportA4: true,
                AdvertisedTargets: null)
        };

        var selected = EnekRgbClient.SelectCompatibleCollection(candidates);
        Assert.IsNotNull(selected);
        Assert.IsTrue(EnekRgbClient.IsTargetSupported(selected.AdvertisedTargets, 0x21));
        Assert.IsTrue(EnekRgbClient.IsTargetSupported(selected.AdvertisedTargets, 0x83));
    }

    [TestMethod]
    public void SelectTargetCollections_SeparateKeyboardAndLogoCollections_ResolvesBothIndependently()
    {
        var candidates = new[]
        {
            new EnekRgbClient.EnekCollectionCandidate(
                @"\\?\hid#enek5130&col01#inst#guid",
                UsagePage: 0xFF5A,
                FeatureReportByteLength: 11,
                HasReportA4: true,
                AdvertisedTargets: new byte[] { 0x21 }.ToFrozenSet()),
            new EnekRgbClient.EnekCollectionCandidate(
                @"\\?\hid#enek5130&col02#inst#guid",
                UsagePage: 0xFF5A,
                FeatureReportByteLength: 11,
                HasReportA4: true,
                AdvertisedTargets: new byte[] { 0x83 }.ToFrozenSet())
        };

        var selection = EnekRgbClient.SelectTargetCollections(candidates);
        Assert.IsTrue(selection.HasAny);
        Assert.IsNotNull(selection.Keyboard);
        Assert.IsNotNull(selection.CoverLogo);
        Assert.AreEqual(@"\\?\hid#enek5130&col01#inst#guid", selection.Keyboard.Path);
        Assert.AreEqual(@"\\?\hid#enek5130&col02#inst#guid", selection.CoverLogo.Path);
    }

    [TestMethod]
    public void SelectTargetCollections_LogoOnlyCollection_LeavesKeyboardNullForUsbFallback()
    {
        var candidates = new[]
        {
            new EnekRgbClient.EnekCollectionCandidate(
                @"\\?\hid#enek5130&col04#inst#guid",
                UsagePage: 0xFF5A,
                FeatureReportByteLength: 11,
                HasReportA4: true,
                AdvertisedTargets: new byte[] { 0x65, 0x83 }.ToFrozenSet())
        };

        var selection = EnekRgbClient.SelectTargetCollections(candidates);
        Assert.IsTrue(selection.HasAny);
        Assert.IsNull(selection.Keyboard);
        Assert.IsNotNull(selection.CoverLogo);
        Assert.AreEqual(@"\\?\hid#enek5130&col04#inst#guid", selection.CoverLogo.Path);
    }

    [TestMethod]
    public void DetectFeatureReports_DetectsA1AndA4FromBothValueCapsAndButtonCaps()
    {
        static byte[] BuildCapEntry(ushort usagePage, byte reportId)
        {
            var entry = new byte[72];
            BitConverter.TryWriteBytes(entry.AsSpan(0, 2), usagePage);
            entry[2] = reportId;
            return entry;
        }

        // Report 0xA4 declared only in Feature Button Caps, 0xA1 declared only in Feature Value Caps.
        byte[] valueCaps = BuildCapEntry(0xFF5A, 0xA1);
        byte[] buttonCaps = BuildCapEntry(0xFF5A, 0xA4);

        EnekRgbClient.DetectFeatureReports(valueCaps, 1, buttonCaps, 1, out bool hasA1, out bool hasA4);
        Assert.IsTrue(hasA1);
        Assert.IsTrue(hasA4);

        // Wrong usage page entries are ignored.
        byte[] wrongPage = BuildCapEntry(0xFF00, 0xA4);
        EnekRgbClient.DetectFeatureReports(Array.Empty<byte>(), 0, wrongPage, 1, out hasA1, out hasA4);
        Assert.IsFalse(hasA1);
        Assert.IsFalse(hasA4);
    }

    [TestMethod]
    public void SelectTargetCollections_PrefersExplicitTargetOverUnadvertisedCollection()
    {
        var candidates = new[]
        {
            new EnekRgbClient.EnekCollectionCandidate(
                @"\\?\hid#enek5130&col01#inst#guid",
                UsagePage: 0xFF5A,
                FeatureReportByteLength: 11,
                HasReportA4: true,
                AdvertisedTargets: null),
            new EnekRgbClient.EnekCollectionCandidate(
                @"\\?\hid#enek5130&col02#inst#guid",
                UsagePage: 0xFF5A,
                FeatureReportByteLength: 11,
                HasReportA4: true,
                AdvertisedTargets: new byte[] { 0x65, 0x21, 0x83 }.ToFrozenSet())
        };

        var selection = EnekRgbClient.SelectTargetCollections(candidates);
        Assert.IsNotNull(selection.Keyboard);
        Assert.IsNotNull(selection.CoverLogo);
        Assert.AreEqual(@"\\?\hid#enek5130&col02#inst#guid", selection.Keyboard.Path);
        Assert.AreEqual(@"\\?\hid#enek5130&col02#inst#guid", selection.CoverLogo.Path);
    }
}
