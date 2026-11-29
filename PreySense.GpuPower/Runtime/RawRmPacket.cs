using System.Buffers.Binary;

namespace PreySense.GpuPower.Runtime;

public static class RawRmPacket
{
    public const int Size = 0x122D70;
    public const uint Api = 0x07000046;
    public const uint GetCommand = 0x2080A632;

    public static byte[] PrepareGet(uint gpuHandle, byte selector)
    {
        if (gpuHandle == 0 || selector is not 0xF7 and not 0xF8 and not 0xFE)
            throw new ArgumentException("A qualified nonzero GPU handle and F7/F8/FE selector are required.");
        byte[] packet = new byte[Size];
        Put(packet, 0x30, gpuHandle);
        Put(packet, 0x34, GetCommand);
        Put(packet, 0x3C, 1);
        packet[0x68] = selector;
        return packet;
    }

    public static void ValidateRequest(ReadOnlySpan<byte> packet, uint gpuHandle)
    {
        if (packet.Length != Size || gpuHandle == 0 ||
            BinaryPrimitives.ReadUInt32LittleEndian(packet[0x30..]) != gpuHandle ||
            BinaryPrimitives.ReadUInt32LittleEndian(packet[0x3C..]) != 1)
            throw new ArgumentException("Raw RM envelope identity, extent or count is invalid.");
        uint command = BinaryPrimitives.ReadUInt32LittleEndian(packet[0x34..]);
        byte selector = packet[0x68];
        if (command == GetCommand && selector is 0xF7 or 0xF8 or 0xFE) return;
        throw new InvalidOperationException("Only raw GPU power reads are supported.");
    }

    public static uint ValidateReply(int transportStatus, ReadOnlySpan<byte> packet)
    {
        if (packet.Length != Size) throw new ArgumentException("Raw RM reply extent changed.");
        uint completion = BinaryPrimitives.ReadUInt32LittleEndian(packet[0x2C..]);
        if (transportStatus != 0 || completion != 1)
            throw new IOException($"RM transport={transportStatus}, completion=0x{completion:X8}.");
        return BinaryPrimitives.ReadUInt32LittleEndian(packet[0x64..]);
    }

    private static void Put(Span<byte> packet, int offset, uint value) =>
        BinaryPrimitives.WriteUInt32LittleEndian(packet[offset..], value);
}
