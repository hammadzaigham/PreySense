using System.Xml.Linq;

namespace PreySense.Tests;

[TestClass]
public class TuningLayoutTests
{
    [TestMethod]
    public void ThermalLimitUsesIndependentInlineActionsBetweenEpoAndAdapterPower()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PreySense.slnx"))) root = root.Parent;
        Assert.IsNotNull(root);
        var document = XDocument.Load(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "ModeSettingsWindow.xaml"));
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
        XElement Named(string name) => document.Descendants().Single(e => (string?)e.Attribute(x + "Name") == name);

        var thermalLimit = Named("CpuThermalLimitCard");
        var section = thermalLimit.Parent!;
        Assert.AreEqual("Expander", section.Parent!.Name.LocalName);
        Assert.AreEqual("{loc:Translate Tuning_Settings}", (string?)section.Parent.Attribute("Header"));
        Assert.IsTrue(thermalLimit.ElementsBeforeSelf().Single().Descendants()
            .Any(e => (string?)e.Attribute("InputAutomationId") == "Tuning.IntelEpoOwnership"));
        Assert.AreSame(Named("AdapterPowerLimitSlider"), thermalLimit.ElementsAfterSelf().First());

        var readbackRow = Named("CpuThermalLimitReadback").Parent!;
        var slider = Named("CpuThermalLimitTarget");
        var sliderRow = slider.Parent!;
        var details = Named("CpuThermalLimitDetails");
        CollectionAssert.AreEqual(new[] { Named("CpuThermalLimitToggle"), details }, thermalLimit.Elements().ToArray());
        CollectionAssert.AreEqual(new[] { readbackRow, sliderRow }, details.Elements().ToArray());
        Assert.AreEqual("{Binding IsChecked, ElementName=CpuThermalLimitToggle, Converter={StaticResource BoolToVis}}",
            (string?)details.Attribute("Visibility"));
        Assert.AreSame(readbackRow, Named("CpuThermalLimitSelectedValue").Parent);
        Assert.AreEqual("Right", (string?)Named("CpuThermalLimitSelectedValue").Attribute("DockPanel.Dock"));
        foreach (string name in new[] { "ResetCpuThermalLimit", "SaveCpuThermalLimit" })
        {
            var button = Named(name);
            Assert.IsTrue(sliderRow.Descendants().Contains(button));
            Assert.IsNotNull(button.Attribute("ToolTip"));
        }
        Assert.HasCount(2, thermalLimit.Descendants().Where(e => e.Name.LocalName == "Button").ToArray());
        Assert.AreEqual("60", (string?)slider.Attribute("Minimum"));
        Assert.AreEqual("CpuThermalLimitTargetChanged", (string?)slider.Attributes()
            .Single(a => a.Name.LocalName == "SliderDebounce.DraftValueChanged"));
    }

    [TestMethod]
    public void TuningSettingsWindowOmitsRemovedVisibilityTogglesAndKeepsAdapterSlider()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PreySense.slnx"))) root = root.Parent;
        Assert.IsNotNull(root);
        var document = XDocument.Load(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "TuningSettingsWindow.xaml"));
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
        Assert.IsFalse(document.Descendants().Any(e => (string?)e.Attribute("Title") is "{loc:Translate Show_CPU_Boost_Tuning}" or "{loc:Translate Show_CPU_Power_Limit_Control}" or "{loc:Translate Show_GPU_Power_Limit_Control}"));
        Assert.IsTrue(document.Descendants().Any(e => (string?)e.Attribute(x + "Name") == "AdapterPowerLimitSlider"));
    }

    [TestMethod]
    public void TuningReservesFooterSpaceAndUsesAutomaticScrollingAndDisabledTauText()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PreySense.slnx"))) root = root.Parent;
        Assert.IsNotNull(root);
        var document = XDocument.Load(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "ModeSettingsWindow.xaml"));
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";
        var scroll = document.Descendants().Single(e => (string?)e.Attribute(x + "Name") == "TuningScroll");
        Assert.AreEqual("Auto", (string?)scroll.Attribute("VerticalScrollBarVisibility"));
        Assert.IsNull(scroll.Attribute("MaxHeight"));
        Assert.AreEqual("*", (string?)scroll.Parent!.Elements().First(e => e.Name.LocalName == "Grid.RowDefinitions").Elements().ElementAt(1).Attribute("Height"));
        var tau = document.Descendants().Single(e => (string?)e.Attribute(x + "Name") == "LabelTau");
        Assert.AreEqual("{DynamicResource SettingValueStyle}", (string?)tau.Attribute("Style"));
        Assert.IsNull(tau.Attribute("Foreground"), "A local foreground would override the shared disabled color.");
    }

    [TestMethod]
    public void TuningSectionsCollapseToHeaderRowWhenOverrideSwitchesAreOff()
    {
        var root = new DirectoryInfo(AppContext.BaseDirectory);
        while (root is not null && !File.Exists(Path.Combine(root.FullName, "PreySense.slnx"))) root = root.Parent;
        Assert.IsNotNull(root);
        XNamespace x = "http://schemas.microsoft.com/winfx/2006/xaml";

        var tuningDoc = XDocument.Load(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "ModeSettingsWindow.xaml"));
        foreach (var (panelName, switchName) in new[]
        {
            ("CpuBoostPanel", "SwitchApplyCpuBoost"),
            ("CpuLimitsPanel", "SwitchApplyCpuLimits"),
            ("GpuCapPanel", "SwitchApplyGpuLimits")
        })
        {
            var panel = tuningDoc.Descendants().Single(e => (string?)e.Attribute(x + "Name") == panelName);
            string? vis = (string?)panel.Attribute("Visibility");
            Assert.IsNotNull(vis, $"{panelName} must bind Visibility to {switchName}.");
            Assert.Contains($"ElementName={switchName}", vis);
            Assert.Contains("BoolToVis", vis);
        }

        var gameConfigDoc = XDocument.Load(Path.Combine(root.FullName, "PreySense.Frontend", "Views", "GameConfigWindow.xaml"));
        Assert.IsTrue(gameConfigDoc.Descendants().Any(e => (string?)e.Attribute(x + "Name") == "CpuBoostSwitch"),
            "GameConfigWindow must expose CpuBoostSwitch.");
        foreach (var switchName in new[] { "CpuLimitsSwitch", "CpuBoostSwitch", "CpuProcessorPolicySwitch", "GpuLimitsSwitch" })
        {
            Assert.IsTrue(
                gameConfigDoc.Descendants().Any(e =>
                {
                    string? vis = (string?)e.Attribute("Visibility");
                    return vis is not null && vis.Contains($"ElementName={switchName}") && vis.Contains("BoolToVis");
                }),
                $"GameConfigWindow must collapse controls for {switchName} when off.");
        }
    }
}
