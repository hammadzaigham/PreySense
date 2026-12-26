using System.Diagnostics;
using System.Reflection.PortableExecutable;
using System.Runtime.InteropServices;

using PreySense.GpuPower.Runtime;

namespace PreySense.GpuPower.Runtime.Windows;

public sealed record NativeGpuIdentity(string Bdf, string DriverBinding);

public sealed record PcfTelemetryReadout(
    bool Available,
    int? Bank0Status,
    int? Bank5Status,
    int? Bank3Status,
    PcfBank0Summary? Bank0,
    PcfBank3Summary? Bank3,
    uint? Bank5OverrideMw,
    string Details = "",
    uint? Bank6OverrideMw = null,
    uint? Bank7OverrideMw = null,
    PcfBank0Summary? UnoverriddenBank0 = null,
    int? InitializationStatus = null);

public sealed record PcfWriteReport(
    uint? RequestedMw,
    bool IsClear,
    bool AcquiredPrivateReference,
    int ReferencesBefore,
    int ReferencesAfterAcquire,
    int ReferencesAfterRelease,
    int? AcquireStatus,
    int? ReleaseStatus,
    int PcfSetStatus,
    int PostSetBank5GetStatus,
    int PostSetBank0GetStatus,
    uint ObservedBank5OverrideMw,
    uint ObservedBank0RuntimeMw,
    uint ObservedBank0TotalMw,
    uint ObservedBank0DefaultMw,
    uint ObservedBank0MinMw,
    uint ObservedBank0TargetMw,
    string Bank5BeforeHex,
    string Bank5RequestHex,
    string Bank5AfterHex,
    string Bank0BeforeHex,
    string Bank0AfterHex);

public sealed record PcfSleepSafeWriteReport(
    uint? RequestedMw,
    bool IsClear,
    bool AcquiredPrivateReference,
    int? AcquireStatus,
    int PcfSetStatus,
    string Bank5RequestHex);

// Original transport implementation of the independently verified native ABI.
internal sealed class WindowsRawRmSession : IDisposable, IRawRmDispatcher
{
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate IntPtr QueryInterface(uint id);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate int Init();
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate int Enumerate(IntPtr handles, out uint count);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate int GetBus(IntPtr gpu, out uint bus);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate int Transport(uint api, IntPtr packet,
        uint bytes, uint arg4, uint arg5, uint arg6, uint arg7);

    private sealed record CachedImplMetadata(
        IntPtr BaseAddress,
        RawRmContract? Contract,
        bool PcfResolved,
        int GateRva,
        int AcquireRva,
        int RefsRva);

    private static readonly object NvApiInitGate = new();
    private static IntPtr _sharedLibrary;
    private static QueryInterface? _sharedQuery;
    private static bool _sharedInitialized;
    private static CachedImplMetadata? _cachedImpl;

    private readonly object sync = new();
    public bool IsDisposed { get; private set; }
    private QueryInterface? query;
    private IntPtr implBase;
    private int _pcfGateRva;
    private int _pcfAcquireRva;
    private int _pcfRefsRva;
    private bool _pcfResolved;
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate byte PcfGate(int mode);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate int PcfReference(int mode);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate int PcfGet(IntPtr packet);
    [UnmanagedFunctionPointer(CallingConvention.Cdecl)] private delegate int PcfSet(IntPtr packet);
    private bool initialized;
    private Transport? dispatch;
    private uint gpu;
    private RawRmChannel? channel;
    public RawRmContract? Contract { get; private set; }
    internal bool HasPcfSetInterface => !IsDisposed && _pcfResolved && query?.Invoke(0xB78734AB) is { } pointer &&
        pointer != IntPtr.Zero;

