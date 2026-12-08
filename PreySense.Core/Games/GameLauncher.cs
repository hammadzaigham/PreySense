using System.ComponentModel;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Security.Principal;
using PreySense.Mode;

namespace PreySense.Core.Games;

public sealed record GameLaunchRequest(
    string Target,
    string Arguments,
    string? WorkingDirectory,
    bool RunAsAdministrator,
    bool IsUriOrShortcut);

public sealed record GameLaunchResult(
    bool Success,
    bool WasCancelled = false,
    string? ErrorMessage = null,
    uint? ProcessId = null);

/// <summary>
/// Launches game executables, shortcuts, and URIs safely.
/// When RunAsAdministrator is false, avoids inheriting an elevated token by delegating
/// through Explorer's medium-integrity shell token or Shell COM IShellDispatch2.
/// </summary>
public sealed class GameLauncher
{
    private const int ErrorCancelled = 1223;
    private const int SwShowNormal = 1;
    private const string AppsFolderPrefix = "shell:AppsFolder";
    private const uint ProcessQueryLimitedInformation = 0x1000;
    private const uint TokenDuplicate = 0x0002;
    private const uint TokenQuery = 0x0008;
    private const uint TokenAssignPrimary = 0x0001;
    private const uint TokenImpersonate = 0x0004;
    private const int SecurityImpersonation = 2;
    private const int TokenPrimary = 1;
    private const uint MaximumAllowed = 0x02000000;

    /// <summary>
    /// Resolves the target, sanitized arguments (stripped for URIs and .url shortcuts),
    /// and working directory for launching a <see cref="GameProfile"/>.
    /// </summary>
    public static GameLaunchRequest BuildLaunchRequest(GameProfile profile, bool? runAsAdminOverride = null)
    {
        ArgumentNullException.ThrowIfNull(profile);

        string target = !string.IsNullOrWhiteSpace(profile.LaunchTarget)
            ? profile.LaunchTarget.Trim()
            : profile.ExecutablePath?.Trim() ?? string.Empty;

        bool isUriOrShortcut = IsUriTarget(target) || IsInternetShortcutTarget(target);
        string arguments = isUriOrShortcut
            ? string.Empty
            : (profile.LaunchArguments?.Trim() ?? string.Empty);

        string? workingDir = !string.IsNullOrWhiteSpace(profile.WorkingDirectory)
            ? profile.WorkingDirectory.Trim()
            : (!isUriOrShortcut && !string.IsNullOrWhiteSpace(target)
                ? GameMetadataHelper.GetWorkingDirectory(target)
                : (!string.IsNullOrWhiteSpace(profile.InstallDirectory) ? profile.InstallDirectory.Trim() : null));

        bool runAsAdmin = !isUriOrShortcut && (runAsAdminOverride ?? profile.RunAsAdministrator);

        return new GameLaunchRequest(target, arguments, workingDir, runAsAdmin, isUriOrShortcut);
    }

    public static bool IsUriTarget(string? target)
    {
        if (string.IsNullOrWhiteSpace(target))
            return false;

        string trimmed = target.Trim();
        if (trimmed.StartsWith("steam://", StringComparison.OrdinalIgnoreCase) ||
            IsAppsFolderTarget(trimmed))
            return true;

        return Uri.TryCreate(trimmed, UriKind.Absolute, out var uri) && !uri.IsFile;
    }

    public static bool IsAppsFolderTarget(string? target)
        => TryExtractAppsFolderAumid(target, out _);

    public static bool TryExtractAppsFolderAumid(string? target, out string aumid)
    {
        aumid = string.Empty;
        if (string.IsNullOrWhiteSpace(target))
            return false;

        string trimmed = target.Trim();
        if (!trimmed.StartsWith(AppsFolderPrefix, StringComparison.OrdinalIgnoreCase))
            return false;

        if (trimmed.Length <= AppsFolderPrefix.Length)
            return false;

        char sep = trimmed[AppsFolderPrefix.Length];
        if (sep != '\\' && sep != '/')
            return false;

        string candidate = trimmed[(AppsFolderPrefix.Length + 1)..].Trim();
        if (string.IsNullOrWhiteSpace(candidate))
            return false;

        aumid = candidate;
        return true;
    }

