using System.Reflection;
using System.Runtime.CompilerServices;
using System.Windows.Threading;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class MainWindowTelemetryTests
{
    [TestMethod]
    public void ShowingAndHidingAddsAndRemovesOnlyMainWindowDemand()
    {
        TelemetryCoordinator.Reset();
        var vm = Create();
        try
        {
            vm.SetMainWindowTelemetryVisible(true);
            Assert.AreEqual(TelemetryCoordinator.MainWindowMetrics, TelemetryCoordinator.RequestedMetrics);
            vm.SetMainWindowTelemetryVisible(true);
            vm.SetMainWindowTelemetryVisible(false);
            Assert.AreEqual(TelemetryMetrics.None, TelemetryCoordinator.RequestedMetrics);
            Assert.IsFalse(TelemetryCoordinator.HasActiveDemand);
            Assert.AreEqual("—", vm.CpuTemperatureText);
        }
        finally { vm.SetMainWindowTelemetryVisible(false); TelemetryCoordinator.Reset(); }
    }

    [TestMethod]
    public void ReadingsPreserveUnavailableSensorsAndStoppedFansAndClearWhenHidden()
    {
        TelemetryCoordinator.Reset();
        var vm = Create();
        try
        {
            vm.SetMainWindowTelemetryVisible(true);
            vm.ApplyMainWindowTelemetry(TelemetrySnapshot.Empty with
            {
                IsValid = true, CpuTemp = 67, GpuTemp = null, CpuRpm = 0, GpuRpm = 3500
            });
            Assert.AreEqual(PreySense.Core.Services.TemperatureDisplay.Current.Format(67), vm.CpuTemperatureText);
            Assert.AreEqual("—", vm.GpuTemperatureText);
            Assert.AreEqual(67, vm.CpuTemperatureC);
            Assert.IsNull(vm.GpuTemperatureC);
            Assert.AreEqual("0 RPM", vm.CpuFanText);
            Assert.AreEqual("3500 RPM", vm.GpuFanText);
            vm.SetMainWindowTelemetryVisible(false);
            vm.ApplyMainWindowTelemetry(TelemetrySnapshot.Empty with { IsValid = true, CpuTemp = 99 });
            Assert.AreEqual("—", vm.CpuTemperatureText);
            Assert.IsNull(vm.CpuTemperatureC);
            Assert.IsNull(vm.GpuTemperatureC);
            vm.SetMainWindowTelemetryVisible(true);
            Assert.AreEqual("—", vm.GpuFanText);
        }
        finally { vm.SetMainWindowTelemetryVisible(false); TelemetryCoordinator.Reset(); }
    }

    [TestMethod]
    public void HidingMainWindowDoesNotDisableOverlayOrRequiredFanTemperatures()
    {
        TelemetryCoordinator.Reset();
        var vm = Create();
        try
        {
            TelemetryCoordinator.SetOverlayMetrics(TelemetryMetrics.CpuPower);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, true);
            vm.SetMainWindowTelemetryVisible(true);
            Assert.AreEqual(TelemetryCoordinator.MainWindowMetrics | TelemetryMetrics.CpuPower | TelemetryMetrics.CpuThrottleReasons, TelemetryCoordinator.RequestedMetrics);
            vm.SetMainWindowTelemetryVisible(false);
            Assert.AreEqual(TelemetryMetrics.CpuPower | TelemetryMetrics.Temperatures | TelemetryMetrics.CpuThrottleReasons, TelemetryCoordinator.RequestedMetrics);
        }
        finally { vm.SetMainWindowTelemetryVisible(false); TelemetryCoordinator.Reset(); }
    }

    private static MainViewModel Create()
    {
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, Dispatcher.CurrentDispatcher);
        return vm;
    }
}
