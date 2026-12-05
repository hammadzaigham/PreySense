using PreySense.Helpers;

namespace PreySense.Tests;

[TestClass]
public sealed class DisplayTargetingBaselineTests
{
    [TestMethod]
    public void ExplicitBindingRejectsDisconnectedReassignedAndSharedRoutes()
    {
        var external = new DisplayManager.PanelRoute(@"\\.\DISPLAY2", 10, 10, "external")
        {
            SourceAdapter = 17, SourceId = 2, TargetAdapter = 17, TargetId = 8, TargetAvailable = true
        };
        var binding = new DisplayRouteBinding("external", 17, 2, @"\\.\DISPLAY2", 17, 8);

        Assert.IsTrue(DisplayManager.IsExclusiveBinding([external], binding));
        Assert.IsFalse(DisplayManager.IsExclusiveBinding([], binding));
        Assert.IsFalse(DisplayManager.IsExclusiveBinding([external with { DevicePath = "replacement" }], binding));
        Assert.IsFalse(DisplayManager.IsExclusiveBinding([external with { Source = @"\\.\DISPLAY1" }], binding));
        Assert.IsFalse(DisplayManager.IsExclusiveBinding([external with { TargetAvailable = false }], binding));
        Assert.IsFalse(DisplayManager.IsExclusiveBinding([external, external with
        {
            Source = @"\\.\DISPLAY3", DevicePath = null, TargetId = 9
        }], binding));
    }

    [TestMethod]
    [DataRow(false)]
    [DataRow(true)]
    public void InternalPolicySelectsPanelRegardlessOfActivePathOrder(bool externalFirst)
    {
        var panel = new DisplayManager.PanelRoute(@"\\.\DISPLAY2", 11, 11, "internal-panel");
        var external = new DisplayManager.PanelRoute(@"\\.\DISPLAY1", 5, 5, "external-monitor");
        DisplayManager.PanelRoute[] active = externalFirst ? [external, panel] : [panel, external];
        string? knownPanel = null;

        Assert.AreEqual(panel.Source, DisplayManager.SelectInternalSource(active, ref knownPanel));
        Assert.AreEqual(panel.DevicePath, knownPanel);
    }

    [TestMethod]
    public void InternalPolicyDoesNotFollowSourceNameWhenReassignedToExternalMonitor()
    {
        const string reusedSource = @"\\.\DISPLAY1";
        var panel = new DisplayManager.PanelRoute(reusedSource, 11, 11, "internal-panel");
        var external = new DisplayManager.PanelRoute(reusedSource, 10, 10, "external-monitor");
        string? knownPanel = null;

        Assert.AreEqual(reusedSource, DisplayManager.SelectInternalSource([panel], ref knownPanel));
        Assert.IsNull(DisplayManager.SelectInternalSource([external], ref knownPanel));
    }

    [TestMethod]
    public void InternalPolicyRefusesSharedSourceEvenWhenOtherTargetHasNoIdentity()
    {
        var panel = new DisplayManager.PanelRoute(@"\\.\DISPLAY1", 11, 11, "internal-panel");
        var unidentifiedClone = new DisplayManager.PanelRoute(@"\\.\display1", 5, 5, null);
        string? knownPanel = null;

        Assert.IsNull(DisplayManager.SelectInternalSource([panel, unidentifiedClone], ref knownPanel));
    }
}
