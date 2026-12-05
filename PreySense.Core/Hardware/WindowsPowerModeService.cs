using System.Runtime.InteropServices;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Mode;

namespace PreySense.Core.Hardware
{
    /// <summary>
    /// Applies the policy to the active source. Older Windows builds use the active overlay API.
    /// </summary>
    public static class WindowsPowerModeService
    {
        [DllImport("powrprof.dll")] private static extern uint PowerGetUserConfiguredACPowerMode(out Guid mode);
        [DllImport("powrprof.dll")] private static extern uint PowerGetUserConfiguredDCPowerMode(out Guid mode);
        [DllImport("powrprof.dll")] private static extern uint PowerSetUserConfiguredACPowerMode(ref Guid mode);
        [DllImport("powrprof.dll")] private static extern uint PowerSetUserConfiguredDCPowerMode(ref Guid mode);
        [DllImport("powrprof.dll")] private static extern uint PowerSetActiveOverlayScheme(Guid mode);

        public static Guid? GuidFor(WindowsPowerMode mode) => mode switch
        {
            WindowsPowerMode.Efficiency => Helpers.AcerWmi.WindowsPowerOverlayEfficiency,
            WindowsPowerMode.Balanced => Helpers.AcerWmi.WindowsPowerOverlayBalanced,
            WindowsPowerMode.Performance => Helpers.AcerWmi.WindowsPowerOverlayPerformance,
            _ => null
        };

        /// <summary>Applies the Windows power mode saved for an Acer mode, or its default. No-op when disabled.</summary>
        public static bool ApplyForMode(byte acerMode, PowerSourceKind source)
        {
            var mode = WindowsPowerPolicy.Resolve(ConfigurationService.Instance.GetCurrent().Tuning, acerMode);
            if (mode == WindowsPowerMode.Unchanged) return true;
            bool applied = Apply(mode, source);
            if (!applied) AppLogger.Log($"Windows power mode for 0x{acerMode:X2}: {mode} failed.");
            return applied;
        }

        public static bool Apply(WindowsPowerMode mode, PowerSourceKind source)
        {
            if (GuidFor(mode) is not Guid target) return true;
            try
            {
                if (source == PowerSourceKind.Unknown) return PowerSetActiveOverlayScheme(target) == 0;
                uint read = source == PowerSourceKind.Ac
                    ? PowerGetUserConfiguredACPowerMode(out Guid existing)
                    : PowerGetUserConfiguredDCPowerMode(out existing);
                if (read == 0 && existing == target) return true;
                uint result = source == PowerSourceKind.Ac
                    ? PowerSetUserConfiguredACPowerMode(ref target)
                    : PowerSetUserConfiguredDCPowerMode(ref target);
                return result is 50 or 120 ? PowerSetActiveOverlayScheme(target) == 0 : result == 0;
            }
            catch (EntryPointNotFoundException)
            {
                try { return PowerSetActiveOverlayScheme(target) == 0; }
                catch (Exception ex) { AppLogger.Log($"Windows power mode overlay failed: {ex.Message}"); return false; }
            }
            catch (Exception ex)
            {
                AppLogger.Log($"Windows power mode failed: {ex.Message}");
                return false;
            }
        }
    }
}