    public static bool IsInternetShortcutTarget(string? target)
    {
        if (string.IsNullOrWhiteSpace(target))
            return false;

        return target.Trim().EndsWith(".url", StringComparison.OrdinalIgnoreCase);
    }

    /// <summary>
    /// Launches the game described by <paramref name="profile"/>.
    /// </summary>
    public GameLaunchResult Launch(GameProfile profile, bool? runAsAdminOverride = null)
    {
        if (profile == null)
            return new GameLaunchResult(false, ErrorMessage: "Game profile is null.");

        var request = BuildLaunchRequest(profile, runAsAdminOverride);
        if (string.IsNullOrWhiteSpace(request.Target))
            return new GameLaunchResult(false, ErrorMessage: "No launch target or executable path is configured.");

        if (TryExtractAppsFolderAumid(request.Target, out string aumid))
        {
            if (TryActivateApplication(aumid, request.Arguments))
                return new GameLaunchResult(true);

            return LaunchNonElevated(request);
        }

        if (!request.IsUriOrShortcut &&
            !request.Target.EndsWith(".lnk", StringComparison.OrdinalIgnoreCase) &&
            !File.Exists(request.Target))
        {
            return new GameLaunchResult(false, ErrorMessage: $"Target file not found: {request.Target}");
        }

        if (request.RunAsAdministrator)
            return LaunchElevated(request);

        return LaunchNonElevated(request);
    }

    private static GameLaunchResult LaunchElevated(GameLaunchRequest request)
    {
        try
        {
            var psi = new ProcessStartInfo
            {
                FileName = request.Target,
                Arguments = request.Arguments,
                WorkingDirectory = request.WorkingDirectory ?? string.Empty,
                UseShellExecute = true,
                Verb = "runas"
            };

            using var process = Process.Start(psi);
            return new GameLaunchResult(true, ProcessId: process is { HasExited: false } ? (uint)process.Id : null);
        }
        catch (Win32Exception ex) when (ex.NativeErrorCode == ErrorCancelled)
        {
            return new GameLaunchResult(false, WasCancelled: true, ErrorMessage: "Elevation prompt was cancelled by the user.");
        }
        catch (Exception ex)
        {
            return new GameLaunchResult(false, ErrorMessage: ex.Message);
        }
    }

    private static GameLaunchResult LaunchNonElevated(GameLaunchRequest request)
    {
        // If current process is not elevated, standard ShellExecute is already medium-integrity.
        if (!IsCurrentProcessElevated())
            return LaunchDirectShellExecute(request);

        // 1) For URIs, shortcuts, or general ShellExecute targets, Explorer's Shell COM
        //    executes at medium integrity and respects UAC manifests natively.
        if (TryLaunchViaExplorerShellCom(request))
            return new GameLaunchResult(true);

        // 2) For direct EXEs, duplicate Explorer's medium-integrity token via CreateProcessWithTokenW.
        if (!request.IsUriOrShortcut &&
            request.Target.EndsWith(".exe", StringComparison.OrdinalIgnoreCase) &&
            TryLaunchViaShellToken(request, out uint shellTokenPid))
        {
            return new GameLaunchResult(true, ProcessId: shellTokenPid == 0 ? null : shellTokenPid);
        }

        return new GameLaunchResult(false, ErrorMessage: "Failed to launch game without elevation (Explorer shell unavailable).");
    }

