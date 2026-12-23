using System.Runtime.InteropServices;
using System.Windows.Interop;

namespace PreySense.Frontend.Services;

internal enum SessionPowerEvent { Suspend = 4, ResumeCritical = 6, ResumeInteractive = 7, ResumeAutomatic = 18 }

// Keep both registrations on the dashboard HWND, including while minimized to the tray.
internal sealed class SessionPowerWatcher : IDisposable
{
    private const int WmPowerBroadcast = 0x0218;
    private const int PbtPowerSettingChange = 0x8013;
    private static readonly Guid SessionDisplayStatus = new("2B84C20E-AD23-4DDF-93DB-05FFBD7EFCA5");
    private readonly HwndSource _source;
    private readonly Action<int> _onDisplay;
    private readonly Action<SessionPowerEvent> _onPower;
    private readonly IntPtr _powerRegistration;
    private readonly IntPtr _displayRegistration;
    private bool _disposed;

    public SessionPowerWatcher(HwndSource source, Action<int> onDisplay, Action<SessionPowerEvent> onPower)
    {
        _source = source;
        _onDisplay = onDisplay;
        _onPower = onPower;
        source.AddHook(WndProc);
        // Explicit opt-in for Modern Standby. The top-level HWND still receives
        // standard WM_POWERBROADCAST messages if either registration fails.
        _powerRegistration = RegisterSuspendResumeNotification(source.Handle, 0);
        if (_powerRegistration == IntPtr.Zero)
            AppLogger.Warn($"Suspend/resume registration failed (error {Marshal.GetLastWin32Error()}). Using standard power broadcasts.");
        _displayRegistration = RegisterPowerSettingNotification(source.Handle, in SessionDisplayStatus, 0);
        if (_displayRegistration == IntPtr.Zero)
            AppLogger.Warn($"Session display notification registration failed (error {Marshal.GetLastWin32Error()}).");
    }

    private IntPtr WndProc(IntPtr hwnd, int msg, IntPtr wParam, IntPtr lParam, ref bool handled)
    {
        if (_disposed || msg != WmPowerBroadcast) return IntPtr.Zero;
        var power = (SessionPowerEvent)(int)wParam;
        if (power is SessionPowerEvent.Suspend or SessionPowerEvent.ResumeAutomatic
            or SessionPowerEvent.ResumeInteractive or SessionPowerEvent.ResumeCritical)
            _onPower(power);
        else if (wParam == PbtPowerSettingChange && lParam != IntPtr.Zero
            && Marshal.PtrToStructure<Guid>(lParam) == SessionDisplayStatus
            && Marshal.ReadInt32(lParam, 16) == sizeof(int))
        {
            // POWERBROADCAST_SETTING contains a GUID, a DWORD byte count and the setting data.
            _onDisplay(Marshal.ReadInt32(lParam, 20));
        }
        return IntPtr.Zero;
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        if (!_source.IsDisposed) _source.RemoveHook(WndProc);
        if (_powerRegistration != IntPtr.Zero && !UnregisterSuspendResumeNotification(_powerRegistration))
            AppLogger.Warn($"Suspend/resume notification removal failed (error {Marshal.GetLastWin32Error()}).");
        if (_displayRegistration != IntPtr.Zero && !UnregisterPowerSettingNotification(_displayRegistration))
            AppLogger.Warn($"Session display notification removal failed (error {Marshal.GetLastWin32Error()}).");
    }

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr RegisterSuspendResumeNotification(IntPtr recipient, uint flags);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool UnregisterSuspendResumeNotification(IntPtr handle);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr RegisterPowerSettingNotification(IntPtr recipient, in Guid setting, uint flags);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool UnregisterPowerSettingNotification(IntPtr handle);
}
