using System;
using System.Collections.Generic;
using System.Reflection;
using System.Runtime.CompilerServices;
using System.Windows.Threading;
using PreySense.Battery;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using PreySense.Gpu;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class BatteryPowerTelemetryTests
{
    [TestMethod]
    public void Aggregate_RetainsRemainingChargeAndVoltageWhenRateIsUnavailable()
    {
        var status = new BatteryDeviceStatus(BatteryPowerInterpreter.BatterySystemBattery, 0,
            BatteryPowerInterpreter.BatteryUnknownRate, RemainingMwh: 30_000, VoltageMv: 15_000);
        var reading = BatteryPowerInterpreter.Aggregate([status], new(true, false, 50, 3600));
        Assert.IsNull(reading.PowerWatts);
        Assert.AreEqual(30_000u, reading.RemainingMwh);
        Assert.AreEqual(15_000u, reading.VoltageMv);
        Assert.AreEqual(3600, reading.RuntimeSeconds);
    }

    [TestMethod]
    public void BatteryDetails_ReportsMeasuredHealthWithoutClampingToDesignCapacity()
    {
        Assert.AreEqual(101d, new BatteryDetails(50_000, 50_500, 7, null, null, null).HealthPercent);
        Assert.IsNull(new BatteryDetails(0, 50_500, null, null, null, null).HealthPercent);
    }

    [TestMethod]
    public void InterpretRate_PositiveRate_ReturnsChargingAndSignedWatts()
    {
        var reading = BatteryPowerInterpreter.InterpretRate(
            rawRateMw: 42500,
            capabilities: BatteryPowerInterpreter.BatterySystemBattery,
            isAcConnected: true,
            batteryPercent: 64f);

        Assert.AreEqual(42.5, reading.PowerWatts!.Value, 0.001);
        Assert.AreEqual(42500, reading.RateMilliwatts);
        Assert.IsTrue(reading.IsAcConnected);
        Assert.AreEqual(BatteryPowerState.Charging, reading.State);
        Assert.AreEqual("+42.5 W", reading.FormattedWatts);
    }

    [TestMethod]
    public void InterpretRate_NegativeRateOnBattery_ReturnsDischargingAndMinusSign()
    {
        var reading = BatteryPowerInterpreter.InterpretRate(
            rawRateMw: -18700,
            capabilities: BatteryPowerInterpreter.BatterySystemBattery,
            isAcConnected: false,
            batteryPercent: 78f);

        Assert.AreEqual(-18.7, reading.PowerWatts!.Value, 0.001);
        Assert.AreEqual(-18700, reading.RateMilliwatts);
        Assert.IsFalse(reading.IsAcConnected);
        Assert.AreEqual(BatteryPowerState.Discharging, reading.State);
        Assert.AreEqual("−18.7 W", reading.FormattedWatts);
    }

    [TestMethod]
    public void InterpretRate_NegativeRateOnAc_DoesNotSuppressNegativeReadingAndMarksDischargingOnAc()
    {
        var reading = BatteryPowerInterpreter.InterpretRate(
            rawRateMw: -12400,
            capabilities: BatteryPowerInterpreter.BatterySystemBattery,
            isAcConnected: true,
            batteryPercent: 91f);

        Assert.IsNotNull(reading.PowerWatts);
        Assert.AreEqual(-12.4, reading.PowerWatts.Value, 0.001);
        Assert.IsTrue(reading.IsAcConnected);
        Assert.AreEqual(BatteryPowerState.DischargingOnAc, reading.State);
        Assert.AreEqual("−12.4 W", reading.FormattedWatts);
    }

    [TestMethod]
    public void InterpretRate_ZeroRate_ReturnsIdleZeroWatts()
    {
        var reading = BatteryPowerInterpreter.InterpretRate(
            rawRateMw: 0,
            capabilities: BatteryPowerInterpreter.BatterySystemBattery,
            isAcConnected: true,
            batteryPercent: 100f);

        Assert.AreEqual(0.0, reading.PowerWatts!.Value, 0.001);
        Assert.AreEqual(0, reading.RateMilliwatts);
        Assert.AreEqual(BatteryPowerState.Idle, reading.State);
        Assert.AreEqual("0.0 W", reading.FormattedWatts);
    }

    [TestMethod]
    public void InterpretRate_UnknownRate_ReturnsUnavailableNotZero()
    {
        var reading = BatteryPowerInterpreter.InterpretRate(
            rawRateMw: BatteryPowerInterpreter.BatteryUnknownRate,
            capabilities: BatteryPowerInterpreter.BatterySystemBattery,
            isAcConnected: true,
            batteryPercent: 50f);

        Assert.IsNull(reading.PowerWatts);
        Assert.IsNull(reading.RateMilliwatts);
        Assert.AreEqual(BatteryPowerState.Unavailable, reading.State);
        Assert.AreEqual("—", reading.FormattedWatts);
    }

    [TestMethod]
    public void InterpretRate_RelativeUnits_ReturnsUnavailableNotZero()
    {
        var reading = BatteryPowerInterpreter.InterpretRate(
            rawRateMw: 25000,
            capabilities: BatteryPowerInterpreter.BatterySystemBattery | BatteryPowerInterpreter.BatteryCapacityRelative,
            isAcConnected: true,
            batteryPercent: 50f);

        Assert.IsNull(reading.PowerWatts);
        Assert.IsNull(reading.RateMilliwatts);
        Assert.IsTrue(reading.IsRelativeUnits);
        Assert.IsTrue(reading.IsUnsupported);
        Assert.AreEqual(BatteryPowerState.Unavailable, reading.State);
        Assert.AreEqual("—", reading.FormattedWatts);
    }

    [TestMethod]
    public void Reader_RecoversFromTagInvalidationOnSleepResumeOrDeviceChange()
    {
        var transport = new FakeBatteryTransport();
        using var reader = new BatteryPowerReader(transport);

        var first = reader.Read();
        Assert.AreEqual(BatteryPowerState.Charging, first.State);
        Assert.AreEqual("+30.0 W", first.FormattedWatts);

        // Simulate sleep/resume or battery swap invalidating the old tag.
        transport.FailNextStatusThenUpdate(newRateMw: -15200, isAcConnected: true);
        var recovered = reader.Read();

        Assert.AreEqual(BatteryPowerState.DischargingOnAc, recovered.State);
        Assert.AreEqual("−15.2 W", recovered.FormattedWatts);
        Assert.IsGreaterThanOrEqualTo(2, transport.QueryTagCalls);
    }

    [TestMethod]
    public void Reader_NoBatteryDevices_ReturnsUnsupportedUnavailable()
    {
        var transport = new FakeBatteryTransport { HasDevices = false };
        using var reader = new BatteryPowerReader(transport);

        var reading = reader.Read();
        Assert.IsNull(reading.PowerWatts);
        Assert.IsTrue(reading.IsUnsupported);
        Assert.IsFalse(reading.HasBattery);
        Assert.AreEqual(BatteryPowerState.Unavailable, reading.State);
    }

    [TestMethod]
    public void DemandDrivenCollection_ReadsBatteryPowerOnlyForVisibleBatteryConsumers()
    {
        TelemetryCoordinator.Reset();
        var sources = new CountingTelemetrySources();
        long now = 10_000_000_000L;
        TelemetryCoordinator.ConfigureMetricSampler(
            (metrics, fanOnly) => TelemetryCollector.Read(metrics, sources, fanOnly) with
            {
                // The coordinator uses the fixture clock to check freshness.
                TimestampTicks = fanOnly ? 0 : now,
                ThermalTimestampTicks = now
            },
            () => now);

        try
        {
            // FanController / FanWindow / Overlay do NOT request BatteryPower.
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanController, true);
            TelemetryCoordinator.SetDemand(TelemetryDemand.FanWindow, true);
            TelemetryCoordinator.SetOverlayMetrics(TelemetryMetrics.CpuPower | TelemetryMetrics.GpuPower);
            TelemetryCoordinator.SetDemand(TelemetryDemand.Overlay, true);
            TelemetryCoordinator.Poll();
            Assert.AreEqual(0, sources.BatteryReadCount);

            // Dashboard (MainWindow) requests BatteryPower.
            now += 2_000_000_000L;
            TelemetryCoordinator.SetDemand(TelemetryDemand.MainWindow, true);
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, sources.BatteryReadCount);
            Assert.AreEqual(BatteryPowerState.DischargingOnAc, TelemetryCoordinator.CurrentSnapshot.BatteryPower?.State);

            // Hiding Dashboard stops BatteryPower reads.
            TelemetryCoordinator.SetDemand(TelemetryDemand.MainWindow, false);
            now += 2_000_000_000L;
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, sources.BatteryReadCount);

            // Live power in Metrics uses CPU/GPU readings and leaves battery demand alone.
            TelemetryCoordinator.SetDemand(TelemetryDemand.MetricsWindow, true);
            now += 2_000_000_000L;
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, sources.BatteryReadCount);

            TelemetryCoordinator.SetDemand(TelemetryDemand.MetricsWindow, false);
            now += 2_000_000_000L;
            TelemetryCoordinator.Poll();
            Assert.AreEqual(1, sources.BatteryReadCount);

            TelemetryCoordinator.SetDemand(TelemetryDemand.BatteryWindow, true);
            now += 2_000_000_000L;
            TelemetryCoordinator.Poll();
            Assert.AreEqual(2, sources.BatteryReadCount);

            TelemetryCoordinator.SetDemand(TelemetryDemand.BatteryWindow, false);
            now += 2_000_000_000L;
            TelemetryCoordinator.Poll();
            Assert.AreEqual(2, sources.BatteryReadCount);

        }
        finally
        {
            TelemetryCoordinator.Reset();
        }
    }

    [TestMethod]
    public void MainViewModel_FormatsBatteryStatesAndClearsWhenHidden()
    {
        TelemetryCoordinator.Reset();
        var vm = (MainViewModel)RuntimeHelpers.GetUninitializedObject(typeof(MainViewModel));
        typeof(MainViewModel).GetField("_dispatcher", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, Dispatcher.CurrentDispatcher);
        typeof(MainViewModel).GetField("_hw", BindingFlags.NonPublic | BindingFlags.Instance)!
            .SetValue(vm, new MockHardwareService());

        try
        {
            vm.SetMainWindowTelemetryVisible(true);
            vm.ApplyMainWindowTelemetry(TelemetrySnapshot.Empty with
            {
                IsValid = true,
                BatteryPower = new BatteryPowerReading(-14.3, -14300, true, 85f, BatteryPowerState.DischargingOnAc, HasBattery: true)
            });

            Assert.AreEqual("−14.3 W", vm.BatteryPowerText);
            Assert.AreEqual(BatteryPowerState.DischargingOnAc, vm.BatteryPowerState);
            Assert.Contains("85%", vm.BatteryStatusSummaryText);

            vm.SetMainWindowTelemetryVisible(false);
            Assert.AreEqual("—", vm.BatteryPowerText);
            Assert.AreEqual(BatteryPowerState.Unavailable, vm.BatteryPowerState);
        }
        finally
        {
            vm.SetMainWindowTelemetryVisible(false);
            TelemetryCoordinator.Reset();
        }
    }

    private sealed class CountingTelemetrySources : ITelemetrySources
    {
        public int BatteryReadCount { get; private set; }

        public CpuTelemetrySnapshot? ReadCpuUsage() => null;
        public int? ReadCpuTemperature() => 55;
        public float? ReadCpuVoltage() => null;
        public float? ReadCpuPower() => 25f;
        public (int? Performance, int? Efficiency) ReadCpuClocks() => default;
        public (int? Percent, int? UsedMb) ReadRamUsage() => default;
        public int? ReadRamSpeed() => null;
        public (int? Cpu, int? Gpu) ReadFanRpms(bool cpu, bool gpu) => (2000, 2000);
        public NvidiaGpuControl.Metrics ReadGpu(TelemetryMetrics metrics) => default;

        public BatteryPowerReading? ReadBatteryPower()
        {
            BatteryReadCount++;
            return new BatteryPowerReading(-18.7, -18700, true, 76f, BatteryPowerState.DischargingOnAc, HasBattery: true);
        }
    }

    private sealed class FakeBatteryTransport : IBatteryDeviceTransport
    {
        public bool HasDevices { get; set; } = true;
        public int QueryTagCalls { get; private set; }
        private uint _currentTag = 1;
        private int _rateMw = 30000;
        private bool _isAcConnected = true;
        private bool _failNextStatus;

        public void FailNextStatusThenUpdate(int newRateMw, bool isAcConnected)
        {
            _failNextStatus = true;
            _rateMw = newRateMw;
            _isAcConnected = isAcConnected;
        }

        public SystemPowerInfo GetSystemPowerInfo() => new(true, _isAcConnected, 75f);

        public IReadOnlyList<string> EnumerateBatteryDevicePaths() =>
            HasDevices ? new[] { @"\\?\acpi#pnp0c0a#1" } : Array.Empty<string>();

        public IBatteryDeviceHandle? OpenDevice(string devicePath) =>
            HasDevices ? new FakeHandle(this) : null;

        public void Dispose() { }

        private sealed class FakeHandle : IBatteryDeviceHandle
        {
            private readonly FakeBatteryTransport _owner;

            public FakeHandle(FakeBatteryTransport owner) => _owner = owner;

            public bool TryQueryTag(out uint tag)
            {
                _owner.QueryTagCalls++;
                tag = _owner._currentTag;
                return true;
            }

            public bool TryQueryInformation(uint tag, out uint capabilities)
            {
                capabilities = BatteryPowerInterpreter.BatterySystemBattery;
                return tag == _owner._currentTag;
            }

            public bool TryQueryStatus(uint tag, out uint powerState, out int rateMilliwatts)
            {
                if (_owner._failNextStatus)
                {
                    _owner._failNextStatus = false;
                    _owner._currentTag++;
                    powerState = 0;
                    rateMilliwatts = 0;
                    return false;
                }

                powerState = _owner._isAcConnected ? BatteryPowerInterpreter.BatteryPowerOnLine : 0u;
                rateMilliwatts = _owner._rateMw;
                return tag == _owner._currentTag;
            }

            public void Dispose() { }
        }
    }
}
