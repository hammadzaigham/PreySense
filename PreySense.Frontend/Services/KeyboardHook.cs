using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Threading;
using PreySense.Core.Hardware;
using PreySense.Core.Configuration;

namespace PreySense.Frontend.Services
{
    [SupportedOSPlatform("windows")]
    public class KeyboardHook : IDisposable
    {
        private const int WH_KEYBOARD_LL = 13;
        private const int WM_KEYDOWN = 0x0100;
        private const int WM_SYSKEYDOWN = 0x0104;
        private const int WM_KEYUP = 0x0101;
        private const int WM_SYSKEYUP = 0x0105;
        private const uint SC_PREDATOR = 0x75;
        private const uint SC_MODE_KEY = 0x85;
        private const uint VK_G = 0x47;

        private readonly Action _onPredatorSensePressed;
        private readonly Action<int>? _onPredatorNumberPressed;
        private readonly Action? _onPredatorRPressed;
        private readonly Action? _onModeKeyPressed;
        private readonly Action<int>? _onBrightnessDelta;
        private readonly Action? _onPredatorGPressed;
        private readonly HidModeKeyWatcher.DashboardActivationDeduplicator? _dashboardDeduplicator;
        private readonly HotkeyCoordinator? _hotkeyCoordinator;
        private bool _gDown;
        private readonly LowLevelKeyboardProc _proc;
        private IntPtr _hookId = IntPtr.Zero;
        private Thread? _hookThread;
        private uint _hookThreadId;
        private readonly ManualResetEventSlim _hookReady = new(false);
        private bool _isDisposed;
        private Action<KeyboardShortcut>? _captureShortcut;
        private uint _capturedKeyDown;

        private bool _isPredatorKeyPressed;
        private bool _modeKeyDown;
        private bool _brightnessKeyDown;
        private long _predatorDownTick, _modeDownTick, _brightnessDownTick;
        private bool _predatorUsedInCombo;
        private bool _predatorRComboDown;
        private bool _predatorGComboDown;
        private bool _predatorGUsed;
        private bool _suppressPredatorReleaseAction;
        private int? _activePredatorNumber;

        public KeyboardHook(
            Action onPredatorSensePressed,
            Action<int>? onPredatorNumberPressed = null,
            Action? onPredatorRPressed = null,
            Action? onModeKeyPressed = null,
            Action<int>? onBrightnessDelta = null,
            Action? onPredatorGPressed = null,
            HidModeKeyWatcher.DashboardActivationDeduplicator? dashboardDeduplicator = null)
            : this(onPredatorSensePressed, onPredatorNumberPressed, onPredatorRPressed, onModeKeyPressed, onBrightnessDelta, onPredatorGPressed, startHook: true, dashboardDeduplicator ?? HidModeKeyWatcher.DashboardActivationDeduplicator.Shared, HotkeyCoordinator.Shared)
        {
        }

        internal KeyboardHook(
            Action onPredatorSensePressed,
            Action<int>? onPredatorNumberPressed,
            Action? onPredatorRPressed,
            Action? onModeKeyPressed,
            Action<int>? onBrightnessDelta,
            Action? onPredatorGPressed,
            bool startHook,
            HidModeKeyWatcher.DashboardActivationDeduplicator? dashboardDeduplicator = null,
            HotkeyCoordinator? hotkeyCoordinator = null)
        {
            _onPredatorSensePressed = onPredatorSensePressed ?? throw new ArgumentNullException(nameof(onPredatorSensePressed));
            _onPredatorNumberPressed = onPredatorNumberPressed;
            _onPredatorRPressed = onPredatorRPressed;
            _onModeKeyPressed = onModeKeyPressed;
            _onBrightnessDelta = onBrightnessDelta;
            _onPredatorGPressed = onPredatorGPressed;
            _dashboardDeduplicator = dashboardDeduplicator;
            _hotkeyCoordinator = hotkeyCoordinator;
            _proc = HookCallback;
            if (startHook)
            {
                _hookThread = new Thread(HookThreadMain)
                {
                    IsBackground = true,
                    Name = "PreySenseKeyboardHook"
                };
                _hookThread.Start();
                _hookReady.Wait(TimeSpan.FromSeconds(2));
            }
            else
            {
                _hookReady.Set();
            }
        }

