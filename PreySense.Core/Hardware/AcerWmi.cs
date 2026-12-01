using System;

namespace PreySense.Helpers
{
    public static class AcerWmi
    {
        public const string Namespace = @"root\WMI";

        public static class Classes
        {
            public const string GamingFunction = "AcerGamingFunction";
            public const string ApgeAction = "APGeAction";
            public const string BatteryControl = "BatteryControl";
        }

        public static class GamingMethods
        {
            public const string GetMiscSetting = "GetGamingMiscSetting";
            public const string SetMiscSetting = "SetGamingMiscSetting";
            public const string GetSystemInfo = "GetGamingSysInfo";
            public const string SetFanSpeed = "SetGamingFanSpeed";
            public const string SetFanBehavior = "SetGamingFanBehavior";
            public const string GetFanTable = "GetGamingFanTable";
            public const string SetFanTable = "SetGamingFanTable";
            public const string SetProfile = "SetGamingProfile";
        }

        public static class ApgeMethods
        {
            public const string GetFunction = "GetFunction";
            public const string SetFunction = "SetFunction";
        }

        public static class ApgeFunctions
        {
            public const ulong CoolBoostKindQuery = 0x0007ul;
            public const ulong CoolBoostStateQuery = 0x0207ul;
            public const ulong CoolBoostEnable = 0x10007ul;
            public const ulong CoolBoostDisable = 0x0007ul;
            public const byte KindCoolBoost = 1;
            public const byte KindOperatingMode = 6;
        }

        public static class BatteryMethods
        {
            public const string SetHealthControl = "SetBatteryHealthControl";
        }

        public static class GpuMux
        {
            public const int Optimus = 0;
            public const int Automatic = 1;
            public const int Discrete = 2;
        }

        public static class Sensors
        {
            public const ulong CpuTemperature = 0x01;
            public const ulong CpuFanRpm = 0x02;
            public const ulong GpuFanRpm = 0x06;
            public const ulong GpuTemperature = 0x0A;
        }

        public static readonly Guid WindowsPowerOverlayEfficiency = new("961cc777-2547-4f9d-8174-7d86181b8a7a");
        public static readonly Guid WindowsPowerOverlayBalanced = new("00000000-0000-0000-0000-000000000000");
        public static readonly Guid WindowsPowerOverlayPerformance = new("ded574b5-45a0-4f42-8737-46345c09c238");
    }
}
