using System.Threading;

namespace PreySense.Helpers
{
    /// <summary>
    /// Last real key-down. Mouse movement and clicks do not update it.
    /// </summary>
    public static class KeyboardActivity
    {
        private static int _lastKeyTick = Environment.TickCount;
        private static int _activeScanHooks;
        private static volatile bool _builtInWakeIsolationActive;
        private static readonly bool[] HeldScanSlots = new bool[768];

        public static uint LastKeyTick => unchecked((uint)Volatile.Read(ref _lastKeyTick));
        public static bool HasActiveScanHook => Volatile.Read(ref _activeScanHooks) > 0;
        public static bool IsBuiltInWakeIsolationActive => _builtInWakeIsolationActive;
        public static event Action? KeyDown;
        public static event Action<uint, bool>? PhysicalKeyScanDown;
        public static event Action<uint, bool, uint>? PhysicalKeyEventDown;

        public static void RegisterScanHook() => Interlocked.Increment(ref _activeScanHooks);
        public static void UnregisterScanHook() => Interlocked.Decrement(ref _activeScanHooks);

        public static void SetBuiltInWakeIsolationActive(bool active) => _builtInWakeIsolationActive = active;

        public static void NoteActivity() => Volatile.Write(ref _lastKeyTick, Environment.TickCount);

        public static void NoteKeyDown()
        {
            if (_builtInWakeIsolationActive)
                return;
            NoteBuiltInKeyDown();
        }

        public static void NoteBuiltInKeyDown()
        {
            NoteActivity();
            var handlers = KeyDown;
            if (handlers == null) return;
            foreach (Action subscriber in handlers.GetInvocationList())
            {
                try { subscriber(); }
                catch { }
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
                HeldScanSlots[slot] = false;
                return;
            }

            if (HeldScanSlots[slot]) return;
            HeldScanSlots[slot] = true;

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
