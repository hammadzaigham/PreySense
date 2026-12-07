"""Observe OEM ENEK5130 lighting reports only. No device writes are issued.
Windows: elevated terminal, python -m pip install frida
python Trace-Ph1673Lighting.py [--pid PID ...]
"""
import argparse
import datetime
import json
import re
import subprocess
import sys
import threading
from pathlib import Path

import frida

AGENT = r"""
const paths = __PATHS__;
const labels = new Map(), handles = new Map();
const k = Process.getModuleByName('KernelBase.dll');
const n = Process.getModuleByName('ntdll.dll');
const open = new NativeFunction(k.getExportByName('CreateFileW'), 'pointer',
    ['pointer','uint32','uint32','pointer','uint32','uint32','pointer']);
const close = new NativeFunction(k.getExportByName('CloseHandle'), 'int', ['pointer']);
const query = new NativeFunction(n.getExportByName('NtQueryObject'), 'int',
    ['pointer','uint32','pointer','uint32','pointer']);
const invalid = ptr(-1);
function objectName(h) {
    try {
        const b = Memory.alloc(8192), size = Memory.alloc(4);
        if (query(h, 1, b, 8192, size) !== 0) return null;
        const len = b.readU16();
        if (!len || len > 8192) return null;
        return b.add(Process.pointerSize === 8 ? 8 : 4).readPointer()
            .readUtf16String(len / 2).toLowerCase();
    } catch (_) { return null; }
}
function collection(path) {
    const hit = paths.find(x => x.path.toLowerCase() === path.toLowerCase());
    return hit ? hit.label : null;
}
// Resolve existing service handles using the NT object name of each known interface.
// Open for metadata only, with no read/write access, and immediately close.
for (const x of paths) {
    const h = open(Memory.allocUtf16String(x.path), 0, 3, NULL, 3, 0, NULL);
    if (!h.equals(invalid)) {
        const name = objectName(h);
        if (name) labels.set(name, labels.has(name) && labels.get(name) !== x.label ? null : x.label);
        close(h);
    }
}
function target(h, resolve) {
    const key = h.toString();
    if (handles.has(key)) return handles.get(key);
    if (!resolve) return null;
    const name = objectName(h);
    const label = name && labels.get(name);
    if (label) handles.set(key, label);
    return label || null;
}
function bytes(p, len) {
    if (p.isNull() || len < 1 || len > 4096) return null;
    try { return Array.from(new Uint8Array(p.readByteArray(len)), b =>
        b.toString(16).padStart(2,'0')).join(' '); }
    catch (_) { return null; }
}
const hooked = new Set();
function hook(mod, name, callbacks) {
    try {
        const addr = mod.getExportByName(name);
        if (hooked.has(addr.toString())) return;
        Interceptor.attach(addr, callbacks);
        hooked.add(addr.toString());
    } catch (_) {}
}
function emit(api, label, len, data, ok, extra) {
    send({api, collection:label, length:len, bytes:data, success:ok, ...extra});
}
hook(k, 'CreateFileW', {
    onEnter(args) { try { this.label = collection(args[0].readUtf16String()); } catch (_) {} },
    onLeave(rv) { if (this.label && !rv.equals(invalid)) handles.set(rv.toString(), this.label); }
});
hook(k, 'CloseHandle', {
    onEnter(args) { this.key = args[0].toString(); },
    onLeave(rv) { if (rv.toInt32()) handles.delete(this.key); }
});
function hid(mod, api, read) {
    hook(mod, api, {
        onEnter(args) {
            this.label = target(args[0], true);
            if (!this.label) return;
            this.buffer = args[1]; this.length = args[2].toUInt32();
            if (!read) this.data = bytes(this.buffer, this.length);
        },
        onLeave(rv) {
            if (!this.label) return;
            const ok = (rv.toInt32() & 255) !== 0;
            emit(api, this.label, this.length,
                read ? (ok ? bytes(this.buffer, this.length) : null) : this.data, ok, {});
        }
    });
}
// Module observer also catches HID DLLs loaded after attachment.
const observer = Process.attachModuleObserver({onAdded(mod) {
    if (mod.name.toLowerCase() !== 'hid.dll') return;
    hid(mod, 'HidD_SetFeature', false);
    hid(mod, 'HidD_GetFeature', true);
    hid(mod, 'HidD_SetOutputReport', false);
}});
hook(k, 'WriteFile', {
    onEnter(args) {
        this.label = target(args[0], false);
        if (!this.label) return;
        this.length = args[2].toUInt32();
        this.data = bytes(args[1], this.length);
    },
    onLeave(rv) {
        if (this.label) emit('WriteFile', this.label, this.length, this.data, rv.toInt32() !== 0, {});
    }
});
hook(k, 'DeviceIoControl', {
    onEnter(args) {
        this.label = target(args[0], false);
        if (!this.label) return;
        this.code = args[1].toUInt32();
        // Only HID device-type IOCTLs, never generic unrelated input.
        if (![0x000b0191, 0x000b0192, 0x000b0195].includes(this.code)) { this.label = null; return; }
        this.length = args[3].toUInt32(); this.data = bytes(args[2], this.length);
        this.out = args[4]; this.outLength = args[5].toUInt32(); this.returned = args[6];
    },
    onLeave(rv) {
        if (!this.label) return;
        const ok = rv.toInt32() !== 0;
        let output = null;
        try { if (ok && !this.returned.isNull()) output = bytes(this.out, Math.min(this.outLength, this.returned.readU32())); } catch (_) {}
        emit('DeviceIoControl', this.label, this.length, this.data, ok, {code:'0x'+this.code.toString(16), output});
    }
});
send({status:'ready', resolvedCollections:Array.from(new Set(labels.values())).filter(Boolean), hooked:hooked.size});
"""