    public WindowsRawRmSession(NativeGpuIdentity adapter)
    {
        try
        {
            QueryInterface qi;
            lock (NvApiInitGate)
            {
                if (_sharedLibrary == IntPtr.Zero)
                    _sharedLibrary = NativeLibrary.Load(Path.Combine(Environment.SystemDirectory, "nvapi64.dll"));
                if (_sharedQuery is null)
                    _sharedQuery = Marshal.GetDelegateForFunctionPointer<QueryInterface>(
                        NativeLibrary.GetExport(_sharedLibrary, "nvapi_QueryInterface"));
                qi = _sharedQuery;
                if (!_sharedInitialized)
                {
                    IntPtr initPtr = qi(0x0150E828);
                    if (initPtr == IntPtr.Zero) throw new NotSupportedException("NVAPI interface 0x0150E828 is unavailable.");
                    var init = Marshal.GetDelegateForFunctionPointer<Init>(initPtr);
                    int status = init();
                    if (status != 0) throw new IOException($"NVAPI initialization returned {status}.");
                    _sharedInitialized = true;
                }
            }
            query = qi;
            T Resolve<T>(uint id) where T : Delegate
            {
                IntPtr pointer = qi(id);
                if (pointer == IntPtr.Zero) throw new NotSupportedException($"NVAPI interface 0x{id:X8} is unavailable.");
                return Marshal.GetDelegateForFunctionPointer<T>(pointer);
            }
            initialized = true;
            var enumerate = Resolve<Enumerate>(0xE5AC921F);
            var busId = Resolve<GetBus>(0x1BE0B8E5);
            IntPtr handles = Marshal.AllocHGlobal(IntPtr.Size * 64);
            IntPtr selected;
            try
            {
                for (int i = 0; i < 64; i++)
                    Marshal.WriteIntPtr(handles, i * IntPtr.Size, IntPtr.Zero);
                int rc = enumerate(handles, out uint count);
                // This first qualified adapter requires an unambiguous single NVIDIA device.
                // Multi-GPU mapping needs a complete domain/function native identity contract.
                if (rc != 0)
                    throw new IOException($"NVAPI physical GPU enumeration returned {rc}.");
                if (count == 0 || count > 64)
                    throw new NotSupportedException($"Raw RM found no NVIDIA physical GPUs (count={count}).");
                string[] fields = adapter.Bdf.Split(':');
                if (fields.Length != 3 || !uint.TryParse(fields[1], System.Globalization.NumberStyles.HexNumber, null, out uint bus))
                    throw new IOException($"Invalid PCI BDF '{adapter.Bdf}' for Raw RM handle binding.");
                selected = IntPtr.Zero;
                int matched = 0;
                for (int i = 0; i < (int)count; i++)
                {
                    IntPtr candidate = Marshal.ReadIntPtr(handles, i * IntPtr.Size);
                    if (candidate != IntPtr.Zero && busId(candidate, out uint observedBus) == 0 && observedBus == bus)
                    {
                        selected = candidate;
                        matched++;
                    }
                }
                if (matched != 1 || selected == IntPtr.Zero)
                    throw new IOException($"Raw RM could not uniquely bind PCI bus 0x{bus:X} (matched {matched} of {count} handles).");
                long value = selected.ToInt64();
                if (value <= 0 || value > uint.MaxValue)
                    throw new NotSupportedException("GPU handle cannot be represented by this RM envelope.");
                gpu = (uint)value;
            }
            finally { Marshal.FreeHGlobal(handles); }

            CachedImplMetadata metadata = GetOrResolveImplMetadata();
            implBase = metadata.BaseAddress;
            _pcfResolved = metadata.PcfResolved;
            _pcfGateRva = metadata.GateRva;
            _pcfAcquireRva = metadata.AcquireRva;
            _pcfRefsRva = metadata.RefsRva;
            Contract = metadata.Contract;
            if (Contract is { } contract)
            {
                dispatch = Marshal.GetDelegateForFunctionPointer<Transport>(implBase + contract.TransportRva);
                channel = new RawRmChannel(this, gpu);
            }
        }
        catch { Dispose(); throw; }
    }

    public PcfWriteReport SetPcfBank5RuntimeOverride(uint targetMw, bool explicitlyAuthorized,
        uint? expectedExistingOverrideMw = 0)
    {
        lock (sync)
            return ExecutePcfBank5WriteCore(targetMw, isClear: false, explicitlyAuthorized, expectedExistingOverrideMw);
    }