        private void HookThreadMain()
        {
            _hookThreadId = GetCurrentThreadId();
            PeekMessage(out _, IntPtr.Zero, 0, 0, 0);
            try
            {
                _hookId = SetHook(_proc);
            }
            catch
            {
            }

            _hookReady.Set();
            while (GetMessage(out MSG msg, IntPtr.Zero, 0, 0) > 0)
            {
                TranslateMessage(ref msg);
                DispatchMessage(ref msg);
            }

            if (_hookId != IntPtr.Zero)
            {
                UnhookWindowsHookEx(_hookId);
                _hookId = IntPtr.Zero;
            }
        }

        private IntPtr SetHook(LowLevelKeyboardProc proc)
        {
            IntPtr moduleHandle = GetModuleHandle(null);
            if (moduleHandle != IntPtr.Zero)
            {
                IntPtr hook = SetWindowsHookEx(WH_KEYBOARD_LL, proc, moduleHandle, 0);
                if (hook != IntPtr.Zero)
                {
                    return hook;
                }
            }
            return SetWindowsHookEx(WH_KEYBOARD_LL, proc, IntPtr.Zero, 0);
        }

        public static bool IsBrightnessKey(uint vkCode, uint scanCode)
        {
            if (vkCode is 0x7A or 0x7B) // VK_F11, VK_F12
                return true;

            // Firmware usages overlap ordinary keyboard scan codes (1 is 0x02).
            // Only classify OEM/unknown virtual-key events as brightness usages.
            if (vkCode is not (0xFF or 0x00 or 0x08))
                return false;

            return HotkeyCodeTable.IsKnownBrightnessScanCode(scanCode);
        }

        public static bool IsChassisModeKey(uint vkCode, uint scanCode)
        {
            if (IsBrightnessKey(vkCode, scanCode))
                return false;
            return HotkeyCodeTable.IsChassisModeScanCode(scanCode);
        }

        public static bool TryGetBrightnessDelta(uint vkCode, uint scanCode, out int delta)
        {
            delta = 0;
            // Plain F11/F12 (vk 0x7A/0x7B) stay with the app. Fn+F11/F12 on this
            // EC arrive as the same scancodes with vk 0xFF/0x00/0x08, or as HID
            // keyboard-illum usages 0x7A/0x79.
            if (vkCode is not (0xFF or 0x00 or 0x08))
                return false;
            return HotkeyCodeTable.TryGetBrightnessDelta(scanCode, out delta);
        }

        private static bool IsChassisModeKey(KBDLLHOOKSTRUCT hookStruct) =>
            IsChassisModeKey(hookStruct.vkCode, hookStruct.scanCode);

        private delegate IntPtr LowLevelKeyboardProc(int nCode, IntPtr wParam, IntPtr lParam);

        internal bool BeginShortcutCapture(Action<KeyboardShortcut> capture)
        {
            if (_isDisposed || _hookId == IntPtr.Zero) return false;
            Interlocked.Exchange(ref _captureShortcut, capture);
            return true;
        }

        internal void EndShortcutCapture() => Interlocked.Exchange(ref _captureShortcut, null);

        private static bool ModifierDown(int vk) => (GetAsyncKeyState(vk) & 0x8000) != 0;

