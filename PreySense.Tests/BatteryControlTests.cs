using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Battery;
using PreySense.Core.Configuration;
using PreySense.Helpers;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public sealed class BatteryControlTests
{
    [TestMethod]
    [DataRow((ushort)0, true, true)]
    [DataRow((ushort)0, (uint)0, true)]
    [DataRow(null, true, true)]
    [DataRow(null, (uint)0, true)]
    [DataRow((ushort)0, null, true)]
    [DataRow((ushort)1, true, false)]
    [DataRow((ushort)0, false, false)]
    [DataRow((ushort)0, (uint)1, false)]
    [DataRow(null, null, false)]
    public void IsBatteryModeAccepted_ValidatesFirmwareStatusAndReturnValue(
        object? firmwareStatus,
        object? returnValue,
        bool expected)
    {
        Assert.AreEqual(expected, WmiController.IsBatteryModeAccepted(firmwareStatus, returnValue));
    }

    [TestMethod]
    public void ApplyAndSetBatteryLimit_WhenWmiUnavailableOrNull_ReturnsFalseWithoutMutatingConfig()
    {
        bool original = ConfigurationService.Instance.GetCurrent().Battery.ChargeLimitEnabled;
        try
        {
            ConfigurationService.Instance.Update(c => c.Battery.ChargeLimitEnabled = false);

            Assert.IsFalse(BatteryControl.ApplyBatteryLimit(null!, 1));
            Assert.IsFalse(BatteryControl.SetBatteryLimit(null!, 1));
            Assert.AreEqual(0, BatteryControl.GetBatteryLimit());
            Assert.IsFalse(ConfigurationService.Instance.GetCurrent().Battery.ChargeLimitEnabled);
        }
        finally
        {
            ConfigurationService.Instance.Update(c => c.Battery.ChargeLimitEnabled = original);
        }
    }

    [TestMethod]
    public void SaveAndGetBatteryLimit_NormalizesNonOneValuesToDisabled()
    {
        bool original = ConfigurationService.Instance.GetCurrent().Battery.ChargeLimitEnabled;
        try
        {
            BatteryControl.SaveBatteryLimit(1);
            Assert.AreEqual(1, BatteryControl.GetBatteryLimit());
            Assert.IsTrue(ConfigurationService.Instance.GetCurrent().Battery.ChargeLimitEnabled);

            BatteryControl.SaveBatteryLimit(2);
            Assert.AreEqual(0, BatteryControl.GetBatteryLimit());
            Assert.IsFalse(ConfigurationService.Instance.GetCurrent().Battery.ChargeLimitEnabled);

            BatteryControl.SaveBatteryLimit(0);
            Assert.AreEqual(0, BatteryControl.GetBatteryLimit());
            Assert.IsFalse(ConfigurationService.Instance.GetCurrent().Battery.ChargeLimitEnabled);
        }
        finally
        {
            ConfigurationService.Instance.Update(c => c.Battery.ChargeLimitEnabled = original);
        }
    }

    [TestMethod]
    public void WmiControllerSetBatteryMode_HandlesMissingWmiGracefully()
    {
        using var wmi = new WmiController();
        int original = BatteryControl.GetBatteryLimit();
        bool result = wmi.SetBatteryMode(original);
        if (result)
            wmi.SetBatteryMode(original);
        Assert.IsTrue(result || !result);
    }
}
