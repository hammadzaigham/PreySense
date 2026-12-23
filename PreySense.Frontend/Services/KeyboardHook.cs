using System.Runtime.InteropServices;
using System.Runtime.Versioning;
using System.Threading;
using PreySense.Core.Hardware;
using PreySense.Core.Configuration;
using HotkeyAction = PreySense.Core.Configuration.HotkeyAction;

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
        private const uint ExtendedKey = 0x01;
        private const uint InjectedKey = 0x10;

        private readonly Action _onPredatorSensePressed;
        private readonly Action<HotkeyAction>? _onPredatorChord;
        private readonly Action? _onModeKeyPressed;
        private readonly Action<int>? _onBrightnessDelta;
        private readonly HidModeKeyWatcher.DashboardActivationDeduplicator? _dashboardDeduplicator;
        private readonly HotkeyCoordinator? _hotkeyCoordinator;
        private readonly LowLevelKeyboardProc _proc;
        private IntPtr _hookId = IntPtr.Zero;
        private Thread? _hookThread;
        private uint _hookThreadId;
        private readonly ManualResetEventSlim _hookReady = new(false);
        private bool _isDisposed;

        private volatile PredatorShortcutKeys _predatorKeys;
        private sealed record ShortcutCapture(bool Predator, Action<KeyboardShortcut> Callback);
        private ShortcutCapture? _captureShortcut;

        private enum KeyState : byte { Up, PassedThrough, Consumed }
        private readonly record struct KeyPress(KeyState State, long LastDown);
        // Use separate slots for normal scan codes, E0 scan codes, and events with only a virtual key.
        private readonly KeyPress[] _keyPresses = new KeyPress[0x300];
        private bool _isPredatorKeyPressed;
        private bool _predatorUsedInCombo;
        private bool _modeKeyDown;
        private bool _brightnessKeyDown;
        private long _predatorDownTick, _modeDownTick, _brightnessDownTick;

        public KeyboardHook(
            Action onPredatorSensePressed,
            Action<HotkeyAction>? onPredatorChord,
            PredatorShortcutKeys predatorKeys,
            Action? onModeKeyPressed = null,
            Action<int>? onBrightnessDelta = null)
            : this(onPredatorSensePressed, onPredatorChord, predatorKeys, onModeKeyPressed,
                onBrightnessDelta, startHook: true, HidModeKeyWatcher.DashboardActivationDeduplicator.Shared,
                HotkeyCoordinator.Shared)
        {
        }

        internal KeyboardHook(
            Action onPredatorSensePressed,
            Action<HotkeyAction>? onPredatorChord = null,
            PredatorShortcutKeys? predatorKeys = null,
            Action? onModeKeyPressed = null,
            Action<int>? onBrightnessDelta = null,
            bool startHook = false,
            HidModeKeyWatcher.DashboardActivationDeduplicator? dashboardDeduplicator = null,
            HotkeyCoordinator? hotkeyCoordinator = null)
        {
            _onPredatorSensePressed = onPredatorSensePressed ?? throw new ArgumentNullException(nameof(onPredatorSensePressed));
            _onPredatorChord = onPredatorChord;
            _predatorKeys = predatorKeys ?? new();
            _onModeKeyPressed = onModeKeyPressed;
            _onBrightnessDelta = onBrightnessDelta;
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
                if (_hookId != IntPtr.Zero)
                    PreySense.Helpers.KeyboardActivity.RegisterScanHook();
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
                PreySense.Helpers.KeyboardActivity.UnregisterScanHook();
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
            return (vkCode is 0xFF or 0x00 or 0x08) && HotkeyCodeTable.IsChassisModeScanCode(scanCode);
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

        private delegate IntPtr LowLevelKeyboardProc(int nCode, IntPtr wParam, IntPtr lParam);

        internal PredatorShortcutKeys PredatorKeys => _predatorKeys;
        internal void UpdatePredatorKeys(PredatorShortcutKeys keys) => _predatorKeys = keys;

        internal bool BeginShortcutCapture(bool predator, Action<KeyboardShortcut> capture)
        {
            if (_isDisposed || _hookId == IntPtr.Zero) return false;
            SetShortcutCapture(predator, capture);
            return true;
        }

        internal void SetShortcutCapture(bool predator, Action<KeyboardShortcut> capture) =>
            Interlocked.Exchange(ref _captureShortcut, new ShortcutCapture(predator, capture));

        internal void EndShortcutCapture() => Interlocked.Exchange(ref _captureShortcut, null);

        private static bool ModifierDown(int vk) => (GetAsyncKeyState(vk) & 0x8000) != 0;

        private bool CaptureShortcut(uint vk)
        {
            var capture = Volatile.Read(ref _captureShortcut);
            if (capture is null || !KeyboardShortcut.IsSupportedKey(vk) ||
                !ReferenceEquals(Interlocked.CompareExchange(ref _captureShortcut, null, capture), capture))
                return false;

            uint modifiers = capture.Predator ? 0 :
                (ModifierDown(0x12) ? 1u : 0u) | (ModifierDown(0x11) ? 2u : 0u) |
                (ModifierDown(0x10) ? 4u : 0u) | (ModifierDown(0x5B) || ModifierDown(0x5C) ? 8u : 0u);
            SafeInvoke(() => capture.Callback(new KeyboardShortcut(modifiers, vk)));
            return true;
        }

        private IntPtr HookCallback(int nCode, IntPtr wParam, IntPtr lParam)
        {
            if (nCode >= 0)
            {
                bool isKeyDown = wParam == (IntPtr)WM_KEYDOWN || wParam == (IntPtr)WM_SYSKEYDOWN;
                bool isKeyUp = wParam == (IntPtr)WM_KEYUP || wParam == (IntPtr)WM_SYSKEYUP;
                if (isKeyDown || isKeyUp)
                {
                    var hookStruct = Marshal.PtrToStructure<KBDLLHOOKSTRUCT>(lParam);
                    if (HandleHookTransition(hookStruct.vkCode, hookStruct.scanCode,
                        isKeyDown, Environment.TickCount64, hookStruct.flags))
                        return (IntPtr)1;
                }
            }
            return CallNextHookEx(_hookId, nCode, wParam, lParam);
        }

        internal bool HandleHookTransition(uint vkCode, uint scanCode, bool down, long now, uint flags = 0)
        {
            if ((flags & InjectedKey) != 0) return false;
            bool consumed = ProcessKeyEvent(vkCode, scanCode, down, !down, now, flags);
            bool extended = (flags & ExtendedKey) != 0;
            if (consumed && IsPredatorKey(vkCode, scanCode, flags))
                Helpers.KeyboardActivity.NotePredatorTransition(down);
            else if (consumed && Helpers.KeyboardActivity.IsBuiltInWakeIsolationActive)
            {
                // Blocked shortcuts never reach Raw Input. Their device is unknown,
                // so light the key without treating it as a built-in wake event.
                Helpers.KeyboardActivity.NotePhysicalScanKey(scanCode, extended, down, vkCode);
            }
            else
                Helpers.KeyboardActivity.NoteKeyboardTransition(scanCode, extended, down, vkCode, fromRawInput: false);
            return consumed;
        }

        private static bool IsPredatorKey(uint vkCode, uint scanCode, uint flags) =>
            scanCode == HotkeyCodeTable.PredatorScanCode && (flags & ExtendedKey) != 0 && vkCode is 0xFF or 0x00;

        internal bool ProcessKeyEvent(uint vkCode, uint scanCode, bool isKeyDown, bool isKeyUp,
            long now, uint flags = 0)
        {
            // Injected events and unidentified virtual keys cannot initiate a physical chord.
            if ((flags & InjectedKey) != 0 || isKeyDown == isKeyUp)
                return false;

            if (_isPredatorKeyPressed &&
                now - _predatorDownTick > HidModeKeyWatcher.DashboardActivationDeduplicator.KeyboardHoldTimeoutMs)
            {
                _dashboardDeduplicator?.CancelKeyboardPress();
                _isPredatorKeyPressed = false;
            }
            if (_modeKeyDown && now - _modeDownTick > 5000)
                _modeKeyDown = false;
            if (_brightnessKeyDown && now - _brightnessDownTick > 5000)
                _brightnessKeyDown = false;

            if (TryGetBrightnessDelta(vkCode, scanCode, out int brightnessDelta) && _onBrightnessDelta != null)
            {
                if (isKeyDown && !_brightnessKeyDown)
                {
                    _brightnessKeyDown = true;
                    _brightnessDownTick = now;
                    if (_hotkeyCoordinator?.TryAcceptBrightness(HotkeyTransportSource.KeyboardHook, brightnessDelta, now) ?? true)
                        SafeInvoke(() => _onBrightnessDelta(brightnessDelta));
                }
                else if (isKeyUp)
                {
                    _brightnessKeyDown = false;
                }
                return true;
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

            // Windows reports E0 75 as make code 75 with LLKHF_EXTENDED. A bare
            // 75 or an ordinary mapped virtual key with that make code is ambiguous.
            if (IsPredatorKey(vkCode, scanCode, flags))
            {
                if (isKeyDown && !_isPredatorKeyPressed)
                {
                    _isPredatorKeyPressed = true;
                    _predatorDownTick = now;
                    _predatorUsedInCombo = false;
                    _dashboardDeduplicator?.KeyboardPressed(now);
                }
                else if (isKeyUp && _isPredatorKeyPressed)
                {
                    _isPredatorKeyPressed = false;
                    bool tap = !_predatorUsedInCombo;
                    if (_dashboardDeduplicator?.KeyboardReleased(now, tap) ?? tap)
                        SafeInvoke(_onPredatorSensePressed);
                }
                return true;
            }

            if (vkCode is 0 or >= 0xFF)
                return false;

            uint keySlot = scanCode is > 0 and <= 0xFF
                ? scanCode + ((flags & ExtendedKey) != 0 ? 0x100u : 0u)
                : 0x200u + vkCode;
            ref var press = ref _keyPresses[keySlot];
            if (isKeyUp)
            {
                bool consumed = press.State == KeyState.Consumed;
                press = default;
                return consumed;
            }

            // A held key that started outside the chord stays with its original input target.
            // A fresh press after inactivity also recovers when Windows dropped the release.
            if (press.State != KeyState.Up &&
                now - press.LastDown <= HidModeKeyWatcher.DashboardActivationDeduplicator.KeyboardHoldTimeoutMs)
            {
                press = press with { LastDown = now };
                return press.State == KeyState.Consumed;
            }

            if (CaptureShortcut(vkCode))
            {
                press = new(KeyState.Consumed, now);
                return true;
            }

            if (_onPredatorChord is { } invoke &&
                (_isPredatorKeyPressed || (_dashboardDeduplicator?.IsHidPressed(now) ?? false)) &&
                _predatorKeys.FindAction(vkCode) is { } action)
            {
                press = new(KeyState.Consumed, now);
                _predatorUsedInCombo = true;
                _dashboardDeduplicator?.MarkHidUsedInCombo(now);
                SafeInvoke(() => invoke(action));
                return true;
            }

            press = new(KeyState.PassedThrough, now);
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