    private static GameLaunchResult LaunchDirectShellExecute(GameLaunchRequest request)
    {
        try
        {
            var psi = new ProcessStartInfo
            {
                FileName = request.Target,
                Arguments = request.Arguments,
                WorkingDirectory = request.WorkingDirectory ?? string.Empty,
                UseShellExecute = true
            };
            using var process = Process.Start(psi);
            return new GameLaunchResult(true, ProcessId: process is { HasExited: false } ? (uint)process.Id : null);
        }
        catch (Win32Exception ex) when (ex.NativeErrorCode == ErrorCancelled)
        {
            return new GameLaunchResult(false, WasCancelled: true, ErrorMessage: "Launch was cancelled.");
        }
        catch (Exception ex)
        {
            return new GameLaunchResult(false, ErrorMessage: ex.Message);
        }
    }

    private static bool IsCurrentProcessElevated()
    {
        try
        {
            using var identity = WindowsIdentity.GetCurrent();
            var principal = new WindowsPrincipal(identity);
            return principal.IsInRole(WindowsBuiltInRole.Administrator);
        }
        catch
        {
            return false;
        }
    }

    private static bool TryLaunchViaShellToken(GameLaunchRequest request, out uint processId)
    {
        processId = 0;
        IntPtr shellWindow = GetShellWindow();
        if (shellWindow == IntPtr.Zero)
            return false;

        _ = GetWindowThreadProcessId(shellWindow, out uint shellPid);
        if (shellPid == 0)
            return false;

        IntPtr hShellProcess = IntPtr.Zero;
        IntPtr hShellToken = IntPtr.Zero;
        IntPtr hPrimaryToken = IntPtr.Zero;

        try
        {
            hShellProcess = OpenProcess(ProcessQueryLimitedInformation, false, shellPid);
            if (hShellProcess == IntPtr.Zero)
                return false;

            if (!OpenProcessToken(hShellProcess, TokenDuplicate | TokenQuery, out hShellToken))
                return false;

            if (!DuplicateTokenEx(
                    hShellToken,
                    TokenAssignPrimary | TokenDuplicate | TokenQuery | TokenImpersonate | MaximumAllowed,
                    IntPtr.Zero,
                    SecurityImpersonation,
                    TokenPrimary,
                    out hPrimaryToken))
            {
                return false;
            }

            string commandLine = string.IsNullOrWhiteSpace(request.Arguments)
                ? $"\"{request.Target}\""
                : $"\"{request.Target}\" {request.Arguments}";

            var startupInfo = new STARTUPINFO
            {
                cb = Marshal.SizeOf<STARTUPINFO>()
            };

            bool created = CreateProcessWithTokenW(
                hPrimaryToken,
                0,
                request.Target,
                commandLine,
                0,
                IntPtr.Zero,
                string.IsNullOrWhiteSpace(request.WorkingDirectory) ? null : request.WorkingDirectory,
                ref startupInfo,
                out PROCESS_INFORMATION procInfo);

            if (!created)
                return false;

            processId = (uint)procInfo.dwProcessId;
            if (procInfo.hThread != IntPtr.Zero) CloseHandle(procInfo.hThread);
            if (procInfo.hProcess != IntPtr.Zero) CloseHandle(procInfo.hProcess);
            return true;
        }
        catch
        {
            return false;
        }
        finally
        {
            if (hPrimaryToken != IntPtr.Zero) CloseHandle(hPrimaryToken);
            if (hShellToken != IntPtr.Zero) CloseHandle(hShellToken);
            if (hShellProcess != IntPtr.Zero) CloseHandle(hShellProcess);
        }
    }

