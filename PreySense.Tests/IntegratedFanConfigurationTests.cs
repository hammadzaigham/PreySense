using PreySense.Core.Configuration;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public class IntegratedFanConfigurationTests
{
    [TestMethod]
    public void StableSchemaRoundTripPreservesLongSoftwareCurvesAndNativeLeadIn()
    {
        var directory = Directory.CreateTempSubdirectory("preysense-integration-");
        try
        {
            string path = Path.Combine(directory.FullName, ConfigurationService.ConfigFileName);
            File.WriteAllText(path, """
                {
                  "SchemaVersion": 4,
                  "Fans": {
                    "Balanced": {
                      "ControlMode": 2,
                      "NativeStages": [
                        { "CpuRiseC": 58, "GpuRiseC": 50, "CpuTargetRpm": 1750, "GpuTargetRpm": 1650 }
                      ]
                    }
                  },
                  "Games": {
                    "Profiles": [
                      { "DisplayName": "Stable game", "ExecutablePath": "game.exe", "ApplyFanOverride": true, "FanMode": 2 }
                    ]
                  }
                }
                """);
            using var service = new ConfigurationService(path);
            var config = service.GetCurrent();
            var points = Enumerable.Range(0, 15)
                .Select(i => new SoftwareCoolingPoint { CpuTempC = 40 + i, GpuTempC = 40 + i, CoolingPercent = i * 5 })
                .ToArray();
            config.Fans.Performance.SoftwareCoolingPoints = points;
            Assert.IsNull(config.Fans.Balanced.NativeCustomCpuCeilingRpm);
            Assert.IsNull(config.Fans.Balanced.NativeCustomGpuCeilingRpm);
            config.Fans.Balanced.NativeCustomCpuCeilingRpm = 4500;
            config.Fans.Balanced.NativeCustomGpuCeilingRpm = 4600;
            config.Fans.Turbo.NativeCustomCpuCeilingRpm = 0;
            service.Save(config);

            var reloaded = service.Reload();
            Assert.AreEqual(4, reloaded.SchemaVersion);
            CollectionAssert.AreEqual(points.Select(p => p.CpuTempC).ToArray(),
                reloaded.Fans.Performance.SoftwareCoolingPoints!.Select(p => p.CpuTempC).ToArray());
            Assert.AreEqual(4500, reloaded.Fans.Balanced.NativeCustomCpuCeilingRpm);
            Assert.AreEqual(4600, reloaded.Fans.Balanced.NativeCustomGpuCeilingRpm);
            Assert.IsNull(reloaded.Fans.Performance.NativeCustomCpuCeilingRpm);
            Assert.AreEqual(0, reloaded.Fans.Turbo.NativeCustomCpuCeilingRpm);
            Assert.IsNull(reloaded.Fans.Turbo.NativeCustomGpuCeilingRpm);
            var leadIn = reloaded.Fans.Balanced.NativeStages!.Single();
            Assert.AreEqual((1750, 1650, 58, 50),
                (leadIn.CpuTargetRpm, leadIn.GpuTargetRpm, leadIn.CpuRiseC, leadIn.GpuRiseC));
            var game = reloaded.Games.Profiles.Single();
            Assert.IsTrue(game.ApplyFanOverride);
            Assert.AreEqual(FanControlMode.Custom, game.FanMode);
        }
        finally { directory.Delete(recursive: true); }
    }
}
