using PreySense.Core.Hardware;
using PreySense.Core.Services;

namespace PreySense.Tests;

[TestClass]
public class EcPowerInletTelemetrySelectionTests
{
    // Live-verified Port1 Fixed Supply: 20 V / 5 A / 100 W (LSB 50 mV / 10 mA).
    private const ushort LivePort1CurrentRaw = 500;
    private const ushort LivePort1VoltageRaw = 400;

    [TestMethod]
    public void ToAcBatteryKind_MapsUsbCAndBarrelToAc_BatteryToBattery()
    {
        Assert.AreEqual(PowerSourceKind.Battery, EcPowerInletTelemetrySelection.ToAcBatteryKind(PowerInletKind.Battery));
        Assert.AreEqual(PowerSourceKind.Ac, EcPowerInletTelemetrySelection.ToAcBatteryKind(PowerInletKind.Barrel));
        Assert.AreEqual(PowerSourceKind.Ac, EcPowerInletTelemetrySelection.ToAcBatteryKind(PowerInletKind.UsbCPd));
        Assert.AreEqual(PowerSourceKind.Unknown, EcPowerInletTelemetrySelection.ToAcBatteryKind(PowerInletKind.Unknown));
    }

    [TestMethod]
    public void Assemble_BatteryToUsbCPort1_YieldsValidContract()
    {
        var battery = Seed(source: 0, mirror: 0, pd1: 0, i1: 0, v1: 0, tcp1: 0);
        Assert.AreEqual(PowerInletKind.Battery, battery.Inlet);
        Assert.IsFalse(battery.Contract.IsValid);

        var usb = Seed(
            source: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            mirror: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            pd1: 0x89,
            i1: LivePort1CurrentRaw,
            v1: LivePort1VoltageRaw,
            tcp1: 100);

        Assert.IsTrue(usb.Supported);
        Assert.AreEqual(PowerInletKind.UsbCPd, usb.Inlet);
        Assert.IsTrue(usb.Contract.IsValid);
        Assert.AreEqual(1, usb.Contract.ActivePort);
        Assert.AreEqual(20.0, usb.Contract.VoltageVolts);
        Assert.AreEqual(5.0, usb.Contract.CurrentAmps);
        Assert.AreEqual(100, usb.Contract.NegotiatedWatts);
        Assert.AreEqual(PowerSourceKind.Ac, EcPowerInletTelemetrySelection.ToAcBatteryKind(usb.Inlet));
    }

    [TestMethod]
    public void Assemble_UsbCToBattery_ClearsContract()
    {
        var usb = Seed(
            source: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            mirror: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            pd1: 0x89,
            i1: LivePort1CurrentRaw,
            v1: LivePort1VoltageRaw,
            tcp1: 100);
        Assert.IsTrue(usb.Contract.IsValid);

        var battery = Seed(source: 0, mirror: 0, pd1: 0x89, i1: LivePort1CurrentRaw, v1: LivePort1VoltageRaw, tcp1: 100);
        Assert.AreEqual(PowerInletKind.Battery, battery.Inlet);
        Assert.IsFalse(battery.Contract.IsValid);
        Assert.IsNull(battery.Contract.NegotiatedWatts);
        Assert.IsNull(battery.Contract.ActivePort);
    }

    [TestMethod]
    public void Assemble_UsbCToBarrel_And_BarrelToUsbC()
    {
        var barrel = Seed(source: 3, mirror: 3, pd1: 0, i1: 0, v1: 0, tcp1: 0);
        Assert.AreEqual(PowerInletKind.Barrel, barrel.Inlet);
        Assert.IsFalse(barrel.Contract.IsValid);

        var usb = Seed(
            source: EcPowerInletTelemetrySelection.SourceUsbCPort0,
            mirror: EcPowerInletTelemetrySelection.SourceUsbCPort0,
            pd0: 0x01,
            i0: 300,
            v0: 400,
            tcp0: 60);
        Assert.AreEqual(PowerInletKind.UsbCPd, usb.Inlet);
        Assert.AreEqual(0, usb.Contract.ActivePort);
        Assert.IsTrue(usb.Contract.IsValid);
        Assert.AreEqual(60, usb.Contract.NegotiatedWatts);
        Assert.AreEqual(20.0, usb.Contract.VoltageVolts);
        Assert.AreEqual(3.0, usb.Contract.CurrentAmps);

        var backToBarrel = Seed(source: 3, mirror: 3, pd0: 0x01, i0: 300, v0: 400, tcp0: 60);
        Assert.AreEqual(PowerInletKind.Barrel, backToBarrel.Inlet);
        Assert.IsFalse(backToBarrel.Contract.IsValid);
        Assert.IsNull(backToBarrel.Contract.NegotiatedWatts);
    }

