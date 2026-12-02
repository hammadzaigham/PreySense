using System.Text.Json;
using System.Text.Json.Nodes;
using PreySense.Core.Configuration;
using PreySense.Rgb;

namespace PreySense.Tests;

[TestClass]
public class LightingConfigMigrationTests
{
    private string _tempDir = null!;
    private string _configPath = null!;

    [TestInitialize]
    public void Setup()
    {
        _tempDir = Path.Combine(Path.GetTempPath(), "PreySense_LightingMigration_" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(_tempDir);
        _configPath = Path.Combine(_tempDir, "preysense.json");
    }

    [TestCleanup]
    public void Cleanup()
    {
        if (Directory.Exists(_tempDir))
            Directory.Delete(_tempDir, recursive: true);
    }

    [TestMethod]
    public void Migration_PrefersKeyboardPaletteOverOtherDevices_AndRemovesPerDeviceCopies()
    {
        File.WriteAllText(_configPath, """
            {
              "SchemaVersion": 3,
              "Lighting": {
                "PowerModeColors": {},
                "Keyboard": {
                  "PowerModeColors": {
                    "05": "#654321",
                    "01": "#00AEC7"
                  }
                },
                "Devices": {
                  "Logo": {
                    "Mode": -2,
                    "PowerModeColors": {
                      "05": "#111111",
                      "04": "#222222"
                    }
                  },
                  "usb:1234": {
                    "Mode": -2,
                    "PowerModeColors": {
                      "05": "#333333",
                      "06": "#444444"
                    }
                  },
                  "Hotkey": {
                    "Mode": -2,
                    "PowerModeColors": {
                      "00": "#555555",
                      "06": "#777777"
                    }
                  }
                }
              }
            }
            """);

        using var service = new ConfigurationService(_configPath);
        var loaded = service.GetCurrent();

        Assert.AreEqual("#654321", loaded.Lighting.PowerModeColors["05"], "Keyboard section palette must win for Turbo (05).");
        Assert.IsFalse(loaded.Lighting.PowerModeColors.ContainsKey("01"), "Default Balanced (01) color must be omitted.");
        Assert.AreEqual("#444444", loaded.Lighting.PowerModeColors["06"], "Keyboard device (usb:1234) must beat Hotkey for Eco (06).");
        Assert.AreEqual("#555555", loaded.Lighting.PowerModeColors["00"], "Valid Quiet (00) override from Hotkey is preserved.");
        Assert.AreEqual("#222222", loaded.Lighting.PowerModeColors["04"], "Valid Performance (04) override from Logo is preserved.");

        using var savedDoc = JsonDocument.Parse(File.ReadAllText(_configPath));
        var lighting = savedDoc.RootElement.GetProperty("Lighting");
        Assert.IsFalse(lighting.GetProperty("Keyboard").TryGetProperty("PowerModeColors", out _));
        foreach (var device in lighting.GetProperty("Devices").EnumerateObject())
        {
            Assert.IsFalse(device.Value.TryGetProperty("PowerModeColors", out _),
                $"Device '{device.Name}' must not retain per-device PowerModeColors.");
        }
    }

    [TestMethod]
    public void SchemaVersion4_WithLegacyPerDevicePalettes_IsNormalizedOnLoad()
    {
        File.WriteAllText(_configPath, """
            {
              "SchemaVersion": 4,
              "Lighting": {
                "PowerModeColors": {
                  "04": "#AABBCC"
                },
                "Keyboard": {
                  "PowerModeColors": {
                    "04": "#999999",
                    "05": "#123456"
                  }
                },
                "Devices": {
                  "Hotkey": {
                    "Mode": -2,
                    "PowerModeColors": {
                      "05": "#654321",
                      "99": "#000000",
                      "00": "invalid"
                    }
                  }
                }
              }
            }
            """);

        using var service = new ConfigurationService(_configPath);
        var loaded = service.GetCurrent();

        Assert.AreEqual("#AABBCC", loaded.Lighting.PowerModeColors["04"], "Existing global palette must take precedence.");
        Assert.AreEqual("#123456", loaded.Lighting.PowerModeColors["05"], "Keyboard palette fills missing global slot.");
        Assert.HasCount(2, loaded.Lighting.PowerModeColors, "Invalid keys and malformed colors must be dropped.");

        using var savedDoc = JsonDocument.Parse(File.ReadAllText(_configPath));
        var lighting = savedDoc.RootElement.GetProperty("Lighting");
        Assert.IsFalse(lighting.GetProperty("Keyboard").TryGetProperty("PowerModeColors", out _));
        Assert.IsFalse(lighting.GetProperty("Devices").GetProperty("Hotkey").TryGetProperty("PowerModeColors", out _));
    }

    [TestMethod]
    public void SharedPaletteHelpers_ResolveZoneColorsAndApplySettingsFromGlobalPalette()
    {
        var shared = new Dictionary<string, string> { ["05"] = "#123456" };

        var zones = ModeKeyLighting.GetZoneColors(0x05, shared);
        Assert.AreEqual(("#123456", "#123456", "#123456", "#123456"), zones);

        var defaultZones = ModeKeyLighting.GetZoneColors(0x01, shared);
        Assert.AreEqual(("#00AEC7", "#00AEC7", "#00AEC7", "#00AEC7"), defaultZones);

        var resolved = ModeKeyLighting.ResolveForApply(
            new DeviceLightingConfig { Mode = ModeKeyLighting.FollowOperatingMode, Brightness = 20 },
            0x05,
            shared,
            sharedBrightness: 75);
        Assert.AreEqual("#123456", resolved.ColorHex);
        Assert.AreEqual(75, resolved.Brightness);
        Assert.AreEqual("#123456", resolved.LedColors[0]);
    }
}
