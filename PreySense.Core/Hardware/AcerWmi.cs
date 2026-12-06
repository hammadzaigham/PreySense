using System;
using PreySense.Core.Hardware;

namespace PreySense.Helpers
{
    public static class AcerWmi
    {
        public const string Namespace = HardwareDefinitions.Wmi.Namespace;

        public static class Classes
        {
            public const string GamingFunction = HardwareDefinitions.Wmi.ClassGamingFunction;
            public const string ApgeAction = HardwareDefinitions.Wmi.ClassApgeAction;
            public const string BatteryControl = HardwareDefinitions.Wmi.ClassBatteryControl;
        }

        public static class GamingMethods
        {
            public const string GetMiscSetting = HardwareDefinitions.Wmi.MethodGetMiscSetting;
            public const string SetMiscSetting = HardwareDefinitions.Wmi.MethodSetMiscSetting;
            public const string GetSystemInfo = HardwareDefinitions.Wmi.MethodGetSystemInfo;
            public const string SetFanSpeed = HardwareDefinitions.Wmi.MethodSetFanSpeed;
            public const string SetFanBehavior = HardwareDefinitions.Wmi.MethodSetFanBehavior;
            public const string GetFanTable = HardwareDefinitions.Wmi.MethodGetFanTable;
            public const string SetFanTable = HardwareDefinitions.Wmi.MethodSetFanTable;
            public const string SetProfile = HardwareDefinitions.Wmi.MethodSetProfile;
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
            public const string GetHealthControlStatus = "GetBatteryHealthControlStatus";
            public const string SetHealthControl = "SetBatteryHealthControl";
        }

        public static class GpuMux
        {
            public const int Optimus = HardwareDefinitions.Wmi.GpuMuxOptimus;
            public const int Automatic = HardwareDefinitions.Wmi.GpuMuxAutomatic;
            public const int Discrete = HardwareDefinitions.Wmi.GpuMuxDiscrete;
        }

        public static class Sensors
        {
            public const ulong CpuTemperature = HardwareDefinitions.Wmi.SensorCpuTemperature;
            public const ulong CpuFanRpm = HardwareDefinitions.Wmi.SensorCpuFanRpm;
            public const ulong GpuFanRpm = HardwareDefinitions.Wmi.SensorGpuFanRpm;
            public const ulong GpuTemperature = HardwareDefinitions.Wmi.SensorGpuTemperature;
        }

        public static readonly Guid WindowsPowerOverlayEfficiency = new("961cc777-2547-4f9d-8174-7d86181b8a7a");
        public static readonly Guid WindowsPowerOverlayBalanced = new("00000000-0000-0000-0000-000000000000");
        public static readonly Guid WindowsPowerOverlayPerformance = new("ded574b5-45a0-4f42-8737-46345c09c238");
    }
}