    [TestMethod]
    public void Assemble_BothPortsAttached_UsesActiveSourcePortOnly()
    {
        var port0 = Seed(
            source: EcPowerInletTelemetrySelection.SourceUsbCPort0,
            mirror: EcPowerInletTelemetrySelection.SourceUsbCPort0,
            pd0: 0x01,
            pd1: 0x89,
            i0: 325,
            v0: 400,
            tcp0: 65,
            i1: LivePort1CurrentRaw,
            v1: LivePort1VoltageRaw,
            tcp1: 100);
        Assert.AreEqual(0, port0.Contract.ActivePort);
        Assert.AreEqual(65, port0.Contract.NegotiatedWatts);
        Assert.IsTrue(port0.Port0Attached);
        Assert.IsTrue(port0.Port1Attached);

        var port1 = Seed(
            source: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            mirror: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            pd0: 0x01,
            pd1: 0x89,
            i0: 325,
            v0: 400,
            tcp0: 65,
            i1: LivePort1CurrentRaw,
            v1: LivePort1VoltageRaw,
            tcp1: 100);
        Assert.AreEqual(1, port1.Contract.ActivePort);
        Assert.AreEqual(100, port1.Contract.NegotiatedWatts);
    }

    [TestMethod]
    public void Assemble_MirrorMismatch_PublishesUnknownWithoutStaleContract()
    {
        var mismatched = Seed(
            source: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            mirror: EcPowerInletTelemetrySelection.SourceBarrel,
            pd1: 0x89,
            i1: LivePort1CurrentRaw,
            v1: LivePort1VoltageRaw,
            tcp1: 100);

        Assert.IsTrue(mismatched.Supported);
        Assert.AreEqual(PowerInletKind.Unknown, mismatched.Inlet);
        Assert.IsFalse(mismatched.SourceMirrorMatches);
        Assert.IsFalse(mismatched.Contract.IsValid);
        Assert.IsNull(mismatched.Contract.NegotiatedWatts);
        StringAssert.Contains(mismatched.Detail!, "0x0B4D");
    }

    [TestMethod]
    public void BuildContract_ActiveUsbCWithoutAttach_IsInvalid()
    {
        var contract = EcPowerInletTelemetrySelection.BuildContract(
            EcPowerInletTelemetrySelection.SourceUsbCPort1,
            pd0Status: 0,
            pd1Status: 0,
            port0CurrentRaw: 0,
            port0VoltageRaw: 0,
            port1CurrentRaw: LivePort1CurrentRaw,
            port1VoltageRaw: LivePort1VoltageRaw,
            tcp0Watts: 0,
            tcp1Watts: 100);

        Assert.IsFalse(contract.IsValid);
        Assert.AreEqual(1, contract.ActivePort);
        StringAssert.Contains(contract.InvalidReason!, "attach");
    }

    [TestMethod]
    public void BuildContract_TcpDisagreesWithVoltageCurrent_IsInvalid_ClearsStaleFields()
    {
        var contract = EcPowerInletTelemetrySelection.BuildContract(
            EcPowerInletTelemetrySelection.SourceUsbCPort1,
            pd0Status: 0,
            pd1Status: 0x89,
            port0CurrentRaw: 0,
            port0VoltageRaw: 0,
            port1CurrentRaw: LivePort1CurrentRaw,
            port1VoltageRaw: LivePort1VoltageRaw,
            tcp0Watts: 0,
            tcp1Watts: 65);

        Assert.IsFalse(contract.IsValid);
        Assert.AreEqual(1, contract.ActivePort);
        Assert.IsNull(contract.VoltageVolts);
        Assert.IsNull(contract.CurrentAmps);
        Assert.IsNull(contract.NegotiatedWatts);
        StringAssert.Contains(contract.InvalidReason!, "disagree");
    }

