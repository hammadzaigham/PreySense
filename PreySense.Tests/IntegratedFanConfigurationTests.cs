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
                .Select(i => new FanPointConfig(new FanControlPoint { TempC = 40 + i, BoostPercent = i * 5 }))
                .ToArray();
            config.Fans.Performance.CpuPoints = points;
            service.Save(config);

            var reloaded = service.Reload();
            Assert.AreEqual(4, reloaded.SchemaVersion);
            CollectionAssert.AreEqual(points.Select(p => p.TempC).ToArray(),
                reloaded.Fans.Performance.CpuPoints!.Select(p => p.TempC).ToArray());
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
