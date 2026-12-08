using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;

namespace PreySense.Gpu
{
    public enum DdsDisplayMode
    {
        Optimus = 0,
        Automatic = 1,
        NvidiaGpuOnly = 2
    }

    public enum DdsActiveMux
    {
        Unknown = 0,
        Optimus = 1, // iGPU driving display
        dGPU = 2     // NVIDIA GPU driving display directly
    }

    public record DdsStatus(
        bool IsSupported,
        bool IsAutomatic,
        DdsActiveMux ActiveMux,
        uint KmdResponse,
        uint SrType
    )
    {
        public bool HasKnownSelection => IsSupported && (IsAutomatic || ActiveMux is DdsActiveMux.Optimus or DdsActiveMux.dGPU);

        public bool Matches(DdsDisplayMode mode) => KmdResponse == 0 && ActiveMux != DdsActiveMux.Unknown && Selects(mode);

        public bool Selects(DdsDisplayMode mode) => IsSupported && mode switch
        {
            DdsDisplayMode.Automatic => IsAutomatic,
            DdsDisplayMode.Optimus => !IsAutomatic && ActiveMux == DdsActiveMux.Optimus,
            DdsDisplayMode.NvidiaGpuOnly => !IsAutomatic && ActiveMux == DdsActiveMux.dGPU,
            _ => false
        };
    }

    /// <summary>
    /// Native NVIDIA Advanced Optimus (Dynamic Display Switch / DDS) Service.
    /// Interfaces directly with nvcpl.dll (NvCplApi) exported by NVIDIA App / Control Panel
    /// to provide genuine, reboot-free 3-mode display switching.
    /// </summary>
    public sealed class NvidiaDdsService : IDisposable
    {
        private static readonly Lazy<NvidiaDdsService> _instance = new(() => new NvidiaDdsService());
        public static NvidiaDdsService Instance => _instance.Value;

        private const uint InfoTypeDdsStatus = 0x17;
        private const uint SettingIdDdsState = 0x332;
        private const uint SettingIdBlockingApps = 0x333;
        private const uint CommandCommit = 0x10000;

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
        private static extern IntPtr LoadLibraryW(string lpLibFileName);

        [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Ansi)]
        private static extern IntPtr GetProcAddress(IntPtr hModule, string lpProcName);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool FreeLibrary(IntPtr hModule);

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        private delegate int NvCplApiInitDelegate();

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        private delegate int NvCplApiCloseDelegate();

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        private delegate int NvCplApiGetInfoDelegate(uint infoType, uint param, IntPtr pData, ref ulong pSize);

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        private delegate int NvCplApiGetSettingDelegate(uint target, out uint status, uint settingId, IntPtr pData, ulong dataSize);

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        private delegate int NvCplApiSetSettingDelegate(uint target, out uint status, uint settingId, IntPtr pData, ulong dataSize);

        [UnmanagedFunctionPointer(CallingConvention.Cdecl)]
        private delegate int NvCplApiExecuteDelegate(uint command, uint param1, int param2);

        [StructLayout(LayoutKind.Sequential, Pack = 1)]
        private struct NativeDdsStatusInfo
        {
            public byte IsSupported;   // 1 if supported
            public byte IsAutomatic;   // 1 if Auto, 0 if Manual
            public byte Reserved1;
            public byte Reserved2;
            public uint MuxState;      // 1 = Optimus, 2 = dGPU
            public uint KmdResponse;   // 0 = Response_Ok
            public uint SrType;        // PSR type
        }

        private readonly object _syncLock = new();
        private IntPtr _hModule = IntPtr.Zero;
        private bool _isInitialized;
        private NvCplApiCloseDelegate? _close;
        private NvCplApiGetInfoDelegate? _getInfo;
        private NvCplApiGetSettingDelegate? _getSetting;
        private NvCplApiSetSettingDelegate? _setSetting;
        private NvCplApiExecuteDelegate? _execute;
        private int _lastGetInfoRet;
        private DateTime _lastGetInfoLogTime = DateTime.MinValue;

