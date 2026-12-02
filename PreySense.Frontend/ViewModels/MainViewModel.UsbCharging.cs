using System;
using System.Threading.Tasks;
using PreySense.Core.Configuration;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private int _usbChargingCutoffPercent;
    private bool _usbChargingBusy;
    public bool CanChangeUsbCharging => !_usbChargingBusy;
    public int UsbChargingCutoffPercent => _usbChargingCutoffPercent;

    public async Task SetUsbChargingAsync(int percent)
    {
        if (percent is not (0 or 10 or 20 or 30) || _usbChargingBusy || percent == _usbChargingCutoffPercent) return;
        _usbChargingBusy = true;
        OnPropertyChanged(nameof(CanChangeUsbCharging));
        try
        {
            await Task.Run(() =>
            {
                ApplyUsbChargingCutoff(percent);
                ConfigurationService.Instance.Update(cfg => cfg.Battery.UsbPowerOffChargingCutoffPercent = percent);
            });
            _usbChargingCutoffPercent = percent;
            DiagnosticMessage = "USB power-off charging applied and read back successfully.";
        }
        catch (Exception ex)
        {
            DiagnosticMessage = LocalizationService.Get("USB_Power_Off_Charging") + ": " + ex.Message;
        }
        finally
        {
            _usbChargingBusy = false;
            OnPropertyChanged(nameof(UsbChargingCutoffPercent));
            OnPropertyChanged(nameof(CanChangeUsbCharging));
        }
    }

    private void ApplyUsbChargingCutoff(int percent)
    {
        _hw.SetUsbChargingLevel(percent);
        if (_hw.GetUsbChargingLevel() != percent)
            throw new InvalidOperationException("USB power-off charging readback failed.");
    }
}