    public PcfWriteReport ClearPcfBank5RuntimeOverride(bool explicitlyAuthorized,
        uint? expectedExistingOverrideMw = null)
    {
        lock (sync)
            return ExecutePcfBank5WriteCore(null, isClear: true, explicitlyAuthorized, expectedExistingOverrideMw);
    }

    public static PcfSleepSafeWriteReport SetPcfBank5RuntimeOverrideSleepSafe(uint targetMw, bool explicitlyAuthorized) =>
        ExecutePcfBank5SleepSafeWriteStatic(targetMw, isClear: false, explicitlyAuthorized);

    public static PcfSleepSafeWriteReport ClearPcfBank5RuntimeOverrideSleepSafe(bool explicitlyAuthorized) =>
        ExecutePcfBank5SleepSafeWriteStatic(null, isClear: true, explicitlyAuthorized);

    public PcfTelemetryReadout TryReadPcfTelemetrySummary()
    {
        lock (sync)
        {
            if (IsDisposed || query == null || implBase == IntPtr.Zero)
                return new(false, null, null, null, null, null, null, "Raw RM session is disposed.");
            if (!_pcfResolved)
                return new(false, null, null, null, null, null, null, "PCF entry points could not be resolved in nvapi64_impl.dll.");

            try
            {
                var gate = Marshal.GetDelegateForFunctionPointer<PcfGate>(implBase + _pcfGateRva);
                var acquire = Marshal.GetDelegateForFunctionPointer<PcfReference>(implBase + _pcfAcquireRva);
                IntPtr getEntry = query(0x93456591);
                if (getEntry == IntPtr.Zero)
                    return new(false, null, null, null, null, null, null, "PCF V2 GET (0x93456591) is unavailable.");
                var get = Marshal.GetDelegateForFunctionPointer<PcfGet>(getEntry);

                if (gate(1) == 0)
                {
                    int rc = acquire(1);
                    if (rc != 0 || gate(1) == 0)
                        return new(false, null, null, null, null, null, null,
                            $"Private PCF GET initialization failed (rc={rc}).", InitializationStatus: rc);
                }

                byte[] buffer = new byte[RuntimePcfPacket.V2Bytes];
                IntPtr memory = Marshal.AllocHGlobal(RuntimePcfPacket.V2Bytes);
                try
                {
                    int rc0 = InvokePcfV2Into(get, memory, RuntimePcfPacket.V2Bank0Type, buffer);
                    var sum0 = rc0 == 0 ? RuntimePcfPacket.ReadBank0Summary(buffer) : null;

                    int rc5 = InvokePcfV2Into(get, memory, RuntimePcfPacket.V2Bank5Type, buffer);
                    uint? b5Override = rc5 == 0 ? RuntimePcfPacket.ReadBank5RuntimeOverrideMw(buffer) : null;

                    int rc3 = InvokePcfV2Into(get, memory, RuntimePcfPacket.V2Bank3Type, buffer);
                    var sum3 = rc3 == 0 ? RuntimePcfPacket.ReadBank3Summary(buffer) : null;

                    int rc6 = InvokePcfV2Into(get, memory, RuntimePcfPacket.V2Bank6Type, buffer);
                    uint? b6Override = rc6 == 0 ? RuntimePcfPacket.ReadBank6RuntimeOverrideMw(buffer) : null;

                    int rc7 = InvokePcfV2Into(get, memory, RuntimePcfPacket.V2Bank7Type, buffer);
                    uint? b7Override = rc7 == 0 ? RuntimePcfPacket.ReadBank7RuntimeOverrideMw(buffer) : null;

                    int rc8 = InvokePcfV2Into(get, memory, RuntimePcfPacket.V2UnoverriddenBank0Type, buffer);
                    var unoverridden0 = rc8 == 0 ? RuntimePcfPacket.ReadUnoverriddenBank0Summary(buffer) : null;

                    bool anyValid = sum0 != null || sum3 != null || b5Override != null;
                    return new(
                        anyValid,
                        rc0,
                        rc5,
                        rc3,
                        sum0,
                        sum3,
                        b5Override,
                        $"PCF V2 GET statuses: Bank0={rc0}, Bank5={rc5}, Bank3={rc3}, Bank6={rc6}, Bank7={rc7}, Unoverridden={rc8}.",
                        b6Override,
                        b7Override,
                        unoverridden0);
                }
                finally
                {
                    Marshal.FreeHGlobal(memory);
                }
            }
            catch (Exception ex) when (ex is not OutOfMemoryException)
            {
                return new(false, null, null, null, null, null, null, $"PCF V2 GET failed: {ex.GetType().Name} (0x{ex.HResult:X8}).");
            }
        }
    }

