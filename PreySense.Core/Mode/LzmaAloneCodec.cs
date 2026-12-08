using System.Buffers.Binary;

namespace PreySense.Mode;

/// <summary>
/// Self-contained LZMA-Alone (FORMAT_ALONE: 13-byte header + range-coded stream) codec
/// for Intel DTT/EPO configuration segments, with no external dependencies.
/// </summary>
internal static class LzmaAloneCodec
{
    private const int NumBitModelTotalBits = 11;
    private const uint BitModelTotal = 1u << NumBitModelTotalBits;
    private const int NumMoveBits = 5;
    private const uint TopValue = 1u << 24;
    private const uint ProbInit = BitModelTotal >> 1;

    private const int NumStates = 12;
    private const int NumPosStatesMax = 16;
    private const int LenToPosStates = 4;
    private const int MatchMinLen = 2;
    private const int AlignBits = 4;
    private const int EndPosModelIndex = 14;
    private const int NumFullDistances = 1 << (EndPosModelIndex >> 1);

    public static byte[] Decompress(ReadOnlySpan<byte> compressed)
    {
        if (compressed.Length < 13)
            throw new InvalidDataException("LZMA-Alone payload is shorter than the 13-byte header.");

        byte props = compressed[0];
        if (props >= 9 * 5 * 5)
            throw new InvalidDataException($"Invalid LZMA properties byte: 0x{props:X2}.");

        int lc = props % 9;
        int remainder = props / 9;
        int lp = remainder % 5;
        int pb = remainder / 5;

        uint dictSize = BinaryPrimitives.ReadUInt32LittleEndian(compressed.Slice(1, 4));
        if (dictSize < 4096)
            dictSize = 4096;

        const int maxOutputSize = 16 * 1024 * 1024;
        long outSize = BinaryPrimitives.ReadInt64LittleEndian(compressed.Slice(5, 8));
        bool unknownSize = outSize == -1;
        if (outSize < -1 || outSize > maxOutputSize)
            throw new InvalidDataException($"Unsupported LZMA-Alone uncompressed size: {outSize}.");

        if (outSize == 0)
            return [];

        var output = new byte[unknownSize ? 4096 : (int)outSize];
        var rc = new RangeDecoder(compressed.Slice(13), requireInput: unknownSize);

        ushort[] isMatch = InitProbs(NumStates * NumPosStatesMax);
        ushort[] isRep = InitProbs(NumStates);
        ushort[] isRepG0 = InitProbs(NumStates);
        ushort[] isRepG1 = InitProbs(NumStates);
        ushort[] isRepG2 = InitProbs(NumStates);
        ushort[] isRep0Long = InitProbs(NumStates * NumPosStatesMax);

        var posSlotDecoders = new BitTreeDecoder[LenToPosStates];
        for (int i = 0; i < LenToPosStates; i++)
            posSlotDecoders[i] = new BitTreeDecoder(6);

        ushort[] posDecoders = InitProbs(NumFullDistances - EndPosModelIndex + 1);
        var alignDecoder = new BitTreeDecoder(AlignBits);
        var lenDecoder = new LenDecoder();
        var repLenDecoder = new LenDecoder();

        int literalSubCoders = 1 << (lc + lp);
        ushort[] literalProbs = InitProbs(literalSubCoders * 0x300);
        int lpMask = (1 << lp) - 1;
        int posMask = (1 << pb) - 1;

        uint rep0 = 0, rep1 = 0, rep2 = 0, rep3 = 0;
        int state = 0;
        int pos = 0;
        byte prevByte = 0;

        while (unknownSize || pos < output.Length)
        {
            int posState = pos & posMask;
            if (rc.DecodeBit(ref isMatch[(state << 4) + posState]) == 0)
            {
                int litOffset = (((pos & lpMask) << lc) + (prevByte >> (8 - lc))) * 0x300;
                if (unknownSize)
                    EnsureCapacity(ref output, pos + 1, maxOutputSize);
                if (state >= 7 && rep0 >= (uint)pos)
                    throw new InvalidDataException("LZMA-Alone literal back-reference out of range.");
                byte b = state < 7
                    ? DecodeLiteralNormal(ref rc, literalProbs, litOffset)
                    : DecodeLiteralMatched(ref rc, literalProbs, litOffset, output[pos - (int)rep0 - 1]);
                output[pos++] = b;
                prevByte = b;
                state = state < 4 ? 0 : state < 10 ? state - 3 : state - 6;
            }
            else
            {
                int len;
                if (rc.DecodeBit(ref isRep[state]) == 1)
                {
                    len = 0;
                    if (rc.DecodeBit(ref isRepG0[state]) == 0)
                    {
                        if (rc.DecodeBit(ref isRep0Long[(state << 4) + posState]) == 0)
                        {
                            state = state < 7 ? 9 : 11;
                            len = 1;
                        }
                    }
                    else
                    {
                        uint dist;
                        if (rc.DecodeBit(ref isRepG1[state]) == 0)
                        {
                            dist = rep1;
                        }
                        else
                        {
                            if (rc.DecodeBit(ref isRepG2[state]) == 0)
                            {
                                dist = rep2;
                            }
                            else
                            {
                                dist = rep3;
                                rep3 = rep2;
                            }
                            rep2 = rep1;
                        }
                        rep1 = rep0;
                        rep0 = dist;
                    }

                    if (len == 0)
                    {
                        len = repLenDecoder.Decode(ref rc, posState) + MatchMinLen;
                        state = state < 7 ? 8 : 11;
                    }
                }
                else
                {
                    rep3 = rep2;
                    rep2 = rep1;
                    rep1 = rep0;
                    len = MatchMinLen + lenDecoder.Decode(ref rc, posState);
                    state = state < 7 ? 7 : 10;

                    int posSlot = posSlotDecoders[len - MatchMinLen < LenToPosStates ? len - MatchMinLen : LenToPosStates - 1].Decode(ref rc);
                    if (posSlot >= 4)
                    {
                        int numDirectBits = (posSlot >> 1) - 1;
                        rep0 = (uint)((2 | (posSlot & 1)) << numDirectBits);
                        if (posSlot < EndPosModelIndex)
                        {
                            rep0 += BitTreeDecoder.ReverseDecode(posDecoders, (int)rep0 - posSlot - 1, ref rc, numDirectBits);
                        }
                        else
                        {
                            rep0 += rc.DecodeDirectBits(numDirectBits - AlignBits) << AlignBits;
                            rep0 += alignDecoder.ReverseDecode(ref rc);
                        }
                    }
                    else
                    {
                        rep0 = (uint)posSlot;
                    }
                }

                // LZMA-Alone streams with an unknown uncompressed size must end
                // with the reserved distance marker, not a normal dictionary copy.
                if (rep0 == uint.MaxValue && unknownSize && len == MatchMinLen)
                    return output.AsSpan(0, pos).ToArray();

                if (rep0 >= (uint)pos || rep0 >= dictSize)
                    throw new InvalidDataException($"LZMA-Alone back-reference out of range: rep0={rep0}, pos={pos}.");

                if (unknownSize)
                    EnsureCapacity(ref output, pos + len, maxOutputSize);

                for (int i = 0; i < len && pos < output.Length; i++)
                {
                    byte b = output[pos - (int)rep0 - 1];
                    output[pos++] = b;
                    prevByte = b;
                }
            }
        }

        return output;
    }

