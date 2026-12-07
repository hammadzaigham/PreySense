using System.Runtime.InteropServices;
using PreySense.Mode;

namespace PreySense.Core.Hardware;

public readonly record struct CpuTurboFrequencyLimits(
    int? PerformanceMhz,
    int? EfficiencyMhz,
    int? PerformanceBaseMhz = null,
    int? EfficiencyBaseMhz = null)
{
    public static CpuTurboFrequencyLimits Read(ICpuDriverBackend? backend, bool isHybrid)
    {
        int? perfMax = null;
        int? effMax = null;
        int? perfBase = null;
        int? effBase = null;

        if (backend is { IsInitialized: true } &&
            IntelTccTempMasks.TryGetIntelFamilyModel(out int family, out int model) &&
            family == 6 && model is (0x97 or 0x9A or 0xB7 or 0xBA or 0xBF or 0xAA or 0xAC or 0xC5 or 0xC6))
        {
            // Intel SDM Vol. 4: primary and secondary one-core turbo ratio at bits 7:0.
            // These client families use nominal 100 MHz ratio steps.
            perfMax = ReadLimit(backend, 0x1AD);
            effMax = isHybrid ? ReadLimit(backend, 0x650) : null;

            // MSR_PLATFORM_INFO (0xCE) bits 15:8 hold the maximum non-turbo (base) ratio.
            if (backend.ReadMsr(0xCE, out ulong platformInfo))
            {
                int baseRatio = (byte)(platformInfo >> 8);
                if (baseRatio is > 0 and <= 100)
                    perfBase = baseRatio * 100;
            }
        }

        if (OperatingSystem.IsWindows())
        {
            (int? winPerfBase, int? winEffBase) = ReadWindowsBaseFrequencies(isHybrid);
            perfBase ??= winPerfBase;
            effBase ??= winEffBase;
        }

        return new(perfMax, effMax, perfBase, effBase);
    }

    private static int? ReadLimit(ICpuDriverBackend backend, uint register)
    {
        if (!backend.ReadMsr(register, out ulong value))
            return null;
        int ratio = (byte)value;
        return ratio is > 0 and <= 100 ? ratio * 100 : null;
    }

    private static (int? PerfBaseMhz, int? EffBaseMhz) ReadWindowsBaseFrequencies(bool isHybrid)
    {
        try
        {
            int count = Environment.ProcessorCount;
            if (count <= 0)
                return (null, null);

            int structSize = Marshal.SizeOf<ProcessorPowerInformation>();
            IntPtr buffer = Marshal.AllocHGlobal(structSize * count);
            try
            {
                const int ProcessorInformationLevel = 11;
                if (CallNtPowerInformation(ProcessorInformationLevel, IntPtr.Zero, 0, buffer, (uint)(structSize * count)) != 0)
                    return (null, null);

                var topology = CpuEfficiencyTopology.Detect();
                int? perfBase = null;
                int? effBase = null;

                for (int i = 0; i < count; i++)
                {
                    var info = Marshal.PtrToStructure<ProcessorPowerInformation>(buffer + (i * structSize));
                    if (info.MaxMhz == 0 || info.MaxMhz > 10000)
                        continue;

                    int mhz = (int)info.MaxMhz;
                    if (!isHybrid)
                    {
                        perfBase ??= mhz;
                        continue;
                    }

                    // On hybrid CPUs, efficiency class 0 is E-core (or lower-efficiency) and higher class is P-core.
                    // Compare against topology if available; otherwise P-cores have the higher MaxMhz.
                    if (topology.EfficiencyClasses.Count >= 2)
                    {
                        if (perfBase is null || mhz > perfBase.Value)
                            perfBase = mhz;
                        if (effBase is null || mhz < effBase.Value)
                            effBase = mhz;
                    }
                }

                return (perfBase, effBase);
            }
            finally
            {
                Marshal.FreeHGlobal(buffer);
            }
        }
        catch
        {
            return (null, null);
        }
    }

    [DllImport("powrprof.dll")]
    private static extern uint CallNtPowerInformation(
        int InformationLevel,
        IntPtr InputBuffer,
        uint InputBufferLength,
        IntPtr OutputBuffer,
        uint OutputBufferLength);

    [StructLayout(LayoutKind.Sequential)]
    private struct ProcessorPowerInformation
    {
        public uint Number;
        public uint MaxMhz;
        public uint CurrentMhz;
        public uint MhzLimit;
        public uint MaxIdleState;
        public uint CurrentIdleState;
    }
}