    private PcfWriteReport ExecutePcfBank5WriteCore(uint? targetMw, bool isClear, bool explicitlyAuthorized,
        uint? expectedExistingOverrideMw)
    {
        if (!explicitlyAuthorized)
            throw new InvalidOperationException("PCF Bank 5 write is not authorized.");
        if (query == null || implBase == IntPtr.Zero)
            throw new ObjectDisposedException(nameof(WindowsRawRmSession));
        if (!_pcfResolved)
            throw new NotSupportedException("PCF entry points could not be resolved in nvapi64_impl.dll.");
        var gate = Marshal.GetDelegateForFunctionPointer<PcfGate>(implBase + _pcfGateRva);
        var acquire = Marshal.GetDelegateForFunctionPointer<PcfReference>(implBase + _pcfAcquireRva);
        IntPtr getEntry = query(0x93456591);
        IntPtr setEntry = query(0xB78734AB);
        if (getEntry == IntPtr.Zero || setEntry == IntPtr.Zero)
            throw new NotSupportedException("PCF GET or SET NVAPI interface is unavailable.");
        var get = Marshal.GetDelegateForFunctionPointer<PcfGet>(getEntry);
        var set = Marshal.GetDelegateForFunctionPointer<PcfSet>(setEntry);

        bool acquired = false;
        int refsBefore = Marshal.ReadInt32(implBase + _pcfRefsRva);
        int? acquireStatus = null;
        int refsAfterAcquire = refsBefore;
        int refsAfterRelease = refsBefore;
        byte[]? b5Before = null, b5After = null, b0Before = null, b0After = null, request = null;
        int setStatus = 0, get5AfterRc = 0, get0AfterRc = 0;
        uint observedB5 = 0;
        (uint Total, uint Default, uint Min, uint Target, uint RuntimeOverride) sum0 = default;
        if (gate(1) == 0)
        {
            int rc = acquire(1);
            acquireStatus = rc;
            refsAfterAcquire = Marshal.ReadInt32(implBase + _pcfRefsRva);
            acquired = rc == 0 && gate(1) != 0;
            if (!acquired)
                throw new IOException($"Private PCF initialization returned {rc}.");
        }
        if (gate(1) == 0) throw new IOException("PCF gate remained closed.");

        b5Before = InvokePcfV2Buffer(ptr => get(ptr), RuntimePcfPacket.BuildV2GetRequest(RuntimePcfPacket.V2Bank5Type), out int get5BeforeRc);
        b0Before = InvokePcfV2Buffer(ptr => get(ptr), RuntimePcfPacket.BuildV2GetRequest(RuntimePcfPacket.V2Bank0Type), out int get0BeforeRc);
        if (get5BeforeRc != 0)
            throw new IOException($"Baseline PCF Bank 5 GET failed: status={get5BeforeRc}.");

        request = isClear
            ? RuntimePcfPacket.PrepareBank5RuntimeClear(b5Before, expectedExistingOverrideMw)
            : RuntimePcfPacket.PrepareBank5RuntimeOverride(b5Before, targetMw!.Value, expectedExistingOverrideMw);

        _ = InvokePcfV2Buffer(ptr => set(ptr), request, out setStatus);
        b5After = InvokePcfV2Buffer(ptr => get(ptr), RuntimePcfPacket.BuildV2GetRequest(RuntimePcfPacket.V2Bank5Type), out get5AfterRc);
        b0After = InvokePcfV2Buffer(ptr => get(ptr), RuntimePcfPacket.BuildV2GetRequest(RuntimePcfPacket.V2Bank0Type), out get0AfterRc);

        observedB5 = get5AfterRc == 0
            ? (RuntimePcfPacket.ReadBank5RuntimeOverrideMw(b5After) ?? uint.MaxValue)
            : uint.MaxValue;
        sum0 = get0AfterRc == 0 && b0After.Length >= RuntimePcfPacket.V2Bytes && b0After[RuntimePcfPacket.V2HeaderBytes] == 1
            ? RuntimePcfPacket.ReadControllerSummary(b0After, 0)
            : default;

        var report = new PcfWriteReport(
            targetMw,
            isClear,
            acquired,
            refsBefore,
            refsAfterAcquire,
            refsAfterRelease,
            acquireStatus,
            null,
            setStatus,
            get5AfterRc,
            get0AfterRc,
            observedB5,
            sum0.RuntimeOverride,
            sum0.Total,
            sum0.Default,
            sum0.Min,
            sum0.Target,
            Convert.ToHexString(b5Before),
            Convert.ToHexString(request),
            Convert.ToHexString(b5After),
            Convert.ToHexString(b0Before),
            Convert.ToHexString(b0After));

        if (setStatus != 0)
            throw WithReport(new IOException($"PCF V2 SET returned status {setStatus}."), report);
        if (get5AfterRc != 0)
            throw WithReport(new IOException($"Post-SET PCF Bank 5 GET failed: status={get5AfterRc}."), report);
        uint expectedAfter = isClear ? 0u : targetMw!.Value;
        try
        {
            RuntimePcfPacket.VerifyBank5Mutation(b5Before, b5After, expectedAfter);
        }
        catch (Exception ex) when (ex is not OutOfMemoryException)
        {
            throw WithReport(ex, report);
        }
        return report;
    }