    private static bool TryLaunchViaExplorerShellCom(GameLaunchRequest request)
    {
        object? shellWindowsObj = null;
        object? desktopDispatch = null;
        object? folderViewObj = null;
        object? shellDispatchObj = null;

        try
        {
            var shellWindowsType = Type.GetTypeFromCLSID(new Guid("9BA05972-F6A8-11CF-A442-00A0C90A8F39"));
            if (shellWindowsType == null)
                return false;

            shellWindowsObj = Activator.CreateInstance(shellWindowsType);
            if (shellWindowsObj is not IShellWindows shellWindows)
                return false;

            object empty = Type.Missing;
            int hwnd = 0;
            const int swcDesktop = 8;
            const int swfoNeedDispatch = 1;

            desktopDispatch = shellWindows.FindWindowSW(ref empty, ref empty, swcDesktop, out hwnd, swfoNeedDispatch);
            if (desktopDispatch is not IServiceProvider serviceProvider)
                return false;

            Guid sidShellBrowser = new("000214E2-0000-0000-C000-000000000046");
            Guid iidShellBrowser = new("000214E2-0000-0000-C000-000000000046");
            if (serviceProvider.QueryService(ref sidShellBrowser, ref iidShellBrowser, out object? browserObj) != 0 ||
                browserObj is not IShellBrowser shellBrowser)
            {
                return false;
            }

            try
            {
                if (shellBrowser.QueryActiveShellView(out object? shellViewObj) != 0 ||
                    shellViewObj is not IShellView shellView)
                {
                    return false;
                }

                try
                {
                    Guid iidDispatch = new("00020400-0000-0000-C000-000000000046");
                    const uint svgioBackground = 0;
                    if (shellView.GetItemObject(svgioBackground, ref iidDispatch, out folderViewObj) != 0 ||
                        folderViewObj is not IShellFolderViewDual2 folderView)
                    {
                        return false;
                    }

                    shellDispatchObj = folderView.Application;
                    if (shellDispatchObj is not IShellDispatch2 shellDispatch)
                        return false;

                    shellDispatch.ShellExecute(
                        request.Target,
                        request.Arguments,
                        request.WorkingDirectory ?? string.Empty,
                        string.Empty,
                        SwShowNormal);
                    return true;
                }
                finally
                {
                    if (shellViewObj != null && Marshal.IsComObject(shellViewObj))
                        Marshal.ReleaseComObject(shellViewObj);
                }
            }
            finally
            {
                if (Marshal.IsComObject(browserObj))
                    Marshal.ReleaseComObject(browserObj);
            }
        }
        catch
        {
            return false;
        }
        finally
        {
            if (shellDispatchObj != null && Marshal.IsComObject(shellDispatchObj)) Marshal.ReleaseComObject(shellDispatchObj);
            if (folderViewObj != null && Marshal.IsComObject(folderViewObj)) Marshal.ReleaseComObject(folderViewObj);
            if (desktopDispatch != null && Marshal.IsComObject(desktopDispatch)) Marshal.ReleaseComObject(desktopDispatch);
            if (shellWindowsObj != null && Marshal.IsComObject(shellWindowsObj)) Marshal.ReleaseComObject(shellWindowsObj);
        }
    }

    private static bool TryActivateApplication(string aumid, string? arguments)
    {
        object? managerObj = null;
        try
        {
            var managerType = Type.GetTypeFromCLSID(new Guid("45BA127D-10A8-46EA-8AB7-56EA9078943C"));
            if (managerType == null)
                return false;

            managerObj = Activator.CreateInstance(managerType);
            if (managerObj is not IApplicationActivationManager manager)
                return false;

            string? args = string.IsNullOrWhiteSpace(arguments) ? null : arguments;
            int hr = manager.ActivateApplication(aumid, args, ActivateOptions.None, out _);
            return hr == 0;
        }
        catch
        {
            return false;
        }
        finally
        {
            if (managerObj != null && Marshal.IsComObject(managerObj))
                Marshal.ReleaseComObject(managerObj);
        }
    }

