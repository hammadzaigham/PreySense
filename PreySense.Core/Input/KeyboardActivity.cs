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
        private static readonly bool[] HeldScanSlots = new bool[512];

        public static uint LastKeyTick => unchecked((uint)Volatile.Read(ref _lastKeyTick));
        public static bool HasActiveScanHook => Volatile.Read(ref _activeScanHooks) > 0;
        public static event Action? KeyDown;
        public static event Action<uint, bool>? PhysicalKeyScanDown;

        public static void RegisterScanHook() => Interlocked.Increment(ref _activeScanHooks);
        public static void UnregisterScanHook() => Interlocked.Decrement(ref _activeScanHooks);

        public static void NoteActivity() => Volatile.Write(ref _lastKeyTick, Environment.TickCount);

        public static void NoteKeyDown()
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
        public static void NotePhysicalScanKey(uint scanCode, bool extended, bool isKeyDown)
        {
            const uint AltGrFakeCtrl = 0x21D;
            if (scanCode == AltGrFakeCtrl) return;

            int slot = (int)((scanCode & 0xFFu) | (extended ? 0x100u : 0u));
            if (!isKeyDown)
            {
                HeldScanSlots[slot] = false;
                return;
            }

            if (HeldScanSlots[slot]) return;
            HeldScanSlots[slot] = true;

            var handlers = PhysicalKeyScanDown;
            if (handlers == null) return;
            foreach (Action<uint, bool> subscriber in handlers.GetInvocationList())
            {
                try { subscriber(scanCode & 0xFFu, extended); }
                catch { }
            }
        }
    }
}
