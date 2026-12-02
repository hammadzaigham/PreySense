from pathlib import Path
import importlib.util

src = Path(__file__).with_name("_disasm_psys.py").read_text().split("sections =")[0]
ns = {"__file__": str(Path(__file__).with_name("_disasm_psys.py"))}
exec(src, ns)
disasm = ns["disasm"]
d = ns["d"]

print("=== WrPkgConfig builder (B2:E760) ===")
print(disasm(0x1E760, 0xA0))
print()
print("=== Who writes 0762/0763/0764 (mailbox) before packers ===")
for addr in [0x0762, 0x0763, 0x0764, 0x0765, 0x0220, 0x0221]:
    pat = bytes([0x90, addr >> 8, addr & 0xFF])
    hits = [i for i in range(len(d) - 2) if d[i : i + 3] == pat]
    print(f"DPTR 0x{addr:04X}: {len(hits)} refs, sample {[hex(h) for h in hits if 0x1E000 <= h <= 0x1F000][:8]}")

# Find initialization of PECI service list / constants tables with 26,27,58,59
print("\n=== ROM tables containing 1A 1B (26/27) or 3A 3B (58/59) consecutive ===")
for a, b, label in [(0x1A, 0x1B, "PL1/PL2"), (0x3A, 0x3B, "PSYS1/2"), (0x39, 0x3A, "PSYS3/1"), (0x3B, 0x3C, "PSYS2/4")]:
    hits = [i for i in range(len(d) - 1) if d[i] == a and d[i + 1] == b]
    print(label, [hex(h) for h in hits[:20]], "count", len(hits))

# Search MOVC A,@A+DPTR tables that might hold indices
print("\n=== Dispatch table C:6C90 packer order (bank switch targets) ===")
# From earlier disassembly:
entries = [
    (0x6C98, 0xE819),
    (0x6C9E, 0xE832),
    (0x6CA4, 0xE845),
    (0x6CAA, 0xE966),
    (0x6CB0, 0xE932),  # PL1 0514
    (0x6CB6, 0xE94D),  # PL2 0516
    (0x6CBC, 0xE8B5),  # 08C2
    (0x6CC2, 0xE8D0),  # 08C4
    (0x6CC8, 0xE8EB),  # 08C6
    (0x6CCE, 0xE915),  # 05A4
]
for loc, target in entries:
    print(f"  C:{loc:04X} -> B2:{target:04X}")

# Who indexes into this table? Search LJMP/LCALL 6C98 etc and code that computes 6Cxx
print("\n=== Callers selecting packer by adding to base 6Cxx ===")
for i in range(0x0000, 0x8000 - 8):
    # MOV DPTR,#6C98 / ADD A / JMP @A+DPTR style — 8051 uses AJMP rarely
    if d[i : i + 3] == bytes([0x90, 0x6C, 0x98]):
        print(f"  MOV DPTR,#6C98 @{i:04X}")
    if d[i : i + 3] == bytes([0x90, 0x6C, 0xB0]):
        print(f"  MOV DPTR,#6CB0 @{i:04X}")

# Look for PECI index load into 3406 (mailbox index byte in builder)
print("\n=== disasm around setting 0763 as index candidate ===")
print(disasm(0x1E5E0, 0x50))
