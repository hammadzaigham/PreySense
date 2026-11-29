using System.Buffers.Binary;
using System.Reflection.PortableExecutable;
using System.Security.Cryptography;

namespace PreySense.GpuPower.Runtime;

public sealed record RawRmContract(int TransportRva, string UserSha256, bool SetAbiQualified,
    string Details);

public static class RawRmAbi
{
    private static readonly byte[] MovR8dPacketSize = [0x41, 0xB8, 0x70, 0x2D, 0x12, 0x00];
    private static readonly byte[] XorR9d = [0x45, 0x33, 0xC9];
    private static readonly byte[] MovEcxApiCall = [0xB9, 0x46, 0x00, 0x00, 0x07, 0xE8];

    public static RawRmContract Qualify(byte[] file, string kmdSha256 = "")
    {
        string hash = Convert.ToHexString(SHA256.HashData(file));
        using var pe = new PEReader(new MemoryStream(file));
        if (pe.PEHeaders.CoffHeader.Machine != Machine.Amd64)
            throw new NotSupportedException("The raw RM ABI requires Windows x64.");

        var functions = new HashSet<int>();
        var directory = pe.PEHeaders.PEHeader!.ExceptionTableDirectory;
        byte[] unwind = pe.GetSectionData(directory.RelativeVirtualAddress).GetContent(0, directory.Size).ToArray();
        for (int i = 0; i + 12 <= unwind.Length; i += 12)
            functions.Add(BinaryPrimitives.ReadInt32LittleEndian(unwind.AsSpan(i)));

        int? common = null;
        foreach (var sec in pe.PEHeaders.SectionHeaders)
        {
            if ((sec.SectionCharacteristics & SectionCharacteristics.MemExecute) == 0)
                continue;

            int rawStart = Math.Max(0, sec.PointerToRawData);
            int rawLen = Math.Min(file.Length - rawStart, sec.SizeOfRawData);
            if (rawLen <= 32) continue;

            ReadOnlySpan<byte> code = file.AsSpan(rawStart, rawLen);
            int offset = 0;
            while (offset <= code.Length - MovEcxApiCall.Length - 4)
            {
                int hit = code[offset..].IndexOf(MovEcxApiCall);
                if (hit < 0) break;

                int callSiteInSec = offset + hit + 5; // points to 0xE8
                offset = callSiteInSec + 5;

                if (callSiteInSec < 32 || callSiteInSec + 5 > code.Length)
                    continue;

                ReadOnlySpan<byte> window = code.Slice(callSiteInSec - 32, 32);
                if (window.IndexOf(MovR8dPacketSize) < 0 || window.IndexOf(XorR9d) < 0)
                    continue;

                int siteRva = sec.VirtualAddress + callSiteInSec;
                int rel32 = BinaryPrimitives.ReadInt32LittleEndian(code.Slice(callSiteInSec + 1, 4));
                int target = checked(siteRva + 5 + rel32);
                if (!functions.Contains(target))
                    continue;

                if (common.HasValue && common.Value != target)
                    throw new NotSupportedException("Raw transport is not a unique x64 function entry.");
                common = target;
            }
        }

        if (!common.HasValue)
            throw new NotSupportedException("Could not locate raw RM transport call sites in nvapi64_impl.dll.");

        return new(common.Value, hash, SetAbiQualified: true,
            "Raw RM transport ABI resolved dynamically from PE call sites.");
    }
}
