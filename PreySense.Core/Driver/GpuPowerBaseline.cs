using System;
using PreySense.Core.Configuration;

namespace PreySense.Core.Driver;

public static class GpuPowerBaseline
{
    public static int? FromMilliwatts(uint value)
    {
        if (value < 1000 || value > GpuPowerLimitConfiguration.MaximumPowerLimitWatts * 1000U) return null;
        return (int)Math.Round(value / 1000.0, MidpointRounding.AwayFromZero);
    }
    public static int? ReadWatts()
    {
        try
        {
            var config = ConfigurationService.Instance.GetCurrent();
            return config.Tuning.HasFactoryGpuProfiles
                ? VerifiedSavedWatts(config.Tuning.GpuBasePowerWatts)
                : null;
        }
        catch { return null; }
    }

    public static int? VerifiedSavedWatts(int? watts) =>
        watts is > 0 and <= GpuPowerLimitConfiguration.MaximumPowerLimitWatts ? watts : null;
}
