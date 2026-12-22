using System.Runtime.InteropServices;
using System.Windows.Interop;

namespace PreySense.Frontend.Services;

// Modern Standby can turn the interactive display off and on without a PowerModeChanged event.
internal sealed class SessionDisplayWatcher : IDisposable
{
    private const int WmPowerBroadcast = 0x0218;
    private const int PbtPowerSettingChange = 0x8013;
    private static readonly Guid SessionDisplayStatus = new("2B84C20E-AD23-4DDF-93DB-05FFBD7EFCA5");
    private readonly HwndSource _source;
    private readonly Action<int> _onChange;
    private IntPtr _registration;

    public SessionDisplayWatcher(HwndSource source, Action<int> onChange)
    {
        _source = source;
        _onChange = onChange;
        source.AddHook(WndProc);
        _registration = RegisterPowerSettingNotification(source.Handle, in SessionDisplayStatus, 0);
        if (_registration == IntPtr.Zero)
        {
            AppLogger.Warn($"Session display notification registration failed (error {Marshal.GetLastWin32Error()}).");
            source.RemoveHook(WndProc);
        }
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (msg == WmPowerBroadcast && wParam == PbtPowerSettingChange && lParam != IntPtr.Zero
            && Marshal.PtrToStructure<Guid>(lParam) == SessionDisplayStatus
            && Marshal.ReadInt32(lParam, 16) == sizeof(int))
        {
            // POWERBROADCAST_SETTING contains a GUID, a DWORD byte count and the setting data.
            _onChange(Marshal.ReadInt32(lParam, 20));
        }
        return IntPtr.Zero;
    }

    public void Dispose()
    {
        if (_registration == IntPtr.Zero) return;
        if (!_source.IsDisposed) _source.RemoveHook(WndProc);
        if (!UnregisterPowerSettingNotification(_registration))
            AppLogger.Warn($"Session display notification removal failed (error {Marshal.GetLastWin32Error()}).");
        _registration = IntPtr.Zero;
    }

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr RegisterPowerSettingNotification(IntPtr recipient, in Guid setting, uint flags);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool UnregisterPowerSettingNotification(IntPtr handle);
}
