using System.Runtime.InteropServices;
using System.Buffers.Binary;

namespace PreySense.GpuPower.Runtime.Windows;

public static class BootSession
{
    [DllImport("ntdll.dll")]
    private static extern int NtQuerySystemInformation(int informationClass, byte[] information,
        uint size, out uint returned);

    // SystemTimeOfDayInformation begins with the kernel boot FILETIME.
    public static string GetId()
    {
        byte[] info = new byte[48];
        int status = NtQuerySystemInformation(3, info, (uint)info.Length, out uint returned);
        if (status != 0 || returned < 8)
            throw new IOException($"Kernel boot identity unavailable: 0x{status:X8}.");
        return BinaryPrimitives.ReadInt64LittleEndian(info).ToString("X16",
            System.Globalization.CultureInfo.InvariantCulture);
    }
}