    private static PcfSleepSafeWriteReport ExecutePcfBank5SleepSafeWriteStatic(uint? targetMw, bool isClear, bool explicitlyAuthorized)
    {
        if (!explicitlyAuthorized)
            throw new InvalidOperationException("PCF Bank 5 write is not authorized.");

        QueryInterface qi;
        CachedImplMetadata metadata;
        lock (NvApiInitGate)
        {
            if (!_sharedInitialized || _sharedQuery is null || _cachedImpl is null)
                throw new InvalidOperationException("Sleep-safe PCF write requires prior D0 session qualification.");
            qi = _sharedQuery;
            metadata = _cachedImpl;
        }

        if (!metadata.PcfResolved)
            throw new NotSupportedException("PCF entry points could not be resolved in nvapi64_impl.dll.");
        var gate = Marshal.GetDelegateForFunctionPointer<PcfGate>(metadata.BaseAddress + metadata.GateRva);
        var acquire = Marshal.GetDelegateForFunctionPointer<PcfReference>(metadata.BaseAddress + metadata.AcquireRva);
        IntPtr setEntry = qi(0xB78734AB);
        if (setEntry == IntPtr.Zero)
            throw new NotSupportedException("PCF SET NVAPI interface is unavailable.");
        var set = Marshal.GetDelegateForFunctionPointer<PcfSet>(setEntry);

        bool acquired = false;
        int? acquireStatus = null;
        if (gate(1) == 0)
        {
            int rc = acquire(1);
            acquireStatus = rc;
            acquired = rc == 0 && gate(1) != 0;
            if (!acquired)
                throw new IOException($"Private PCF initialization returned {rc}.");
        }
        if (gate(1) == 0)
            throw new IOException("PCF gate remained closed.");

        byte[] request = isClear
            ? RuntimePcfPacket.PrepareSleepSafeBank5RuntimeClear()
            : RuntimePcfPacket.PrepareSleepSafeBank5RuntimeOverride(targetMw!.Value);

        byte[] output = new byte[request.Length];
        IntPtr memory = Marshal.AllocHGlobal(request.Length);
        int setStatus;
        try
        {
            Marshal.Copy(request, 0, memory, request.Length);
            setStatus = set(memory);
            Marshal.Copy(memory, output, 0, output.Length);
        }
        finally
        {
            Marshal.FreeHGlobal(memory);
        }

        var report = new PcfSleepSafeWriteReport(
            targetMw,
            isClear,
            acquired,
            acquireStatus,
            setStatus,
            Convert.ToHexString(request));

        if (setStatus != 0)
        {
            var ex = new IOException($"Sleep-safe PCF V2 SET returned status {setStatus}.");
            ex.Data["PcfSleepSafeWriteReport"] = report;
            throw ex;
        }
        return report;
    }