        private bool CaptureShortcut(uint vk, uint scanCode, bool down, bool up)
        {
            if (_capturedKeyDown != 0 && _capturedKeyDown == vk)
            {
                if (up) _capturedKeyDown = 0;
                return true;
            }
            if (!down || Volatile.Read(ref _captureShortcut) is null || vk is 0 or 0xFF or 0x10 or 0x11 or 0x12 or 0x5B or 0x5C or >= 0xA0 and <= 0xA5 ||
                scanCode == SC_PREDATOR || IsChassisModeKey(vk, scanCode))
                return false;
            var callback = Interlocked.Exchange(ref _captureShortcut, null);
            if (callback is null) return false;
            uint modifiers = (ModifierDown(0x12) ? 1u : 0u) | (ModifierDown(0x11) ? 2u : 0u) |
                (ModifierDown(0x10) ? 4u : 0u) | (ModifierDown(0x5B) || ModifierDown(0x5C) ? 8u : 0u);
            _capturedKeyDown = vk;
            SafeInvoke(() => callback(new KeyboardShortcut(modifiers, vk)));
            return true;
        }

        private IntPtr HookCallback(int nCode, IntPtr wParam, IntPtr lParam)
        {
            if (nCode >= 0)
            {
                bool isKeyDown = wParam == (IntPtr)WM_KEYDOWN || wParam == (IntPtr)WM_SYSKEYDOWN;
                if (isKeyDown)
                    PreySense.Helpers.KeyboardActivity.NoteKeyDown();
                bool isKeyUp = wParam == (IntPtr)WM_KEYUP || wParam == (IntPtr)WM_SYSKEYUP;

                if (isKeyDown || isKeyUp)
                {
                    var hookStruct = Marshal.PtrToStructure<KBDLLHOOKSTRUCT>(lParam);
                    if (CaptureShortcut(hookStruct.vkCode, hookStruct.scanCode, isKeyDown, isKeyUp))
                        return (IntPtr)1;
                    if (ProcessKeyEvent(hookStruct.vkCode, hookStruct.scanCode, isKeyDown, isKeyUp, Environment.TickCount64))
                        return (IntPtr)1;
                }
            }
            return CallNextHookEx(_hookId, nCode, wParam, lParam);
        }