        public bool IsAvailable
        {
            get
            {
                lock (_syncLock)
                {
                    try
                    {
                        return OpenSessionLocked();
                    }
                    finally
                    {
                        CloseSessionLocked();
                    }
                }
            }
        }

        public NvidiaDdsService()
        {
        }

        public static bool HasInstalledDisplaySwitchLibrary() => ResolveNvCplPath() is not null;

        private static string? ResolveNvCplPath()
        {
            string programFiles = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
            string[] searchPaths =
            [
                Path.Combine(programFiles, "NVIDIA Corporation", "NVIDIA App", "NvCpl", "nvcpl.dll"),
                Path.Combine(programFiles, "NVIDIA Corporation", "Control Panel Client", "nvcpl.dll"),
                Path.Combine(Environment.SystemDirectory, "nvcpl.dll")
            ];

            foreach (var path in searchPaths)
            {
                if (File.Exists(path))
                {
                    return path;
                }
            }

            return null;
        }

        private bool OpenSessionLocked()
        {
            string? dllPath = ResolveNvCplPath();
            if (string.IsNullOrEmpty(dllPath))
            {
                AppLogger.Log("NvidiaDdsService: nvcpl.dll could not be found.");
                return false;
            }

            _hModule = LoadLibraryW(dllPath);
            if (_hModule == IntPtr.Zero)
            {
                int error = Marshal.GetLastWin32Error();
                AppLogger.Log($"NvidiaDdsService: LoadLibrary failed for {dllPath} (Error {error}).");
                return false;
            }

            try
            {
                IntPtr pInit = GetProcAddress(_hModule, "NvCplApiInit");
                IntPtr pClose = GetProcAddress(_hModule, "NvCplApiClose");
                IntPtr pGetInfo = GetProcAddress(_hModule, "NvCplApiGetInfo");
                IntPtr pGetSetting = GetProcAddress(_hModule, "NvCplApiGetSetting");
                IntPtr pSetSetting = GetProcAddress(_hModule, "NvCplApiSetSetting");
                IntPtr pExecute = GetProcAddress(_hModule, "NvCplApiExecute");

                if (pInit == IntPtr.Zero || pClose == IntPtr.Zero || pGetInfo == IntPtr.Zero ||
                    pGetSetting == IntPtr.Zero || pSetSetting == IntPtr.Zero || pExecute == IntPtr.Zero)
                {
                    AppLogger.Log("NvidiaDdsService: Required NvCplApi exports not found in nvcpl.dll.");
                    return false;
                }

                var init = Marshal.GetDelegateForFunctionPointer<NvCplApiInitDelegate>(pInit);
                _close = Marshal.GetDelegateForFunctionPointer<NvCplApiCloseDelegate>(pClose);
                _getInfo = Marshal.GetDelegateForFunctionPointer<NvCplApiGetInfoDelegate>(pGetInfo);
                _getSetting = Marshal.GetDelegateForFunctionPointer<NvCplApiGetSettingDelegate>(pGetSetting);
                _setSetting = Marshal.GetDelegateForFunctionPointer<NvCplApiSetSettingDelegate>(pSetSetting);
                _execute = Marshal.GetDelegateForFunctionPointer<NvCplApiExecuteDelegate>(pExecute);

                int initResult = init();
                if (initResult != 0)
                {
                    AppLogger.Log($"NvidiaDdsService: NvCplApiInit returned {initResult}.");
                    return false;
                }

                _isInitialized = true;
                return true;
            }
            catch (Exception ex)
            {
                AppLogger.Log($"NvidiaDdsService: Initialization exception: {ex.Message}");
                return false;
            }
        }

        public bool IsDdsSupported()
        {
            var status = GetStatus();
            return status?.IsSupported ?? false;
        }

        public DdsStatus? GetStatus() => GetStatus(out _);

        public DdsStatus? GetStatus(out bool available)
        {
            lock (_syncLock)
            {
                try
                {
                    available = OpenSessionLocked();
                    return available ? GetStatusLocked() : null;
                }
                finally
                {
                    CloseSessionLocked();
                }
            }
        }