    private static Exception WithReport(Exception ex, PcfWriteReport report)
    {
        ex.Data["PcfWriteReport"] = report;
        return ex;
    }

    private static bool ResolvePcfEntryPoints(byte[] fileBytes, out int gateRva, out int acquireRva, out int refsRva)
    {
        gateRva = 0;
        acquireRva = 0;
        refsRva = 0;
        try
        {
            byte[] prefix = [0x48, 0x83, 0xEC, 0x28, 0x85, 0xC9, 0x74];
            byte?[] gatePat =
            [
                0x48, 0x83, 0xEC, 0x28, 0x85, 0xC9, 0x74, null,
                0x83, 0xE9, 0x01, 0x74, null, 0x83, 0xF9, 0x01,
                0x75, null, 0xF6, 0x05, null, null, null, null,
                0x02, 0x75, null, 0xB9, 0x02, 0x00, 0x00, 0x00,
                0xE8, null, null, null, null, 0x83, 0x3D, null,
                null, null, null, 0x01
            ];

            using var pe = new PEReader(new MemoryStream(fileBytes));
            int matchCount = 0;
            foreach (var sec in pe.PEHeaders.SectionHeaders)
            {
                if ((sec.SectionCharacteristics & SectionCharacteristics.MemExecute) == 0)
                    continue;

                int rawStart = Math.Max(0, sec.PointerToRawData);
                int rawLen = Math.Min(fileBytes.Length - rawStart, sec.SizeOfRawData);
                if (rawLen < gatePat.Length) continue;

                ReadOnlySpan<byte> code = fileBytes.AsSpan(rawStart, rawLen);
                int pos = 0;
                while (pos <= code.Length - gatePat.Length)
                {
                    int idx = code[pos..].IndexOf(prefix);
                    if (idx < 0) break;
                    int candidate = pos + idx;
                    pos = candidate + 1;
                    if (candidate + gatePat.Length > code.Length) break;

                    bool ok = true;
                    for (int j = prefix.Length; j < gatePat.Length; j++)
                    {
                        if (gatePat[j].HasValue && code[candidate + j] != gatePat[j]!.Value)
                        {
                            ok = false;
                            break;
                        }
                    }
                    if (!ok) continue;

                    matchCount++;
                    gateRva = sec.VirtualAddress + candidate;
                    acquireRva = gateRva + 37 + BitConverter.ToInt32(code.Slice(candidate + 33, 4));
                    refsRva = gateRva + 44 + BitConverter.ToInt32(code.Slice(candidate + 39, 4));
                }
            }
            return matchCount == 1;
        }
        catch (Exception ex) when (ex is not OutOfMemoryException)
        {
            return false;
        }
    }

    private static int InvokePcfV2Into(PcfGet get, IntPtr memory, byte selector, byte[] buffer)
    {
        Array.Clear(buffer);
        System.Buffers.Binary.BinaryPrimitives.WriteUInt32LittleEndian(buffer, 1);
        System.Buffers.Binary.BinaryPrimitives.WriteUInt32LittleEndian(buffer.AsSpan(4), RuntimePcfPacket.V2Version);
        buffer[RuntimePcfPacket.V2HeaderBytes] = 1;
        buffer[RuntimePcfPacket.V2HeaderBytes + 0x22] = selector;
        Marshal.Copy(buffer, 0, memory, buffer.Length);
        int rc = get(memory);
        Marshal.Copy(memory, buffer, 0, buffer.Length);
        return rc;
    }

