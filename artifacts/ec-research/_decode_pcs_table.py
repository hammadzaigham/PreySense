from pathlib import Path

d = Path(__file__).with_name("ZBJ-KQ_EC_1.08.bin").read_bytes()

base = 0x9741
print("index  offset  bytes           interpret")
for i in range(12):
    off = base + i * 3
    b = d[off : off + 3]
    print(f"{i:2d}     {off:04X}    {b[0]:02X} {b[1]:02X} {b[2]:02X}")

print("\nraw neighborhood:", d[0x9730:0x9770].hex(" "))

# Jump-table packer slots at C:6C98.. (earlier)
# Correlate with 0x0761 index values written before WrPkgConfig
# Search for sequences that store known OpenBMC indices into 0x0761
print("\nStores of PECI index candidates into DPTR 0761 vicinity:")
for i in range(len(d) - 6):
    # MOV DPTR,#0761 / MOV A,#imm / MOVX
    if d[i : i + 3] == bytes([0x90, 0x07, 0x61]) and d[i + 3] == 0x74 and d[i + 5] == 0xF0:
        imm = d[i + 4]
        if 0x10 <= imm <= 0x40:
            print(f"  @{i:05X}: MOV DPTR,#0761; MOV A,#0x{imm:02X} ({imm})")

# Also MOV A,#imm then MOVX @DPTR when DPTR already 0761 — harder.
# Dump mailbox fields usage: 0761=index?, 0762=param?, 0763.. value
print("\nImmediate compares against 0761 (CJNE A,# / SUBB):")
# After MOVX A from 0761, SUBB A,#imm patterns
count = 0
for i in range(len(d) - 8):
    if d[i : i + 3] == bytes([0x90, 0x07, 0x61]) and d[i + 3] == 0xE0:
        # look ahead 12 bytes for 94 xx (SUBB A,#)
        window = d[i : i + 16]
        if 0x94 in window:
            print(f"  @{i:05X}: {window.hex(' ')}")
            count += 1
            if count >= 20:
                break

# Decode 0x9741 entries as (flags, index, param) hypotheses
print("\nHypothesis: byte0=PCS index, byte1=param_hi, byte2=param_lo OR byte0=cmd class")
for i in range(12):
    off = base + i * 3
    b0, b1, b2 = d[off], d[off + 1], d[off + 2]
    print(f"  idx{i}: pcs?={b0} (0x{b0:02X}) param?=0x{b1:02X}{b2:02X}")