        private DdsStatus? GetStatusLocked()
        {
            if (_getInfo == null) return null;

            ulong size = 16;
            IntPtr pStatus = Marshal.AllocHGlobal(16);
            try
            {
                for (int i = 0; i < 16; i++) Marshal.WriteByte(pStatus, i, 0);

                int ret = _getInfo(InfoTypeDdsStatus, 0, pStatus, ref size);
                if (ret == 0 && _lastGetInfoRet != 0)
                {
                    AppLogger.Log("NvidiaDdsService: NvCplApiGetInfo(0x17) recovered.");
                    _lastGetInfoRet = 0;
                }
                if (ret == 0)
                {
                    var info = Marshal.PtrToStructure<NativeDdsStatusInfo>(pStatus);
                    var activeMux = info.MuxState switch
                    {
                        1 => DdsActiveMux.Optimus,
                        2 => DdsActiveMux.dGPU,
                        _ => DdsActiveMux.Unknown
                    };

                    return new DdsStatus(
                        IsSupported: info.IsSupported != 0,
                        IsAutomatic: info.IsAutomatic != 0,
                        ActiveMux: activeMux,
                        KmdResponse: info.KmdResponse,
                        SrType: info.SrType
                    );
                }

                // Log generic failures too, rate-limited below, so an unavailable selection
                // can be distinguished from an intentional sleeping-GPU skip.
                if (ret != _lastGetInfoRet || (DateTime.UtcNow - _lastGetInfoLogTime).TotalSeconds >= 30)
                {
                    _lastGetInfoRet = ret;
                    _lastGetInfoLogTime = DateTime.UtcNow;
                    AppLogger.Log($"NvidiaDdsService: NvCplApiGetInfo(0x17) status unavailable: ret={ret} ({DescribeStatusReadFailure(ret)}), returned size={size}. No display switch was requested by this read.");
                }
                return null;
            }
            finally
            {
                Marshal.FreeHGlobal(pStatus);
            }
        }

        // Verified against NVIDIA App nvcpl.dll 8.17.15.5527's exception-to-result mapping.
        // Keep the raw code: this private API's mappings can change between versions.
        internal static string DescribeStatusReadFailure(int result) => result switch
        {
            1 => "general NVIDIA API failure",
            3 => "NVIDIA API not initialized",
            7 => "not implemented in NVIDIA API",
            8 => "invalid argument in NVIDIA API",
            9 => "access denied in NVIDIA API",
            _ => "unclassified NVIDIA API failure"
        };

        public bool HasBlockingApps()
        {
            lock (_syncLock)
            {
                try
                {
                    return OpenSessionLocked() && HasBlockingAppsLocked();
                }
                finally
                {
                    CloseSessionLocked();
                }
            }
        }

        private bool HasBlockingAppsLocked()
        {
            if (_getSetting == null) return false;

            IntPtr pBlocker = Marshal.AllocHGlobal(4);
            try
            {
                Marshal.WriteInt32(pBlocker, 0);
                int ret = _getSetting(1, out uint status, SettingIdBlockingApps, pBlocker, 1);
                return ret == 0 && status == 0 && Marshal.ReadByte(pBlocker) != 0;
            }
            finally
            {
                Marshal.FreeHGlobal(pBlocker);
            }
        }

        public (bool Success, string Message) SetMode(DdsDisplayMode mode)
        {
            var result = SwitchMode(mode, confirmationAttempts: 0, delayMs: 0);
            return (result.Success, result.Message);
        }