    [TestMethod]
    public void Assemble_ContractRenegotiation_ReplacesPriorWattsWithoutStaleValues()
    {
        var at100 = Seed(
            source: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            mirror: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            pd1: 0x89,
            i1: LivePort1CurrentRaw,
            v1: LivePort1VoltageRaw,
            tcp1: 100);
        Assert.AreEqual(100, at100.Contract.NegotiatedWatts);

        // Torn renegotiation snapshot: TCP already 65 while V/I still report 100 W.
        var torn = Seed(
            source: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            mirror: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            pd1: 0x89,
            i1: LivePort1CurrentRaw,
            v1: LivePort1VoltageRaw,
            tcp1: 65);
        Assert.IsFalse(torn.Contract.IsValid);
        Assert.IsNull(torn.Contract.NegotiatedWatts);
        Assert.IsNull(torn.Contract.VoltageVolts);

        var at65 = Seed(
            source: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            mirror: EcPowerInletTelemetrySelection.SourceUsbCPort1,
            pd1: 0x89,
            i1: 325,
            v1: 400,
            tcp1: 65);
        Assert.IsTrue(at65.Contract.IsValid);
        Assert.AreEqual(65, at65.Contract.NegotiatedWatts);
        Assert.AreEqual(20.0, at65.Contract.VoltageVolts);
        Assert.AreEqual(3.25, at65.Contract.CurrentAmps);
    }

    [TestMethod]
    public void BuildContract_ZeroFieldsWhileAttached_IsInvalid_StaleCleared()
    {
        var contract = EcPowerInletTelemetrySelection.BuildContract(
            EcPowerInletTelemetrySelection.SourceUsbCPort0,
            pd0Status: 0x01,
            pd1Status: 0,
            port0CurrentRaw: 0,
            port0VoltageRaw: 0,
            port1CurrentRaw: 0,
            port1VoltageRaw: 0,
            tcp0Watts: 0,
            tcp1Watts: 0);

        Assert.IsFalse(contract.IsValid);
        Assert.IsNull(contract.VoltageVolts);
        Assert.IsNull(contract.NegotiatedWatts);
    }

    [TestMethod]
    public void Assemble_UnrecognizedSourceCode_IsUnknown()
    {
        var unknown = Seed(source: 0x7F, mirror: 0x7F);
        Assert.AreEqual(PowerInletKind.Unknown, unknown.Inlet);
        Assert.IsTrue(unknown.SourceMirrorMatches);
        StringAssert.Contains(unknown.Detail!, "Unrecognized");
    }

    [TestMethod]
    public void FormatInletLabel_IncludesPortAndContractWattsWhenValid()
    {
        var valid = new UsbCPdContractTelemetry(1, 20, 5, 100, true);
        Assert.AreEqual("USB-C PD (Port 1, 100 W contract)",
            EcPowerInletTelemetrySelection.FormatInletLabel(PowerInletKind.UsbCPd, valid));

        var invalid = new UsbCPdContractTelemetry(0, null, null, null, false, "stale");
        Assert.AreEqual("USB-C PD (Port 0)",
            EcPowerInletTelemetrySelection.FormatInletLabel(PowerInletKind.UsbCPd, invalid));
    }

    private static EcPowerInletTelemetry Seed(
        byte source,
        byte mirror,
        byte decisionTrace = 0x17,
        byte pd0 = 0,
        byte pd1 = 0,
        ushort i0 = 0,
        ushort v0 = 0,
        ushort i1 = 0,
        ushort v1 = 0,
        byte tcp0 = 0,
        byte tcp1 = 0) =>
        EcPowerInletTelemetrySelection.Assemble(
            source, mirror, decisionTrace, pd0, pd1, i0, v0, i1, v1, tcp0, tcp1);
}