    private static CachedImplMetadata GetOrResolveImplMetadata()
    {
        lock (NvApiInitGate)
        {
            IntPtr modBase = GetModuleHandle("nvapi64_impl.dll");
            if (modBase == IntPtr.Zero)
                modBase = GetModuleHandle("nvapi64.dll");
            if (modBase != IntPtr.Zero && _cachedImpl is { } cached && cached.BaseAddress == modBase)
                return cached;

            if (modBase == IntPtr.Zero)
                throw new NotSupportedException("Raw RM requires a loaded nvapi64_impl.dll or nvapi64.dll module.");

            using var process = Process.GetCurrentProcess();
            using var module = process.Modules.Cast<ProcessModule>().FirstOrDefault(m => m.BaseAddress == modBase);
            if (module is null)
                throw new NotSupportedException("Raw RM could not map the loaded nvapi64_impl.dll to its driver image.");
            byte[] implBytes = File.ReadAllBytes(module.FileName);
            bool pcfResolved = ResolvePcfEntryPoints(implBytes, out int gateRva, out int acquireRva, out int refsRva);
            // PCF has its own resolved entry points and packet validation. Legacy RM is telemetry only.
            RawRmContract? contract = null;
            try { contract = RawRmAbi.Qualify(implBytes); }
            catch (NotSupportedException) { }
            var resolved = new CachedImplMetadata(module.BaseAddress, contract, pcfResolved, gateRva, acquireRva, refsRva);
            _cachedImpl = resolved;
            return resolved;
        }
    }

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr GetModuleHandle(string lpModuleName);

    private byte[] InvokePcfV2Buffer(Func<IntPtr, int> fn, byte[] input, out int rc)
    {
        byte[] output = new byte[input.Length];
        IntPtr memory = Marshal.AllocHGlobal(input.Length);
        try
        {
            Marshal.Copy(input, 0, memory, input.Length);
            rc = fn(memory);
            Marshal.Copy(memory, output, 0, output.Length);
            return output;
        }
        finally
        {
            Marshal.FreeHGlobal(memory);
        }
    }

    public uint Read(byte selector) =>
        (channel ?? throw new NotSupportedException("The legacy RM query transport is unavailable.")).Read(selector);

    public int Dispatch(uint api, byte[] packet, uint bytes, uint arg4, uint arg5, uint arg6, uint arg7)
    {
        lock (sync) return DispatchCore(api, packet, bytes, arg4, arg5, arg6, arg7);
    }

    private int DispatchCore(uint api, byte[] packet, uint bytes, uint arg4, uint arg5, uint arg6, uint arg7)
    {
        if (dispatch == null || !initialized) throw new ObjectDisposedException(nameof(WindowsRawRmSession));
        if (api != RawRmPacket.Api || bytes != packet.Length || bytes != RawRmPacket.Size ||
            arg4 != 0 || arg5 != 1 || arg6 != 0 || arg7 != 0)
            throw new ArgumentException("Raw RM dispatcher arguments changed.");
        RawRmPacket.ValidateRequest(packet, gpu);
        IntPtr memory = Marshal.AllocHGlobal(packet.Length);
        try
        {
            Marshal.Copy(packet,0,memory,packet.Length);
            int rc = dispatch(api,memory,bytes,arg4,arg5,arg6,arg7);
            Marshal.Copy(memory,packet,0,packet.Length);
            return rc;
        }
        finally { Marshal.FreeHGlobal(memory); }
    }

    public void Dispose()
    {
        lock (sync)
        {
            if (IsDisposed) return;
            channel = null;
            dispatch = null;
            query = null;
            initialized = false;
            implBase = IntPtr.Zero;
            IsDisposed = true;
        }
    }
}
