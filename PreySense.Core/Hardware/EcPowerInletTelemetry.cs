using PreySense.Core.Services;

namespace PreySense.Core.Hardware;

/// <summary>
/// Physical power inlet as reported by verified Predator EUBC arbitration (<c>0x0B4D</c>).
/// This is additive detail on top of the existing AC/battery <see cref="PowerSourceKind"/> policy.
/// </summary>
public enum PowerInletKind : byte
{
    Unknown = 0,
    Battery = 1,
    UsbCPd = 2,
    Barrel = 3
}

/// <summary>
/// Read-only Fixed Supply USB-C PD contract decoded from verified EUBC registers.
/// Wattage is the negotiated contract ceiling, not instantaneous consumption.
/// </summary>
public readonly record struct UsbCPdContractTelemetry(
    int? ActivePort,
    double? VoltageVolts,
    double? CurrentAmps,
    int? NegotiatedWatts,
    bool IsValid,
    string? InvalidReason = null);

/// <summary>
/// Coherent EC power-inlet snapshot. Unavailable on unsupported EC layouts.
/// </summary>
public readonly record struct EcPowerInletTelemetry(
    bool Supported,
    PowerInletKind Inlet,
    byte? RawSourceCode,
    byte? RawSourceMirror,
    bool SourceMirrorMatches,
    byte? DecisionTraceCode,
    bool Port0Attached,
    bool Port1Attached,
    UsbCPdContractTelemetry Contract,
    string? Detail = null)
{
    public static EcPowerInletTelemetry Unsupported(string detail) =>
        new(false, PowerInletKind.Unknown, null, null, false, null, false, false,
            new UsbCPdContractTelemetry(null, null, null, null, false, detail), detail);
}

/// <summary>
/// Pure decode / consistency rules for Predator EUBC power-inlet telemetry (ZBJ-KQ live-verified).
/// </summary>
public static class EcPowerInletTelemetrySelection
{
    public const byte SourceBattery = 0;
    public const byte SourceUsbCPort0 = 1;
    public const byte SourceUsbCPort1 = 2;
    public const byte SourceBarrel = 3;

    public const double VoltageLsbVolts = 0.05;
    public const double CurrentLsbAmps = 0.01;
    public const int MaxContractWattsDelta = 1;

    /// <summary>
    /// Maps detailed inlet information onto the existing AC/battery policy enum.
    /// USB-C and barrel both count as AC for mode availability.
    /// </summary>
    public static PowerSourceKind ToAcBatteryKind(PowerInletKind inlet) => inlet switch
    {
        PowerInletKind.Battery => PowerSourceKind.Battery,
        PowerInletKind.Barrel or PowerInletKind.UsbCPd => PowerSourceKind.Ac,
        _ => PowerSourceKind.Unknown
    };

    public static PowerInletKind DecodeInlet(byte sourceCode) => sourceCode switch
    {
        SourceBattery => PowerInletKind.Battery,
        SourceUsbCPort0 or SourceUsbCPort1 => PowerInletKind.UsbCPd,
        SourceBarrel => PowerInletKind.Barrel,
        _ => PowerInletKind.Unknown
    };

    public static int? DecodeActiveUsbCPort(byte sourceCode) => sourceCode switch
    {
        SourceUsbCPort0 => 0,
        SourceUsbCPort1 => 1,
        _ => null
    };

    public static bool IsPortAttached(byte pdStatus) => (pdStatus & 0x01) != 0;

