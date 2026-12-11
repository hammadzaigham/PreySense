using System.Collections.ObjectModel;
using System.Runtime.InteropServices;

namespace PreySense.Mode;

public sealed record CpuTopologyInfo(
    int TotalLogicalProcessors,
    int PhysicalCores,
    IReadOnlyList<byte> EfficiencyClasses,
    IReadOnlyDictionary<byte, int> CoreCountByClass)
{
    public bool IsHybrid => EfficiencyClasses.Count >= 2;
    public bool HasClass1 => EfficiencyClasses.Contains((byte)1);
    public bool HasClass2 => EfficiencyClasses.Contains((byte)2);
}

public static class CpuEfficiencyTopology
{
    private const uint RelationProcessorCore = 0;
    private const uint RelationProcessorPackage = 3;
    private const int ErrorInsufficientBuffer = 122;
    private const ushort AllProcessorGroups = 0xffff;
    private const int RecordHeaderSize = 8;
    private const int ProcessorRelationshipHeaderSize = 24;
    private const int EfficiencyClassOffset = RecordHeaderSize + 1;

    public static CpuTopologyInfo Detect()
    {
        if (OperatingSystem.IsWindows())
        {
            try
            {
                if (DetectWindowsTopology() is { } topology)
                    return topology;
            }
            catch (EntryPointNotFoundException) { }
            catch (DllNotFoundException) { }
        }

        int logicalProcessors = Environment.ProcessorCount;
        var counts = new Dictionary<byte, int> { [0] = logicalProcessors };
        return new CpuTopologyInfo(logicalProcessors, logicalProcessors, Array.AsReadOnly<byte>([0]),
            new ReadOnlyDictionary<byte, int>(counts));
    }

    internal static bool HasSingleProcessorPackage()
    {
        uint size = 0;
        if (GetLogicalProcessorInformationEx(RelationProcessorPackage, 0, ref size) ||
            Marshal.GetLastPInvokeError() != ErrorInsufficientBuffer || size < RecordHeaderSize || size > int.MaxValue)
            return false;

        nint buffer = Marshal.AllocHGlobal((int)size);
        try
        {
            uint returnedSize = size;
            return GetLogicalProcessorInformationEx(RelationProcessorPackage, buffer, ref returnedSize) &&
                returnedSize >= RecordHeaderSize && returnedSize <= size &&
                Marshal.ReadInt32(buffer) == RelationProcessorPackage &&
                Marshal.ReadInt32(buffer, sizeof(int)) == returnedSize;
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }

    private static CpuTopologyInfo? DetectWindowsTopology()
    {
        uint size = 0;
        if (GetLogicalProcessorInformationEx(RelationProcessorCore, 0, ref size)
            || Marshal.GetLastPInvokeError() != ErrorInsufficientBuffer
            || size == 0 || size > int.MaxValue)
        {
            return null;
        }

        nint buffer = Marshal.AllocHGlobal((int)size);
        try
        {
            uint returnedSize = size;
            if (!GetLogicalProcessorInformationEx(RelationProcessorCore, buffer, ref returnedSize)
                || returnedSize > size)
            {
                return null;
            }

            var counts = new SortedDictionary<byte, int>();
            int cores = 0;
            int length = (int)returnedSize;
            for (int offset = 0; offset < length;)
            {
                int remaining = length - offset;
                if (remaining < RecordHeaderSize)
                    return null;

                int relationship = Marshal.ReadInt32(buffer, offset);
                int recordSize = Marshal.ReadInt32(buffer, offset + sizeof(int));
                if (recordSize < RecordHeaderSize || recordSize > remaining)
                    return null;

                if (relationship == RelationProcessorCore)
                {
                    if (recordSize < RecordHeaderSize + ProcessorRelationshipHeaderSize)
                        return null;

                    byte efficiencyClass = Marshal.ReadByte(buffer, offset + EfficiencyClassOffset);
                    counts[efficiencyClass] = counts.GetValueOrDefault(efficiencyClass) + 1;
                    cores++;
                }

                offset += recordSize;
            }

            uint logicalProcessors = GetActiveProcessorCount(AllProcessorGroups);
            if (cores == 0 || logicalProcessors < cores || logicalProcessors > int.MaxValue)
                return null;

            return new CpuTopologyInfo((int)logicalProcessors, cores, Array.AsReadOnly(counts.Keys.ToArray()),
                new ReadOnlyDictionary<byte, int>(counts));
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }

    internal static IReadOnlyDictionary<int, byte>? TryReadLogicalProcessorEfficiencyClasses()
    {
        if (!OperatingSystem.IsWindows())
            return null;

        uint size = 0;
        if (GetLogicalProcessorInformationEx(RelationProcessorCore, 0, ref size) ||
            Marshal.GetLastWin32Error() != ErrorInsufficientBuffer ||
            size == 0)
        {
            return null;
        }

        nint buffer = Marshal.AllocHGlobal((int)size);
        try
        {
            uint returnedSize = size;
            if (!GetLogicalProcessorInformationEx(RelationProcessorCore, buffer, ref returnedSize) ||
                returnedSize > int.MaxValue)
            {
                return null;
            }

            var map = new Dictionary<int, byte>();
            int length = (int)returnedSize;
            int offset = 0;
            const int GroupCountOffset = RecordHeaderSize + 22;
            const int GroupMaskOffset = RecordHeaderSize + 24;
            int groupAffinitySize = IntPtr.Size + 8;

            while (offset < length)
            {
                int remaining = length - offset;
                if (remaining < RecordHeaderSize)
                    return null;

                int relationship = Marshal.ReadInt32(buffer, offset);
                int recordSize = Marshal.ReadInt32(buffer, offset + sizeof(int));
                if (recordSize < RecordHeaderSize || recordSize > remaining)
                    return null;

                if (relationship == RelationProcessorCore &&
                    recordSize >= GroupMaskOffset)
                {
                    byte efficiencyClass = Marshal.ReadByte(buffer, offset + EfficiencyClassOffset);
                    ushort groupCount = (ushort)Marshal.ReadInt16(buffer, offset + GroupCountOffset);
                    for (int g = 0; g < groupCount; g++)
                    {
                        int entryOffset = offset + GroupMaskOffset + (g * groupAffinitySize);
                        if (entryOffset + groupAffinitySize > offset + recordSize)
                            break;

                        ulong mask = unchecked((ulong)Marshal.ReadIntPtr(buffer, entryOffset).ToInt64());
                        ushort group = (ushort)Marshal.ReadInt16(buffer, entryOffset + IntPtr.Size);
                        int baseIndex = group * 64;
                        for (int bit = 0; bit < 64; bit++)
                        {
                            if ((mask & (1UL << bit)) != 0)
                                map[baseIndex + bit] = efficiencyClass;
                        }
                    }
                }

                offset += recordSize;
            }

            return map.Count > 0 ? map : null;
        }
        finally
        {
            Marshal.FreeHGlobal(buffer);
        }
    }

    [DllImport("kernel32.dll", SetLastError = true)]
    [return: MarshalAs(UnmanagedType.Bool)]
    private static extern bool GetLogicalProcessorInformationEx(uint relationshipType, nint buffer, ref uint returnedLength);

    [DllImport("kernel32.dll")]
    private static extern uint GetActiveProcessorCount(ushort groupNumber);
}
