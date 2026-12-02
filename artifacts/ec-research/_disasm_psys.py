from pathlib import Path

d = Path(__file__).with_name("ZBJ-KQ_EC_1.08.bin").read_bytes()

OPS = {
    0x02: ("LJMP", 3),
    0x12: ("LCALL", 3),
    0x20: ("JB", 3),
    0x30: ("JNB", 3),
    0x40: ("JC", 2),
    0x50: ("JNC", 2),
    0x60: ("JZ", 2),
    0x70: ("JNZ", 2),
    0x80: ("SJMP", 2),
    0x90: ("MOV DPTR,#", 3),
    0xA2: ("MOV C,bit", 2),
    0xA3: ("INC DPTR", 1),
    0xB2: ("CPL bit", 2),
    0xB3: ("CPL C", 1),
    0xC0: ("PUSH", 2),
    0xC2: ("CLR bit", 2),
    0xC3: ("CLR C", 1),
    0xD0: ("POP", 2),
    0xD2: ("SETB bit", 2),
    0xD3: ("SETB C", 1),
    0xE0: ("MOVX A,@DPTR", 1),
    0xE4: ("CLR A", 1),
    0xE5: ("MOV A,direct", 2),
    0xF0: ("MOVX @DPTR,A", 1),
    0xF5: ("MOV direct,A", 2),
    0x74: ("MOV A,#", 2),
    0x75: ("MOV direct,#", 3),
    0x78: ("MOV R0,#", 2),
    0x79: ("MOV R1,#", 2),
    0x7A: ("MOV R2,#", 2),
    0x7B: ("MOV R3,#", 2),
    0x7C: ("MOV R4,#", 2),
    0x7D: ("MOV R5,#", 2),
    0x7E: ("MOV R6,#", 2),
    0x7F: ("MOV R7,#", 2),
    0x85: ("MOV direct,direct", 3),
    0x22: ("RET", 1),
    0x32: ("RETI", 1),
    0x00: ("NOP", 1),
    0x04: ("INC A", 1),
    0x14: ("DEC A", 1),
    0x05: ("INC direct", 2),
    0x15: ("DEC direct", 2),
    0x24: ("ADD A,#", 2),
    0x94: ("SUBB A,#", 2),
    0x54: ("ANL A,#", 2),
    0x44: ("ORL A,#", 2),
    0x64: ("XRL A,#", 2),
    0x55: ("ANL A,direct", 2),
    0x45: ("ORL A,direct", 2),
    0x65: ("XRL A,direct", 2),
    0x92: ("MOV bit,C", 2),
    0xB4: ("CJNE A,#imm,rel", 3),
    0xB5: ("CJNE A,direct,rel", 3),
    0xD5: ("DJNZ direct,rel", 3),
    0x13: ("RRC A", 1),
    0x03: ("RR A", 1),
    0x23: ("RL A", 1),
    0x33: ("RLC A", 1),
    0xC4: ("SWAP A", 1),
}


def bank_label(off: int) -> str:
    if off < 0x8000:
        return f"C:{off:04X}"
    bank = off // 0x8000
    names = {0: "C", 1: "B0", 2: "B1", 3: "B2", 4: "B3"}
    local = 0x8000 + (off % 0x8000)
    return f"{names.get(bank, '?')}:{local:04X} @{off:05X}"


def disasm(start: int, length: int = 80) -> str:
    i = start
    end = min(len(d), start + length)
    lines: list[str] = []
    while i < end:
        op = d[i]
        if 0xE8 <= op <= 0xEF:
            name, n = f"MOV A,R{op - 0xE8}", 1
        elif 0xF8 <= op <= 0xFF:
            name, n = f"MOV R{op - 0xF8},A", 1
        elif 0xA8 <= op <= 0xAF:
            name, n = f"MOV R{op - 0xA8},direct", 2
        elif 0x88 <= op <= 0x8F:
            name, n = f"MOV direct,R{op - 0x88}", 2
        elif op in OPS:
            name, n = OPS[op]
        else:
            name, n = f"DB {op:02X}", 1
        raw = d[i : i + n]
        note = ""
        if op == 0x90 and n == 3:
            note = f"  ; DPTR=0x{raw[1]:02X}{raw[2]:02X}"
        elif op in (0x02, 0x12) and n == 3:
            note = f"  ; ->0x{raw[1]:02X}{raw[2]:02X}"
        elif op == 0x75 and n == 3:
            note = f"  ; [{raw[1]:02X}]=#{raw[2]:02X}"
        elif op == 0x74 and n == 2:
            note = f"  ; A=#{raw[1]:02X}"
        elif name.startswith("MOV R") and n == 2 and "#" in name:
            note = f"  ; #{raw[1]:02X}"
        elif name.endswith(",direct") and n == 2:
            note = f"  ; dir=0x{raw[1]:02X}"
        lines.append(f"{bank_label(i):18} {raw.hex(' '):14} {name}{note}")
        i += n
    return "\n".join(lines)


sections = [
    ("EDEA endian/load helper", 0x1EDEA, 0x40),
    ("EE0E pack-to-PECI-buffer helper", 0x1EE0E, 0x60),
    ("B3 helpers E0BF/E0DD/E06B", 0x2606B, 0x90),
    ("ACTP switch head @25D20", 0x25D20, 0xA0),
    ("ACTP path writing 09xx @25FB8", 0x25FB0, 0x90),
    ("PECI buffer setup around 0210", 0x1E966, 0x80),
]

import sys

wanted = set(sys.argv[1:]) if len(sys.argv) > 1 else None
for title, start, length in sections:
    if wanted and not any(w.lower() in title.lower() for w in wanted):
        continue
    print(f"=== {title} ===")
    print(disasm(start, length))
    print()