    public static UsbCPdContractTelemetry BuildContract(
        byte sourceCode,
        byte pd0Status,
        byte pd1Status,
        ushort port0CurrentRaw,
        ushort port0VoltageRaw,
        ushort port1CurrentRaw,
        ushort port1VoltageRaw,
        byte tcp0Watts,
        byte tcp1Watts)
    {
        int? port = DecodeActiveUsbCPort(sourceCode);
        if (port is null)
        {
            return new UsbCPdContractTelemetry(null, null, null, null, false,
                "Active source is not USB-C PD");
        }

        bool attached = port == 0 ? IsPortAttached(pd0Status) : IsPortAttached(pd1Status);
        if (!attached)
        {
            return new UsbCPdContractTelemetry(port, null, null, null, false,
                $"USB-C port {port} is active in 0x0B4D but attach bit is clear");
        }

        ushort iRaw = port == 0 ? port0CurrentRaw : port1CurrentRaw;
        ushort vRaw = port == 0 ? port0VoltageRaw : port1VoltageRaw;
        byte tcp = port == 0 ? tcp0Watts : tcp1Watts;

        if (iRaw == 0 && vRaw == 0 && tcp == 0)
        {
            return new UsbCPdContractTelemetry(port, null, null, null, false,
                "USB-C port attached but negotiated Fixed Supply fields are zero");
        }

        double volts = vRaw * VoltageLsbVolts;
        double amps = iRaw * CurrentLsbAmps;
        double calcWatts = volts * amps;
        int negotiated = tcp;

        if (tcp == 0 && calcWatts > 0)
            negotiated = (int)Math.Round(calcWatts);

        if (tcp > 0 && calcWatts > 0 && Math.Abs(tcp - calcWatts) > MaxContractWattsDelta)
        {
            // Renegotiation / torn snapshot: do not publish partial V/I/W as a usable contract.
            return new UsbCPdContractTelemetry(port, null, null, null, false,
                $"TCP watts ({tcp}) disagree with V×I ({calcWatts:0.#} W)");
        }

        if (negotiated <= 0 || negotiated > 240)
        {
            return new UsbCPdContractTelemetry(port, null, null, null, false,
                "Negotiated wattage out of Fixed Supply display range");
        }

        return new UsbCPdContractTelemetry(port, volts, amps, negotiated, true);
    }

    public static EcPowerInletTelemetry Assemble(
        byte sourceCode,
        byte sourceMirror,
        byte decisionTrace,
        byte pd0Status,
        byte pd1Status,
        ushort port0CurrentRaw,
        ushort port0VoltageRaw,
        ushort port1CurrentRaw,
        ushort port1VoltageRaw,
        byte tcp0Watts,
        byte tcp1Watts)
    {
        bool mirrorMatches = sourceCode == sourceMirror;
        var inlet = DecodeInlet(sourceCode);
        var contract = inlet == PowerInletKind.UsbCPd
            ? BuildContract(sourceCode, pd0Status, pd1Status,
                port0CurrentRaw, port0VoltageRaw, port1CurrentRaw, port1VoltageRaw, tcp0Watts, tcp1Watts)
            : new UsbCPdContractTelemetry(null, null, null, null, false, "Not a USB-C active source");

        string? detail = null;
        if (!mirrorMatches)
            detail = $"0x0B4D (0x{sourceCode:X2}) != mirror 0x0B4A (0x{sourceMirror:X2})";
        else if (inlet == PowerInletKind.Unknown)
            detail = $"Unrecognized power-source code 0x{sourceCode:X2}";

        // Mirror mismatch → treat as unavailable rather than publishing a stale/ambiguous inlet.
        if (!mirrorMatches)
        {
            return new EcPowerInletTelemetry(
                Supported: true,
                Inlet: PowerInletKind.Unknown,
                RawSourceCode: sourceCode,
                RawSourceMirror: sourceMirror,
                SourceMirrorMatches: false,
                DecisionTraceCode: decisionTrace,
                Port0Attached: IsPortAttached(pd0Status),
                Port1Attached: IsPortAttached(pd1Status),
                Contract: new UsbCPdContractTelemetry(null, null, null, null, false, detail),
                Detail: detail);
        }

        return new EcPowerInletTelemetry(
            Supported: true,
            Inlet: inlet,
            RawSourceCode: sourceCode,
            RawSourceMirror: sourceMirror,
            SourceMirrorMatches: true,
            DecisionTraceCode: decisionTrace,
            Port0Attached: IsPortAttached(pd0Status),
            Port1Attached: IsPortAttached(pd1Status),
            Contract: contract,
            Detail: detail);
    }

    public static string FormatInletLabel(PowerInletKind inlet, UsbCPdContractTelemetry contract) => inlet switch
    {
        PowerInletKind.Battery => "Battery",
        PowerInletKind.Barrel => "Barrel adapter",
        PowerInletKind.UsbCPd when contract.ActivePort is int p =>
            contract.IsValid && contract.NegotiatedWatts is int w
                ? $"USB-C PD (Port {p}, {w} W contract)"
                : $"USB-C PD (Port {p})",
        PowerInletKind.UsbCPd => "USB-C PD",
        _ => "Unknown / unavailable"
    };
}