    private static void EnsureCapacity(ref byte[] output, int required, int maximum)
    {
        if (required > maximum)
            throw new InvalidDataException("LZMA-Alone uncompressed data exceeds the configured size limit.");
        if (required > output.Length)
            Array.Resize(ref output, Math.Min(maximum, Math.Max(required, output.Length * 2)));
    }

    public static byte[] Compress(ReadOnlySpan<byte> uncompressed)
    {
        // Standard LZMA-Alone defaults: lc=3, lp=0, pb=2 -> props = 0x5D, dictSize = 8 MiB
        const int lc = 3;
        const int pb = 2;
        const byte propsByte = (pb * 5 + 0) * 9 + lc; // 0x5D
        const uint dictSize = 8 * 1024 * 1024;

        using var ms = new MemoryStream(uncompressed.Length + 64);
        Span<byte> header = stackalloc byte[13];
        header[0] = propsByte;
        BinaryPrimitives.WriteUInt32LittleEndian(header.Slice(1, 4), dictSize);
        BinaryPrimitives.WriteInt64LittleEndian(header.Slice(5, 8), uncompressed.Length);
        ms.Write(header);

        var rc = new RangeEncoder(ms);
        ushort[] isMatch = InitProbs(NumStates * NumPosStatesMax);
        ushort[] literalProbs = InitProbs((1 << lc) * 0x300);

        int state = 0;
        byte prevByte = 0;
        for (int pos = 0; pos < uncompressed.Length; pos++)
        {
            int posState = pos & 3;
            rc.EncodeBit(ref isMatch[(state << 4) + posState], 0);
            int litOffset = (prevByte >> (8 - lc)) * 0x300;
            byte b = uncompressed[pos];
            EncodeLiteral(ref rc, literalProbs, litOffset, b);
            prevByte = b;
            state = state < 4 ? 0 : state < 10 ? state - 3 : state - 6;
        }

        rc.FlushData();
        return ms.ToArray();
    }

