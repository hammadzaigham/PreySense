using System.Threading;

namespace PreySense.Helpers
{
    /// <summary>
    /// Last real key-down. Mouse movement and clicks do not update it.
    /// </summary>
    public static class KeyboardActivity
    {
        private const long HoldRecoveryTimeoutMs = 5000;
        private static int _lastKeyTick = Environment.TickCount;
        private static int _activeScanHooks;
        private static volatile bool _builtInWakeIsolationActive;
        // Stores (TickCount64 | 1) while a physical scan slot is held so a missed key-up recovers.
        private static readonly long[] HeldScanSlotTicks = new long[768];

        public static uint LastKeyTick => unchecked((uint)Volatile.Read(ref _lastKeyTick));
        public static bool HasActiveScanHook => Volatile.Read(ref _activeScanHooks) > 0;
        public static bool IsBuiltInWakeIsolationActive => _builtInWakeIsolationActive;
        public static event Action? KeyDown;
        public static event Action<uint, bool, uint>? BuiltInKeyDownDetails;
        public static event Action<uint, bool>? PhysicalKeyScanDown;
        public static event Action<uint, bool, uint>? PhysicalKeyEventDown;

        public static void RegisterScanHook() => Interlocked.Increment(ref _activeScanHooks);
        public static void UnregisterScanHook() => Interlocked.Decrement(ref _activeScanHooks);

        public static void SetBuiltInWakeIsolationActive(bool active)
        {
            if (_builtInWakeIsolationActive == active) return;
            _builtInWakeIsolationActive = active;
            ResetHeldScanKeys();
        }

        // Use one make/break stream. Windows delivers the same press to both the low-level
        // hook and Raw Input. Only the idle timer needs the originating device's identity.
        public static void NoteKeyboardTransition(uint scanCode, bool extended, bool isKeyDown, uint vkCode,
            bool fromRawInput, bool builtIn = false)
        {
            if (fromRawInput != _builtInWakeIsolationActive) return;

            // Deliver to the current subscriber before waking. When idle it is unbound,
            // and the wake handler owns this first press even if the worker rebinds immediately.
            NotePhysicalScanKey(scanCode, extended, isKeyDown, vkCode);
            if (isKeyDown && (!fromRawInput || builtIn))
                NoteBuiltInKeyDown(scanCode, extended, vkCode);
        }

        public static void ResetHeldScanKeys()
        {
            for (int i = 0; i < HeldScanSlotTicks.Length; i++)
                Volatile.Write(ref HeldScanSlotTicks[i], 0);
        }

        public static void NoteActivity() => Volatile.Write(ref _lastKeyTick, Environment.TickCount);

        public static void NoteKeyDown() => NoteKeyDown(0, false, 0);

        public static void NoteKeyDown(uint scanCode, bool extended, uint vkCode)
        {
            if (_builtInWakeIsolationActive)
                return;
            NoteBuiltInKeyDown(scanCode, extended, vkCode);
        }

        public static void NoteBuiltInKeyDown() => NoteBuiltInKeyDown(0, false, 0);

        public static void NoteBuiltInKeyDown(uint scanCode, bool extended, uint vkCode)
        {
            NoteActivity();
            if (scanCode != 0 || vkCode != 0)
            {
                var detailHandlers = BuiltInKeyDownDetails;
                if (detailHandlers != null)
                {
                    foreach (Action<uint, bool, uint> subscriber in detailHandlers.GetInvocationList())
                    {
                        try { subscriber(scanCode & 0xFFu, extended, vkCode); }
                        catch { }
                    }
                }
            }

            var handlers = KeyDown;
            if (handlers != null)
            {
                foreach (Action subscriber in handlers.GetInvocationList())
                {
                    try { subscriber(); }
                    catch { }
                }
            }
        }

        /// <summary>
        /// Broadcasts physical scan-code transitions (never characters or typed text)
        /// for reactive lighting overlays, suppressing OS auto-repeat.
        /// </summary>
        public static void NotePhysicalScanKey(uint scanCode, bool extended, bool isKeyDown, uint vkCode = 0)
        {
            const uint AltGrFakeCtrl = 0x21D;
            if (scanCode == AltGrFakeCtrl) return;

            uint maskedScan = scanCode & 0xFFu;
            int slot = maskedScan != 0
                ? (int)(maskedScan | (extended ? 0x100u : 0u))
                : 0x200 + (int)(vkCode & 0xFFu);
            if (!isKeyDown)
            {
                Volatile.Write(ref HeldScanSlotTicks[slot], 0);
                return;
            }

            long now = Environment.TickCount64 | 1L;
            long heldAt = Volatile.Read(ref HeldScanSlotTicks[slot]);
            if (heldAt != 0 && unchecked(now - heldAt) <= HoldRecoveryTimeoutMs)
            {
                Volatile.Write(ref HeldScanSlotTicks[slot], now);
                return;
            }
            Volatile.Write(ref HeldScanSlotTicks[slot], now);

            if (maskedScan != 0)
            {
                var scanHandlers = PhysicalKeyScanDown;
                if (scanHandlers != null)
                {
                    foreach (Action<uint, bool> subscriber in scanHandlers.GetInvocationList())
                    {
                        try { subscriber(maskedScan, extended); }
                        catch { }
                    }
                }
            }

            var eventHandlers = PhysicalKeyEventDown;
            if (eventHandlers != null)
            {
                foreach (Action<uint, bool, uint> subscriber in eventHandlers.GetInvocationList())
                {
                    try { subscriber(maskedScan, extended, vkCode); }
                    catch { }
                }
            }
        }
    }
}