        /// <summary>Run on a background thread. The session stays open from staging through confirmation.</summary>
        public (bool Success, string Message, DdsStatus? Status, bool Blocked) SwitchMode(
            DdsDisplayMode mode, int confirmationAttempts, int delayMs)
        {
            lock (_syncLock)
            {
                try
                {
                    if (!OpenSessionLocked())
                        return (false, "NVIDIA DDS Service is unavailable.", null, false);

                    var result = SetModeLocked(mode);
                    if (!result.Success)
                        return (false, result.Message, GetStatusLocked(), false);

                    DdsStatus? status = null;
                    for (int attempt = 0; attempt < confirmationAttempts; attempt++)
                    {
                        status = GetStatusLocked();
                        if (status?.Matches(mode) == true)
                            return (true, result.Message, status, false);
                        if (attempt + 1 < confirmationAttempts)
                            Thread.Sleep(delayMs);
                    }

                    if (confirmationAttempts == 0)
                        return (true, "NVIDIA accepted the display switch request.", null, false);
                    return (false, "GPU mode change was not confirmed.", status, HasBlockingAppsLocked());
                }
                finally
                {
                    CloseSessionLocked();
                }
            }
        }

        private (bool Success, string Message) SetModeLocked(DdsDisplayMode mode)
        {
            if (_setSetting == null || _execute == null)
                return (false, "NVIDIA DDS Service is unavailable.");

            bool isAutomatic = mode == DdsDisplayMode.Automatic;
            uint muxState = mode switch
            {
                DdsDisplayMode.NvidiaGpuOnly => 2, // dGPU
                DdsDisplayMode.Optimus => 1,       // Optimus / iGPU
                _ => 1                             // Auto uses Optimus base
            };

            IntPtr pBuf = Marshal.AllocHGlobal(16);
            try
            {
                if (HasBlockingAppsLocked())
                {
                    AppLogger.Log("NvidiaDdsService: Warning: Active 3D application or display hook detected during switch.");
                }

                for (int i = 0; i < 16; i++) Marshal.WriteByte(pBuf, i, 0);
                Marshal.WriteByte(pBuf, 0, 1);                      // Version / Enabled
                Marshal.WriteByte(pBuf, 1, (byte)(isAutomatic ? 1 : 0)); // IsAutomatic
                Marshal.WriteInt32(pBuf, 4, (int)muxState);         // Target MUX State

                uint status = 0;
                int setRet = _setSetting(1, out status, SettingIdDdsState, pBuf, 16);
                if (setRet != 0 || status != 0)
                {
                    AppLogger.Log($"NvidiaDdsService: NvCplApiSetSetting failed (ret={setRet}, status=0x{status:X}).");
                    return (false, $"Setting DDS state failed (Code {setRet}, driver status 0x{status:X}).");
                }

                // Apply staged display settings immediately (NVCPL_COMMAND_COMMIT)
                int execRet = _execute(CommandCommit, 0, -1);
                if (execRet != 0)
                {
                    AppLogger.Log($"NvidiaDdsService: NvCplApiExecute(COMMIT) returned {execRet}.");
                    return (false, $"Commit display mode failed (Code {execRet}).");
                }

                AppLogger.Log($"NvidiaDdsService: Display switch successfully applied: Mode={mode} (Auto={isAutomatic}, Mux={muxState}).");
                return (true, $"GPU Display Mode set to {mode}.");
            }
            finally
            {
                Marshal.FreeHGlobal(pBuf);
            }
        }

        public void Dispose()
        {
            lock (_syncLock)
            {
                CloseSessionLocked();
            }
        }

        // DDS can be read from a display notification even when the dashboard is hidden.
        // End each session while holding the lock, including on driver failures.
        private void CloseSessionLocked()
        {
            try
            {
                if (_isInitialized && _close?.Invoke() is int result && result != 0)
                    AppLogger.Log($"NvidiaDdsService: NvCplApiClose returned {result}.");
            }
            catch (Exception ex)
            {
                AppLogger.Log($"NvidiaDdsService: NvCplApiClose failed: {ex.Message}");
            }
            finally
            {
                _isInitialized = false;
                _close = null;
                _getInfo = null;
                _getSetting = null;
                _setSetting = null;
                _execute = null;

                if (_hModule != IntPtr.Zero)
                {
                    if (!FreeLibrary(_hModule))
                        AppLogger.Log($"NvidiaDdsService: FreeLibrary failed (Error {Marshal.GetLastWin32Error()}).");
                    _hModule = IntPtr.Zero;
                }
            }
        }
    }
}