    private static ushort[] InitProbs(int count)
    {
        var arr = new ushort[count];
        Array.Fill(arr, (ushort)ProbInit);
        return arr;
    }

    private static byte DecodeLiteralNormal(ref RangeDecoder rc, ushort[] probs, int offset)
    {
        int symbol = 1;
        do
        {
            symbol = (symbol << 1) | rc.DecodeBit(ref probs[offset + symbol]);
        }
        while (symbol < 0x100);
        return (byte)symbol;
    }

    private static byte DecodeLiteralMatched(ref RangeDecoder rc, ushort[] probs, int offset, byte matchByte)
    {
        int symbol = 1;
        int match = matchByte;
        do
        {
            int matchBit = (match >> 7) & 1;
            match <<= 1;
            int bit = rc.DecodeBit(ref probs[offset + ((1 + matchBit) << 8) + symbol]);
            symbol = (symbol << 1) | bit;
            if (matchBit != bit)
            {
                while (symbol < 0x100)
                    symbol = (symbol << 1) | rc.DecodeBit(ref probs[offset + symbol]);
                break;
            }
        }
        while (symbol < 0x100);
        return (byte)symbol;
    }

    private static void EncodeLiteral(ref RangeEncoder rc, ushort[] probs, int offset, byte value)
    {
        int symbol = 1;
        for (int i = 7; i >= 0; i--)
        {
            int bit = (value >> i) & 1;
            rc.EncodeBit(ref probs[offset + symbol], bit);
            symbol = (symbol << 1) | bit;
        }
    }

    private ref struct RangeDecoder
    {
        private readonly ReadOnlySpan<byte> _data;
        private readonly bool _requireInput;
        private int _pos;
        private uint _range;
        private uint _code;

        public RangeDecoder(ReadOnlySpan<byte> data, bool requireInput)
        {
            _data = data;
            _requireInput = requireInput;
            _pos = 0;
            _range = 0xFFFFFFFFu;
            _code = 0;
            for (int i = 0; i < 5; i++)
                _code = (_code << 8) | ReadByte();
        }

        private byte ReadByte()
        {
            if (_pos < _data.Length)
                return _data[_pos++];
            if (_requireInput)
                throw new InvalidDataException("Truncated LZMA-Alone stream before end marker.");
            return 0;
        }

        public int DecodeBit(ref ushort prob)
        {
            uint bound = (_range >> NumBitModelTotalBits) * prob;
            int bit;
            if (_code < bound)
            {
                _range = bound;
                prob = (ushort)(prob + ((BitModelTotal - prob) >> NumMoveBits));
                bit = 0;
            }
            else
            {
                _range -= bound;
                _code -= bound;
                prob = (ushort)(prob - (prob >> NumMoveBits));
                bit = 1;
            }

            if (_range < TopValue)
            {
                _range <<= 8;
                _code = (_code << 8) | ReadByte();
            }

            return bit;
        }

        public uint DecodeDirectBits(int numTotalBits)
        {
            uint result = 0;
            for (int i = numTotalBits; i > 0; i--)
            {
                _range >>= 1;
                uint t = (_code - _range) >> 31;
                _code -= _range & (t - 1);
                result = (result << 1) | (1 - t);
                if (_range < TopValue)
                {
                    _range <<= 8;
                    _code = (_code << 8) | ReadByte();
                }
            }
            return result;
        }
    }

