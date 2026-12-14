using PreySense.Battery;
using PreySense.Core.Configuration;
using PreySense.Core.Hardware;
using PreySense.Core.Services;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class ClubmanPlatformCapabilitiesTests
{
    [TestMethod]
    [DataRow((byte)0x07, (byte)0x04, (ushort)0x0001, true)]  // PT314-51s DSDT _Q58
    [DataRow((byte)0x07, (byte)0x04, (ushort)0x0000, true)]
    [DataRow((byte)0x07, (byte)0x05, (ushort)0x0001, true)]  // Standard Mode key
    [DataRow((byte)0x07, (byte)0x11, (ushort)0x0000, false)] // Fn+F11 brightness down
    [DataRow((byte)0x07, (byte)0x12, (ushort)0x0000, false)] // Fn+F12 brightness up
    [DataRow((byte)0x07, (byte)0x02, (ushort)0x0000, false)] // Backlight toggle
    public void HotkeyCodeTable_RecognizesClubmanQ58TurboEventAndRejectsBrightness(
        byte category, byte subEventId, ushort param, bool expected)
    {
        Assert.AreEqual(expected, HotkeyCodeTable.IsAcpiModeKeyEvent(category, subEventId, param));
        Assert.AreEqual(expected, TurboKeyWatcher.IsPhysicalModeKey(category, subEventId, param));
    }

    [TestMethod]
    public void SupportedModesMask0x33_ParsesFourModesWithoutEco_AndBatteryFallbackResolvesQuiet()
    {
        var supported = ProfileManager.ParseSupportedProfilesMask(0x33);

        CollectionAssert.AreEqual(new byte[] { 0x00, 0x01, 0x04, 0x05 }, supported.ToArray());
        Assert.IsFalse(supported.Contains((byte)0x06));
        Assert.AreEqual((byte)0x00, ProfileManager.ResolveFallbackMode(0x06, supported, PowerSourceKind.Battery));
        Assert.AreEqual((byte)0x01, ProfileManager.ResolveFallbackMode(0x06, new byte[] { 0x01, 0x04, 0x05 }, PowerSourceKind.Battery));
    }

    [TestMethod]
    public void DriverFactoryCalibration_SucceedsOnTigerLakeWithoutErm4OrEco()
    {
        AcerErm4Table.Reset();
        int previousSettle = DriverFactoryCalibration.LiveModeSettleOverrideMilliseconds;
        DriverFactoryCalibration.LiveModeSettleOverrideMilliseconds = 0;
        try
        {
            var hw = new ClubmanLiveHardware();
            var calibration = new DriverFactoryCalibration(hw, hw);

            var profiles = calibration.Capture(gpuBaselineWatts: 60, hw);

            Assert.IsFalse(calibration.CapturedGpuProfiles);
            Assert.HasCount(4, profiles);
            CollectionAssert.AreEquivalent(new[] { "Quiet", "Balanced", "Performance", "Turbo" }, profiles.Keys.ToArray());
            Assert.AreEqual(45, profiles["Quiet"].CpuPl1Watts);
            Assert.AreEqual(85, profiles["Turbo"].CpuPl1Watts);
            Assert.AreEqual(0x01, hw.CurrentMode, "Original Acer mode must be restored after calibration.");

            var tuning = new TuningConfig { FactoryDefaults = profiles };
            Assert.IsTrue(tuning.HasFactoryDefaults);
            Assert.IsTrue(tuning.HasFactoryDefaultsFor(new byte[] { 0x00, 0x01, 0x04, 0x05 }));
            Assert.IsFalse(tuning.HasFactoryDefaultsFor(new byte[] { 0x06, 0x00, 0x01, 0x04, 0x05 }));
        }
        finally
        {
            DriverFactoryCalibration.LiveModeSettleOverrideMilliseconds = previousSettle;
            AcerErm4Table.Reset();
        }
    }

    [TestMethod]
    public void TigerLakeAndClubmanDescriptors_MatchVerifiedHardwareContracts()
    {
        Assert.IsTrue(IntelMchbarLayouts.TryDecodeBase(0x9A148086u, 0xFED10001u, 0x00000000u, out ulong mchbar));
        Assert.AreEqual(0xFED00000UL, mchbar, "Tiger Lake Bits39To17 clears bits 16:0 (only bit 17+ kept).");

        var tcc = IntelTccTempMasks.Resolve(6, 0x8C);
        Assert.AreEqual(IntelTccTempMasks.TigerLake, tcc);

        // Firmware reporting 255 for GetGamingMiscSetting(2) must remain unknown/null, never confirmed MUX.
        Assert.IsNull(WmiController.GpuMuxFromFirmware(255UL << 8));
    }

    [TestMethod]
    [DataRow((byte)0, (byte)0x02, BatteryHealthControlState.Full, true)]
    [DataRow((byte)1, (byte)0x02, BatteryHealthControlState.Optimized, true)]
    [DataRow((byte)0, (byte)0x01, BatteryHealthControlState.Full, false)]
    public void BatteryControl_DecodesCalibrationSupportAndHealthState(
        byte statusByte, byte functionListMask, BatteryHealthControlState expectedState, bool expectedCalibrationSupported)
    {
        var reading = BatteryCalibrationService.DecodeHealthControlStatus(
            new[] { statusByte }, new byte[] { 0, 0 }, true, isWmiClassPresent: true, uFunctionList: functionListMask);

        Assert.AreEqual(expectedState, reading.State);
        Assert.AreEqual(expectedCalibrationSupported, reading.IsCalibrationSupported);
    }

    private sealed class ClubmanLiveHardware : ICpuDriverBackend, IPhysicalMemoryByteAccess, IAcerPowerModeController
    {
        private const ulong Mchbar = 0xFED20000UL;
        public byte CurrentMode = 0x01;

        private readonly Dictionary<byte, (int Pl1, int Pl2)> _modeLimits = new()
        {
            [0x00] = (45, 70),
            [0x01] = (65, 90),
            [0x04] = (75, 110),
            [0x05] = (85, 135)
        };

        public bool IsInitialized => true;
        public bool SupportsAcerPowerMode(byte mode) => _modeLimits.ContainsKey(mode);
        public bool TryGetAcerPowerMode(out byte mode) { mode = CurrentMode; return true; }
        public bool SetAcerPowerMode(byte mode)
        {
            if (!SupportsAcerPowerMode(mode)) return false;
            CurrentMode = mode;
            return true;
        }

        public bool TryReadMchbar(out ulong address) { address = Mchbar; return true; }

        public bool ReadMsr(uint msr, out ulong value)
        {
            if (msr == CpuPowerLimitController.MSR_RAPL_POWER_UNIT)
            {
                value = 0x000A0E03UL; // 1/8 W
                return true;
            }
            if (msr == CpuPowerLimitController.MSR_PKG_POWER_LIMIT)
            {
                value = (45UL * 8UL) | (1UL << 15) | ((90UL * 8UL) << 32) | (1UL << 47);
                return true;
            }
            value = 0;
            return false;
        }

        public bool WriteMsr(uint msr, ulong value) => false;

        public bool ReadPhysicalDword(ulong address, out uint value)
        {
            var (pl1, pl2) = _modeLimits[CurrentMode];
            if (address == Mchbar + 0x59A0)
            {
                value = (uint)(pl1 * 8) | (1u << 15) | (0x6Eu << 17);
                return true;
            }
            if (address == Mchbar + 0x59A4)
            {
                value = (uint)(pl2 * 8) | (1u << 15);
                return true;
            }
            value = 0;
            return false;
        }

        public bool WritePhysicalDword(ulong address, uint value) => false;
        public bool ReadPhysicalByte(ulong physicalAddress, out byte value) { value = 0; return false; }
        public bool WritePhysicalByte(ulong physicalAddress, byte value) => false;
        public void Dispose() { }
    }
}