def interfaces():
    result = subprocess.run(
        ["pnputil", "/enum-interfaces", "/class", "{4d1e55b2-f16f-11cf-88cb-001111000030}"],
        capture_output=True, text=True, errors="replace", check=True)
    found = {}
    for line in result.stdout.splitlines():
        start = line.find("\\\\?\\")
        if start < 0:
            continue
        path = line[start:].strip()
        if "enek5130" not in path.lower():
            continue
        match = re.search(r"col0[1-4]", path, re.I)
        if match:
            found[path.lower()] = {"path": path, "label": match.group().upper()}
    return list(found.values())

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pid", type=int, action="append", help="Attach to explicit OEM lighting service PID; repeat as needed.")
    parser.add_argument("--output", default="PH16-73-ENEK5130-trace.jsonl")
    args = parser.parse_args()
    if sys.platform != "win32":
        parser.error("Windows is required.")
    paths = interfaces()
    if not paths:
        parser.error("No ENEK5130 HID interfaces found; do not proceed.")
    device = frida.get_local_device()
    processes = device.enumerate_processes()
    candidates = [p for p in processes if re.search(r"acer|predator|lighting|enek", p.name, re.I)]
    pids = args.pid or [p.pid for p in candidates]
    if not pids:
        parser.error("No OEM service candidates. Use --pid with the lighting service PID.")
    names = {p.pid: p.name for p in processes}
    sessions = []
    scripts = []
    mutex = threading.Lock()
    counts = [0]
    stage = ["baseline"]
    with Path(args.output).open("x", encoding="utf-8") as log:
        def record(pid, event):
            with mutex:
                log.write(json.dumps({"utc":datetime.datetime.now(datetime.timezone.utc).isoformat(),
                                      "pid":pid, "process":names.get(pid, ""), "stage":stage[0], **event}) + "\n")
                log.flush()
                if "collection" in event:
                    counts[0] += 1
                if "status" in event:
                    print(pid, event)
        def receive(pid, msg):
            if msg["type"] == "send":
                record(pid, msg["payload"])
            else:
                record(pid, {"status":"agent_error", "description":msg.get("description","unknown")})
        try:
            for pid in dict.fromkeys(pids):
                try:
                    session = device.attach(pid)
                    sessions.append(session)
                    script = session.create_script(AGENT.replace("__PATHS__", json.dumps(paths)))
                    script.on("message", lambda message, data, pid=pid: receive(pid, message))
                    script.load()
                    scripts.append(script)
                    print("Attached", pid, names.get(pid, ""))
                except Exception as exc:
                    print("Could not attach", pid, type(exc).__name__)
            if not scripts:
                raise RuntimeError("No processes attached; run elevated or specify the OEM service PID.")
            print("Only matched ENEK5130 collections are logged. No input reports or device paths are collected.")
            print("Enter a stage name BEFORE each OEM lighting change; enter done to finish.")
            while True:
                label = input("Stage (e.g. infinity-ring-red): ").strip()
                if label.lower() == "done":
                    break
                if label:
                    with mutex:
                        stage[0] = label
                    record(0, {"status":"marker"})
        finally:
            for session in sessions:
                try:
                    session.detach()
                except Exception:
                    pass
    print("Captured", counts[0], "matched calls in", args.output)
    if not counts[0]:
        print("No matching calls: report this, do not assume the device is unsupported. Try explicit service PID.")

if __name__ == "__main__":
    main()