    private struct RangeEncoder
    {
        private readonly Stream _stream;
        private ulong _low;
        private uint _range;
        private uint _cacheSize;
        private byte _cache;

        public RangeEncoder(Stream stream)
        {
            _stream = stream;
            _low = 0;
            _range = 0xFFFFFFFFu;
            _cacheSize = 1;
            _cache = 0;
        }

        public void EncodeBit(ref ushort prob, int bit)
        {
            uint newBound = (_range >> NumBitModelTotalBits) * prob;
            if (bit == 0)
            {
                _range = newBound;
                prob = (ushort)(prob + ((BitModelTotal - prob) >> NumMoveBits));
            }
            else
            {
                _low += newBound;
                _range -= newBound;
                prob = (ushort)(prob - (prob >> NumMoveBits));
            }

            if (_range < TopValue)
            {
                _range <<= 8;
                ShiftLow();
            }
        }

        public void FlushData()
        {
            for (int i = 0; i < 5; i++)
                ShiftLow();
        }

        private void ShiftLow()
        {
            uint lowHi = (uint)(_low >> 32);
            if (lowHi != 0 || _low < 0xFF000000UL)
            {
                byte temp = _cache;
                do
                {
                    _stream.WriteByte((byte)(temp + lowHi));
                    temp = 0xFF;
                }
                while (--_cacheSize != 0);
                _cache = (byte)(((uint)_low) >> 24);
            }
            _cacheSize++;
            _low = ((uint)_low) << 8;
        }
    }

    private sealed class BitTreeDecoder(int numBits)
    {
        private readonly ushort[] _probs = InitProbs(1 << numBits);

        public int Decode(ref RangeDecoder rc)
        {
            int m = 1;
            for (int i = numBits; i > 0; i--)
                m = (m << 1) + rc.DecodeBit(ref _probs[m]);
            return m - (1 << numBits);
        }

        public uint ReverseDecode(ref RangeDecoder rc) =>
            ReverseDecode(_probs, 0, ref rc, numBits);

        public static uint ReverseDecode(ushort[] probs, int startIndex, ref RangeDecoder rc, int numBits)
        {
            int m = 1;
            uint symbol = 0;
            for (int bitIndex = 0; bitIndex < numBits; bitIndex++)
            {
                int bit = rc.DecodeBit(ref probs[startIndex + m]);
                m = (m << 1) + bit;
                symbol |= (uint)bit << bitIndex;
            }
            return symbol;
        }
    }

    private sealed class LenDecoder
    {
        private ushort _choice = (ushort)ProbInit;
        private ushort _choice2 = (ushort)ProbInit;
        private readonly BitTreeDecoder[] _lowCoders = CreateCoders(NumPosStatesMax, 3);
        private readonly BitTreeDecoder[] _midCoders = CreateCoders(NumPosStatesMax, 3);
        private readonly BitTreeDecoder _highCoder = new(8);

        private static BitTreeDecoder[] CreateCoders(int count, int bits)
        {
            var arr = new BitTreeDecoder[count];
            for (int i = 0; i < count; i++)
                arr[i] = new BitTreeDecoder(bits);
            return arr;
        }

        public int Decode(ref RangeDecoder rc, int posState)
        {
            if (rc.DecodeBit(ref _choice) == 0)
                return _lowCoders[posState].Decode(ref rc);
            int symbol = 8;
            if (rc.DecodeBit(ref _choice2) == 0)
                symbol += _midCoders[posState].Decode(ref rc);
            else
                symbol += 8 + _highCoder.Decode(ref rc);
            return symbol;
        }
    }
}