        internal bool ProcessKeyEvent(uint vkCode, uint scanCode, bool isKeyDown, bool isKeyUp, long now)
        {
            if (_isPredatorKeyPressed && !_predatorGComboDown &&
                now - _predatorDownTick > HidModeKeyWatcher.DashboardActivationDeduplicator.KeyboardHoldTimeoutMs)
            {
                _dashboardDeduplicator?.CancelKeyboardPress();
                _isPredatorKeyPressed = false;
                _predatorUsedInCombo = false;
                _predatorRComboDown = false;
                _predatorGUsed = false;
                _suppressPredatorReleaseAction = false;
                _activePredatorNumber = null;
            }
            if (_modeKeyDown && now - _modeDownTick > 5000)
                _modeKeyDown = false;
            if (_brightnessKeyDown && now - _brightnessDownTick > 5000)
                _brightnessKeyDown = false;

            if (IsBrightnessKey(vkCode, scanCode))
            {
                if (TryGetBrightnessDelta(vkCode, scanCode, out int brightnessDelta) &&
                    _onBrightnessDelta != null)
                {
                    if (isKeyDown && !_brightnessKeyDown)
                    {
                        _brightnessKeyDown = true;
                        _brightnessDownTick = now;
                        if (_hotkeyCoordinator?.TryAcceptBrightness(HotkeyTransportSource.KeyboardHook, brightnessDelta, now) ?? true)
                        {
                            PreySense.AppLogger.Debug(() => $"KeyboardHook: Fn brightness (vk=0x{vkCode:X2}, scan=0x{scanCode:X2}, delta={brightnessDelta}).");
                            SafeInvoke(() => _onBrightnessDelta(brightnessDelta));
                        }
                    }
                    else if (isKeyUp)
                    {
                        _brightnessKeyDown = false;
                    }
                    return true;
                }
                return false;
            }

            if (IsChassisModeKey(vkCode, scanCode) && _onModeKeyPressed != null)
            {
                if (isKeyDown && !_modeKeyDown)
                {
                    _modeKeyDown = true;
                    _modeDownTick = now;
                    if (_hotkeyCoordinator?.TryAcceptModeKey(HotkeyTransportSource.KeyboardHook, now) ?? true)
                    {
                        PreySense.AppLogger.Debug(() => $"KeyboardHook: chassis Mode key (vk=0x{vkCode:X2}, scan=0x{scanCode:X2}).");
                        SafeInvoke(_onModeKeyPressed);
                    }
                }
                else if (isKeyUp)
                {
                    _modeKeyDown = false;
                }
                return true;
            }

            bool isPredatorKey = scanCode == SC_PREDATOR;
            if (isPredatorKey)
            {
                if (isKeyDown)
                {
                    if (!_isPredatorKeyPressed)
                    {
                        _isPredatorKeyPressed = true;
                        _predatorDownTick = now;
                        _predatorUsedInCombo = false;
                        _predatorGUsed = false;
                        _dashboardDeduplicator?.KeyboardPressed(now);
                    }
                }
                else if (isKeyUp)
                {
                    if (_isPredatorKeyPressed)
                    {
                        bool tap = !_predatorUsedInCombo && !_suppressPredatorReleaseAction && !_predatorGUsed;
                        if (_dashboardDeduplicator?.KeyboardReleased(now, tap) ?? tap)
                        {
                            PreySense.AppLogger.Debug(() => $"KeyboardHook: Predator/Nitro key tap (vk=0x{vkCode:X2}, scan=0x{scanCode:X2}) -> Dashboard.");
                            SafeInvoke(_onPredatorSensePressed);
                        }
                        else if (tap)
                        {
                            PreySense.AppLogger.Debug(() => $"KeyboardHook: Predator/Nitro key tap (vk=0x{vkCode:X2}, scan=0x{scanCode:X2}) deduplicated against HID.");
                        }
                    }
                    _isPredatorKeyPressed = false;
                    _predatorUsedInCombo = false;
                    _predatorRComboDown = false;
                    _predatorGUsed = false;
                    _suppressPredatorReleaseAction = false;
                    _activePredatorNumber = null;
                }
                return true;
            }

            bool predatorHeld = _isPredatorKeyPressed || (_dashboardDeduplicator?.IsHidPressed(now) ?? false);

            // Predator key + number row (1-5) selects a performance mode directly
            if (_onPredatorNumberPressed != null &&
                ((vkCode >= 0x31 && vkCode <= 0x35) ||   // top-row 1-5
                 (vkCode >= 0x61 && vkCode <= 0x65)))    // numpad 1-5
            {
                int number = vkCode >= 0x61
                    ? (int)(vkCode - 0x60)
                    : (int)(vkCode - 0x30);

                if (predatorHeld)
                {
                    if (isKeyDown)
                    {
                        if (_activePredatorNumber != number)
                        {
                            _predatorUsedInCombo = true;
                            _suppressPredatorReleaseAction = true;
                            _activePredatorNumber = number;
                            _dashboardDeduplicator?.MarkHidUsedInCombo(now);
                            PreySense.AppLogger.Debug(() => $"KeyboardHook: Predator + {number} mode shortcut.");
                            SafeInvoke(() => _onPredatorNumberPressed(number));
                        }
                    }
                    else if (isKeyUp && _activePredatorNumber == number)
                    {
                        _activePredatorNumber = null;
                    }
                    return true;
                }

                if (isKeyUp && _activePredatorNumber == number)
                {
                    _activePredatorNumber = null;
                    return true;
                }
            }

            if (!predatorHeld)
                _activePredatorNumber = null;

            // Predator key + R: triggers refresh rate cycle or overlay
            if ((predatorHeld || (_predatorRComboDown && isKeyUp)) && vkCode == 0x52)
            {
                if (isKeyDown && _onPredatorRPressed != null && !_predatorRComboDown)
                {
                    _predatorRComboDown = true;
                    _predatorUsedInCombo = true;
                    _suppressPredatorReleaseAction = true;
                    _dashboardDeduplicator?.MarkHidUsedInCombo(now);
                    PreySense.AppLogger.Debug("KeyboardHook: Predator + R overlay shortcut.");
                    SafeInvoke(_onPredatorRPressed);
                }
                else if (isKeyUp)
                {
                    _predatorRComboDown = false;
                }
                return true;
            }

            // Predator key + G: toggles Quick Gaming (Quick Launch / Quick Tuning)
            if (vkCode == VK_G)
            {
                bool wasDown = _gDown;
                _gDown = isKeyDown;
                if (isKeyDown && !wasDown && predatorHeld && _onPredatorGPressed != null)
                {
                    _predatorGComboDown = true;
                    _predatorGUsed = true;
                    _predatorUsedInCombo = true;
                    _suppressPredatorReleaseAction = true;
                    _dashboardDeduplicator?.MarkHidUsedInCombo(now);
                    PreySense.AppLogger.Debug("KeyboardHook: Predator + G Quick Gaming shortcut.");
                    SafeInvoke(_onPredatorGPressed);
                }
                bool consumed = _predatorGComboDown;
                if (isKeyUp)
                    _predatorGComboDown = false;
                return consumed;
            }

            return false;
        }

