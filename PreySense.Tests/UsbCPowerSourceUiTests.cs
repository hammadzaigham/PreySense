using System.Windows;
using PreySense.Battery;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;

namespace PreySense.Tests;

[TestClass]
public class UsbCPowerSourceUiTests
{
    [TestMethod]
    public void FormatBatteryTelemetry_DistinguishesUsbCPdBarrelAndUnsupportedFallback()
    {
        var idleAc = new BatteryPowerReading(0, 0, IsAcConnected: true, 80f, BatteryPowerState.Idle, HasBattery: true);
        var chargingAc = new BatteryPowerReading(25, 25000, IsAcConnected: true, 60f, BatteryPowerState.Charging, HasBattery: true);
        var onBattery = new BatteryPowerReading(-18, -18000, IsAcConnected: false, 75f, BatteryPowerState.Discharging, HasBattery: true);

        var usbC100 = new EcPowerInletTelemetry(
            Supported: true,
            Inlet: PowerInletKind.UsbCPd,
            RawSourceCode: 2,
            RawSourceMirror: 2,
            SourceMirrorMatches: true,
            DecisionTraceCode: 0,
            Port0Attached: false,
            Port1Attached: true,
            Contract: new UsbCPdContractTelemetry(1, 20.0, 5.0, 100, IsValid: true));

        var usbCInvalid = usbC100 with
        {
            Contract = new UsbCPdContractTelemetry(1, null, null, null, IsValid: false, InvalidReason: "Stale")
        };

        var barrel = new EcPowerInletTelemetry(
            Supported: true,
            Inlet: PowerInletKind.Barrel,
            RawSourceCode: 3,
            RawSourceMirror: 3,
            SourceMirrorMatches: true,
            DecisionTraceCode: 0,
            Port0Attached: false,
            Port1Attached: false,
            Contract: default);

        var unsupported = new EcPowerInletTelemetry(
            Supported: false,
            Inlet: PowerInletKind.Unknown,
            RawSourceCode: null,
            RawSourceMirror: null,
            SourceMirrorMatches: false,
            DecisionTraceCode: null,
            Port0Attached: false,
            Port1Attached: false,
            Contract: default);

        Assert.AreEqual("USB-C (100 W)", MainViewModel.FormatBatteryTelemetry(idleAc, usbC100).StateText);
        Assert.AreEqual("USB-C (100 W)", MainViewModel.FormatBatteryTelemetry(chargingAc, usbC100).InletText);
        Assert.AreEqual("AC Adapter", MainViewModel.FormatBatteryTelemetry(chargingAc, barrel).InletText);
        Assert.AreEqual("Battery", MainViewModel.FormatBatteryTelemetry(onBattery, barrel).InletText);
        StringAssert.Contains(MainViewModel.FormatBatteryTelemetry(chargingAc, usbC100).StateText, "USB-C (100 W)");
        Assert.AreEqual("USB-C", MainViewModel.FormatBatteryTelemetry(idleAc, usbCInvalid).StateText);
        Assert.AreEqual("AC Adapter", MainViewModel.FormatBatteryTelemetry(idleAc, barrel).StateText);
        Assert.AreEqual("Charging · AC Adapter", MainViewModel.FormatBatteryTelemetry(chargingAc, barrel).StateText);
        Assert.AreEqual("Battery", MainViewModel.FormatBatteryTelemetry(onBattery, barrel).StateText);
        Assert.AreEqual("AC Adapter", MainViewModel.FormatBatteryTelemetry(idleAc, unsupported).StateText);

    }

    [TestMethod]
    public void UpdatePowerInletState_TransitionsLiveBetweenBarrelAndUsbCPdWithoutClearingPreference()
    {
        using var vm = new MainViewModel(new MockHardwareService());
        vm.AdapterPowerLimitServiceFactory = () => new AdapterPowerLimitService(null, "Predator PHN16S-71");
        vm.LoadAdapterPowerLimitFromConfig(230);

        var usbC = new EcPowerInletTelemetry(
            Supported: true,
            Inlet: PowerInletKind.UsbCPd,
            RawSourceCode: 2,
            RawSourceMirror: 2,
            SourceMirrorMatches: true,
            DecisionTraceCode: 0,
            Port0Attached: false,
            Port1Attached: true,
            Contract: new UsbCPdContractTelemetry(1, 20.0, 5.0, 100, IsValid: true));

        vm.UpdatePowerInletState(usbC);
        Assert.IsTrue(vm.IsUsbCPowerDeliveryActive);
        Assert.AreEqual("100 W", vm.UsbCPowerDeliveryValueText);
        Assert.AreEqual("20 V · 5 A · Negotiated", vm.UsbCPowerDeliverySubtext);
        Assert.IsTrue(vm.IsBarrelAdapterPresetWritable);
        Assert.AreEqual(230, vm.AdapterPowerLimitRequestedWatts);

        var barrel = usbC with
        {
            Inlet = PowerInletKind.Barrel,
            RawSourceCode = 3,
            RawSourceMirror = 3,
            Port1Attached = false,
            Contract = default
        };

        vm.UpdatePowerInletState(barrel);
        Assert.IsFalse(vm.IsUsbCPowerDeliveryActive);
        Assert.IsTrue(vm.IsBarrelAdapterPresetWritable);
        Assert.AreEqual(230, vm.AdapterPowerLimitRequestedWatts);
    }
}