    [ComImport, Guid("2E941141-7F97-4756-BA1D-9DECDE894A3D"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IApplicationActivationManager
    {
        [PreserveSig]
        int ActivateApplication(
            [MarshalAs(UnmanagedType.LPWStr)] string appUserModelId,
            [MarshalAs(UnmanagedType.LPWStr)] string? arguments,
            ActivateOptions options,
            out uint processId);

        [PreserveSig]
        int ActivateForFile(
            [MarshalAs(UnmanagedType.LPWStr)] string appUserModelId,
            IntPtr itemArray,
            [MarshalAs(UnmanagedType.LPWStr)] string verb,
            out uint processId);

        [PreserveSig]
        int ActivateForProtocol(
            [MarshalAs(UnmanagedType.LPWStr)] string appUserModelId,
            IntPtr itemArray,
            out uint processId);
    }

    [Flags]
    private enum ActivateOptions : uint
    {
        None = 0x00000000,
        DesignMode = 0x00000001,
        NoErrorUI = 0x00000002,
        NoSplashScreen = 0x00000004
    }

    [ComImport, Guid("85CB6900-4D95-11CF-960C-0080C7F4EE85"), InterfaceType(ComInterfaceType.InterfaceIsDual)]
    private interface IShellWindows
    {
        int Count { get; }
        [return: MarshalAs(UnmanagedType.IDispatch)]
        object Item(object index);
        [return: MarshalAs(UnmanagedType.IUnknown)]
        object _NewEnum();
        void Register([MarshalAs(UnmanagedType.IDispatch)] object pid, int hwnd, int swClass, out int plCookie);
        void RegisterPending(int lThreadId, ref object pvarloc, ref object pvarlocRoot, int swClass, out int plCookie);
        void Revoke(int lCookie);
        void OnNavigate(int lCookie, ref object pvarLoc);
        void OnActivated(int lCookie, bool fActive);
        [return: MarshalAs(UnmanagedType.IDispatch)]
        object FindWindowSW(ref object pvarLoc, ref object pvarLocRoot, int swClass, out int phwnd, int swfwOptions);
    }

    [ComImport, Guid("6D5140C1-7436-11CE-8034-00AA006009FA"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IServiceProvider
    {
        [PreserveSig]
        int QueryService(ref Guid guidService, ref Guid riid, [MarshalAs(UnmanagedType.IUnknown)] out object? ppvObject);
    }

    [ComImport, Guid("000214E2-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IShellBrowser
    {
        [PreserveSig] int GetWindow(out IntPtr phwnd);
        [PreserveSig] int ContextSensitiveHelp(bool fEnterMode);
        [PreserveSig] int InsertMenusSB(IntPtr hmenuShared, IntPtr lpMenuWidths);
        [PreserveSig] int SetMenuSB(IntPtr hmenuShared, IntPtr holemenuRes, IntPtr hwndActiveObject);
        [PreserveSig] int RemoveMenusSB(IntPtr hmenuShared);
        [PreserveSig] int SetStatusTextSB([MarshalAs(UnmanagedType.LPWStr)] string pszStatusText);
        [PreserveSig] int EnableModelessSB(bool fEnable);
        [PreserveSig] int TranslateAcceleratorSB(IntPtr pmsg, ushort wID);
        [PreserveSig] int BrowseObject(IntPtr pidl, uint wFlags);
        [PreserveSig] int GetViewStateStream(uint grfMode, out IntPtr ppStrm);
        [PreserveSig] int GetControlWindow(uint id, out IntPtr lphwnd);
        [PreserveSig] int SendControlMsg(uint id, uint uMsg, IntPtr wParam, IntPtr lParam, out IntPtr pret);
        [PreserveSig] int QueryActiveShellView([MarshalAs(UnmanagedType.IUnknown)] out object? ppshv);
    }

    [ComImport, Guid("000214E3-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    private interface IShellView
    {
        [PreserveSig] int GetWindow(out IntPtr phwnd);
        [PreserveSig] int ContextSensitiveHelp(bool fEnterMode);
        [PreserveSig] int TranslateAccelerator(IntPtr pmsg);
        [PreserveSig] int EnableModeless(bool fEnable);
        [PreserveSig] int UIActivate(uint uState);
        [PreserveSig] int Refresh();
        [PreserveSig] int CreateViewWindow(IntPtr psvPrevious, IntPtr pfs, IntPtr psb, IntPtr prcView, out IntPtr phWnd);
        [PreserveSig] int DestroyViewWindow();
        [PreserveSig] int GetCurrentInfo(IntPtr pfs);
        [PreserveSig] int AddPropertySheetPages(uint dwReserved, IntPtr pfn, IntPtr lparam);
        [PreserveSig] int SaveViewState();
        [PreserveSig] int SelectItem(IntPtr pidlItem, uint uFlags);
        [PreserveSig] int GetItemObject(uint uItem, ref Guid riid, [MarshalAs(UnmanagedType.IUnknown)] out object? ppv);
    }

    [ComImport, Guid("31C147b6-0ADE-4A3C-B514-DDF932EF6D17"), InterfaceType(ComInterfaceType.InterfaceIsDual)]
    private interface IShellFolderViewDual2
    {
        object Application { [return: MarshalAs(UnmanagedType.IDispatch)] get; }
    }

    [ComImport, Guid("A4C6892C-3BA9-11D2-9DEA-00C04FB16162"), InterfaceType(ComInterfaceType.InterfaceIsDual)]
    private interface IShellDispatch2
    {
        object Application { [return: MarshalAs(UnmanagedType.IDispatch)] get; }
        object Parent { [return: MarshalAs(UnmanagedType.IDispatch)] get; }
        object NameSpace(object vDir);
        object BrowseForFolder(int Hwnd, string Title, int Options, object RootFolder);
        object Windows();
        void Open(object vDir);
        void Explore(object vDir);
        void MinimizeAll();
        void UndoMinimizeALL();
        void FileRun();
        void CascadeWindows();
        void TileVertically();
        void TileHorizontally();
        void ShutdownWindows();
        void Suspend();
        void EjectPC();
        void SetTime();
        void TrayProperties();
        void Help();
        void FindFiles();
        void FindComputer();
        void RefreshMenu();
        void ControlPanelItem(string bstrDir);
        int IsRestricted(string Group, string Restriction);
        void ShellExecute(string File, object vArgs, object vDir, object vOperation, object vShow);
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct STARTUPINFO
    {
        public int cb;
        public string? lpReserved;
        public string? lpDesktop;
        public string? lpTitle;
        public int dwX;
        public int dwY;
        public int dwXSize;
        public int dwYSize;
        public int dwXCountChars;
        public int dwYCountChars;
        public int dwFillAttribute;
        public int dwFlags;
        public short wShowWindow;
        public short cbReserved2;
        public IntPtr lpReserved2;
        public IntPtr hStdInput;
        public IntPtr hStdOutput;
        public IntPtr hStdError;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct PROCESS_INFORMATION
    {
        public IntPtr hProcess;
        public IntPtr hThread;
        public int dwProcessId;
        public int dwThreadId;
    }

    [DllImport("user32.dll")]
    private static extern IntPtr GetShellWindow();

    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr OpenProcess(uint dwDesiredAccess, bool bInheritHandle, uint dwProcessId);

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool OpenProcessToken(IntPtr ProcessHandle, uint DesiredAccess, out IntPtr TokenHandle);

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern bool DuplicateTokenEx(
        IntPtr hExistingToken,
        uint dwDesiredAccess,
        IntPtr lpTokenAttributes,
        int ImpersonationLevel,
        int TokenType,
        out IntPtr phNewToken);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool CreateProcessWithTokenW(
        IntPtr hToken,
        uint dwLogonFlags,
        string? lpApplicationName,
        string? lpCommandLine,
        uint dwCreationFlags,
        IntPtr lpEnvironment,
        string? lpCurrentDirectory,
        ref STARTUPINFO lpStartupInfo,
        out PROCESS_INFORMATION lpProcessInformation);

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool CloseHandle(IntPtr hObject);
}