        private static void SafeInvoke(Action? action)
        {
            try { action?.Invoke(); }
            catch (Exception ex) { PreySense.AppLogger.Error($"Keyboard shortcut callback failed: {ex}"); }
        }

        #region Win32 API Imports

        [StructLayout(LayoutKind.Sequential)]
        private struct KBDLLHOOKSTRUCT
        {
            public uint vkCode;
            public uint scanCode;
            public uint flags;
            public uint time;
            public IntPtr dwExtraInfo;
        }

        [DllImport("user32.dll")]
        private static extern short GetAsyncKeyState(int vk);

        [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
        private static extern IntPtr SetWindowsHookEx(int idHook, LowLevelKeyboardProc lpfn, IntPtr hMod, uint dwThreadId);

        [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
        [return: MarshalAs(UnmanagedType.Bool)]
        private static extern bool UnhookWindowsHookEx(IntPtr hhk);

        [DllImport("user32.dll", CharSet = CharSet.Auto, SetLastError = true)]
        private static extern IntPtr CallNextHookEx(IntPtr hhk, int nCode, IntPtr wParam, IntPtr lParam);

        [DllImport("kernel32.dll", CharSet = CharSet.Auto, SetLastError = true)]
        private static extern IntPtr GetModuleHandle(string? lpModuleName);

        [DllImport("kernel32.dll")]
        private static extern uint GetCurrentThreadId();

        [DllImport("user32.dll")]
        private static extern bool PostThreadMessage(uint idThread, uint msg, IntPtr wParam, IntPtr lParam);

        [DllImport("user32.dll")]
        private static extern bool PeekMessage(out MSG lpMsg, IntPtr hWnd, uint wMsgFilterMin, uint wMsgFilterMax, uint wRemoveMsg);

        [DllImport("user32.dll")]
        private static extern int GetMessage(out MSG lpMsg, IntPtr hWnd, uint wMsgFilterMin, uint wMsgFilterMax);

        [DllImport("user32.dll")]
        private static extern bool TranslateMessage(ref MSG lpMsg);

        [DllImport("user32.dll")]
        private static extern IntPtr DispatchMessage(ref MSG lpMsg);

        private const uint WM_QUIT = 0x0012;

        [StructLayout(LayoutKind.Sequential)]
        private struct MSG
        {
            public IntPtr hwnd;
            public uint message;
            public IntPtr wParam;
            public IntPtr lParam;
            public uint time;
            public int x;
            public int y;
        }

        #endregion

        public void Dispose()
        {
            if (_isDisposed) return;
            _isDisposed = true;
            EndShortcutCapture();

            if (_hookThreadId != 0)
                PostThreadMessage(_hookThreadId, WM_QUIT, IntPtr.Zero, IntPtr.Zero);

            _hookThread?.Join(TimeSpan.FromSeconds(1));
            _dashboardDeduplicator?.CancelKeyboardPress();
            _hookReady.Dispose();
        }
    }
}
