using System.Management;
using PreySense.Core.Diagnostics;

namespace PreySense.Battery;

public sealed record BatteryDetails(int? DesignMwh, int? FullChargeMwh, int? Cycles,
    string? Manufacturer, string? Model, string? Chemistry)
{
    public double? HealthPercent => DesignMwh is > 0 && FullChargeMwh is > 0
        ? FullChargeMwh.Value * 100.0 / DesignMwh.Value : null;

    public static BatteryDetails Read()
    {
        var (design, full, cycles) = new SystemHardwareDiagnosticsProbe().ReadBatteryHealthInfo();
        string? manufacturer = null, model = null, chemistry = null;
        try
        {
            using var query = new ManagementObjectSearcher(@"root\WMI",
                "SELECT ManufactureName, DeviceName FROM BatteryStaticData");
            using var rows = query.Get();
            foreach (ManagementBaseObject row in rows)
            {
                using (row)
                {
                    manufacturer = (row["ManufactureName"] as string)?.Trim();
                    model = (row["DeviceName"] as string)?.Trim();
                    break;
                }
            }
        }
        catch (ManagementException) { }
        catch (UnauthorizedAccessException) { }
        try
        {
            using var query = new ManagementObjectSearcher("SELECT Chemistry FROM Win32_Battery");
            using var rows = query.Get();
            foreach (ManagementBaseObject row in rows)
            {
                using (row)
                {
                    chemistry = row["Chemistry"] switch
                    {
                        (ushort)3 => "Pb-acid",
                        (ushort)4 => "NiCd",
                        (ushort)5 => "NiMH",
                        (ushort)6 => "Li-ion",
                        (ushort)7 => "Zn-air",
                        (ushort)8 => "Li-poly",
                        _ => null
                    };
                    break;
                }
            }
        }
        catch (ManagementException) { }
        catch (UnauthorizedAccessException) { }
        return new(design, full, cycles, manufacturer, model, chemistry);
    }
}
