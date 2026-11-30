using System;
using System.Threading.Tasks;
using PreySense.Core.Hardware;
using PreySense.Frontend.Services;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private int _adapterPowerLimitPresetIndex = 1; // 0 = 180W, 1 = 230W (default), 2 = 330W
    private int? _adapterPowerLimitRequestedWatts;
    private int? _adapterPowerLimitReadbackWatts;
    private byte? _adapterPowerLimitReadbackCode;
    private bool _isAdapterPowerLimitAvailable;
    private bool _adapterPowerLimitBusy;
    private string _adapterPowerLimitStatus = string.Empty;

    internal Func<AdapterPowerLimitService>? AdapterPowerLimitServiceFactory { get; set; }

    private AdapterPowerLimitService CreateAdapterPowerLimitService() =>
        AdapterPowerLimitServiceFactory?.Invoke() ?? new AdapterPowerLimitService();

    public int AdapterPowerLimitPresetIndex => _adapterPowerLimitPresetIndex;
    public int? AdapterPowerLimitRequestedWatts => _adapterPowerLimitRequestedWatts;
    public int? AdapterPowerLimitReadbackWatts => _adapterPowerLimitReadbackWatts;
    public byte? AdapterPowerLimitReadbackCode => _adapterPowerLimitReadbackCode;
    public bool IsAdapterPowerLimitAvailable => _isAdapterPowerLimitAvailable;
    public bool CanChangeAdapterPowerLimit => _isAdapterPowerLimitAvailable && !_adapterPowerLimitBusy;
    public bool IsAdapterPowerLimit330WSelected => _adapterPowerLimitPresetIndex == 2;
    public string AdapterPowerLimitStatus => LocalizationService.Translate(_adapterPowerLimitStatus);

    public string AdapterPowerLimitValueText
    {
        get
        {
            int watts = AdapterPowerLimitService.PresetIndexToWatts(Math.Clamp(_adapterPowerLimitPresetIndex, 0, 2));
            return watts == AdapterPowerLimitService.FactoryDefaultWatts
                ? $"{watts} W (Default)"
                : watts == AdapterPowerLimitService.Preset330WWatts
                    ? $"{watts} W (Experimental)"
                    : $"{watts} W";
        }
    }

    public string AdapterPowerLimitReadbackText
    {
        get
        {
            string readback = _adapterPowerLimitReadbackWatts.HasValue && _adapterPowerLimitReadbackCode.HasValue
                ? $"{_adapterPowerLimitReadbackWatts.Value} W (0x{_adapterPowerLimitReadbackCode.Value:X2})"
                : _adapterPowerLimitReadbackCode.HasValue
                    ? $"0x{_adapterPowerLimitReadbackCode.Value:X2}"
                    : "—";

            string requested = _adapterPowerLimitRequestedWatts.HasValue
                ? $"{_adapterPowerLimitRequestedWatts.Value} W"
                : "Default (230 W)";

            return $"Applied / Readback: {readback} • Requested: {requested}";
        }
    }

    public string AdapterPowerLimitWarningText =>
        "Experimental: PHN16S-71 SKU spec is 230 W (19.5 V, 11.8 A). Selecting 330 W (~16.9 A) exceeds the factory power supply rating and has not been validated under sustained load.";

    internal void LoadAdapterPowerLimitFromConfig(int? watts)
    {
        _adapterPowerLimitRequestedWatts = watts is int w && AdapterPowerLimitService.IsSupportedWatts(w) ? w : null;
        int effectiveWatts = _adapterPowerLimitRequestedWatts ?? AdapterPowerLimitService.FactoryDefaultWatts;
        SetAdapterPowerLimitPresetIndexCore(AdapterPowerLimitService.WattsToPresetIndex(effectiveWatts));
        OnPropertyChanged(nameof(AdapterPowerLimitRequestedWatts));
        OnPropertyChanged(nameof(AdapterPowerLimitReadbackText));
    }

    public void PreviewAdapterPowerLimitPresetIndex(int index)
    {
        int clamped = Math.Clamp(index, 0, 2);
        if (clamped == _adapterPowerLimitPresetIndex) return;
        SetAdapterPowerLimitPresetIndexCore(clamped);
    }

    public async Task RefreshAdapterPowerLimitAsync()
    {
        if (_disposed) return;
        _adapterPowerLimitBusy = true;
        OnPropertyChanged(nameof(CanChangeAdapterPowerLimit));

        try
        {
            var result = await Task.Run(() =>
            {
                var service = CreateAdapterPowerLimitService();
                bool available = service.CheckCapability(out string capStatus);
                var read = available
                    ? service.ReadPreset()
                    : new AdapterPowerLimitReadResult(false, null, null, capStatus);
                return (available, capStatus, read);
            });

            if (_disposed) return;

            _isAdapterPowerLimitAvailable = result.available;
            _adapterPowerLimitReadbackCode = result.read.RawCode;
            _adapterPowerLimitReadbackWatts = result.read.Watts;
            _adapterPowerLimitStatus = result.read.Success ? string.Empty : result.read.Status;

            if (result.read.Watts is int readWatts && AdapterPowerLimitService.IsSupportedWatts(readWatts))
            {
                SetAdapterPowerLimitPresetIndexCore(AdapterPowerLimitService.WattsToPresetIndex(readWatts));
            }
            else if (_adapterPowerLimitRequestedWatts is int reqWatts && AdapterPowerLimitService.IsSupportedWatts(reqWatts))
            {
                SetAdapterPowerLimitPresetIndexCore(AdapterPowerLimitService.WattsToPresetIndex(reqWatts));
            }
            else
            {
                SetAdapterPowerLimitPresetIndexCore(1);
            }
        }
        catch (Exception ex)
        {
            if (_disposed) return;
            _isAdapterPowerLimitAvailable = false;
            _adapterPowerLimitStatus = ex.Message;
        }
        finally
        {
            _adapterPowerLimitBusy = false;
            RaiseAdapterPowerLimitProperties();
        }
    }

    public Task SetAdapterPowerLimitPresetIndexAsync(int index)
    {
        int clamped = Math.Clamp(index, 0, 2);
        int watts = AdapterPowerLimitService.PresetIndexToWatts(clamped);
        return SetAdapterPowerLimitWattsAsync(watts);
    }

    public async Task SetAdapterPowerLimitWattsAsync(int watts)
    {
        if (_disposed || _adapterPowerLimitBusy || !AdapterPowerLimitService.IsSupportedWatts(watts))
            return;

        _adapterPowerLimitBusy = true;
        _adapterPowerLimitRequestedWatts = watts;
        SetAdapterPowerLimitPresetIndexCore(AdapterPowerLimitService.WattsToPresetIndex(watts));
        OnPropertyChanged(nameof(CanChangeAdapterPowerLimit));
        OnPropertyChanged(nameof(AdapterPowerLimitRequestedWatts));
        OnPropertyChanged(nameof(AdapterPowerLimitReadbackText));

        try
        {
            var result = await Task.Run(() =>
            {
                var service = CreateAdapterPowerLimitService();
                var apply = service.ApplyPreset(watts);
                if (apply.Success)
                {
                    TuningStore.Update(cfg => cfg.Tuning.AdapterPowerLimitWatts = watts);
                }
                return apply;
            });

            if (_disposed) return;

            _adapterPowerLimitReadbackCode = result.ReadbackCode;
            _adapterPowerLimitReadbackWatts = result.ReadbackWatts;
            _adapterPowerLimitStatus = result.Success ? string.Empty : result.Status;

            if (result.Success && result.ReadbackWatts is int readWatts && AdapterPowerLimitService.IsSupportedWatts(readWatts))
            {
                SetAdapterPowerLimitPresetIndexCore(AdapterPowerLimitService.WattsToPresetIndex(readWatts));
                DiagnosticMessage = result.Status;
            }
            else
            {
                int fallbackWatts = _adapterPowerLimitReadbackWatts is int rb && AdapterPowerLimitService.IsSupportedWatts(rb)
                    ? rb
                    : AdapterPowerLimitService.FactoryDefaultWatts;
                SetAdapterPowerLimitPresetIndexCore(AdapterPowerLimitService.WattsToPresetIndex(fallbackWatts));
                DiagnosticMessage = result.Status;
            }
        }
        catch (Exception ex)
        {
            if (_disposed) return;
            _adapterPowerLimitStatus = ex.Message;
            DiagnosticMessage = $"Adapter power limit update failed: {ex.Message}";
        }
        finally
        {
            _adapterPowerLimitBusy = false;
            RaiseAdapterPowerLimitProperties();
        }
    }

    private void SetAdapterPowerLimitPresetIndexCore(int index)
    {
        _adapterPowerLimitPresetIndex = Math.Clamp(index, 0, 2);
        OnPropertyChanged(nameof(AdapterPowerLimitPresetIndex));
        OnPropertyChanged(nameof(AdapterPowerLimitValueText));
        OnPropertyChanged(nameof(IsAdapterPowerLimit330WSelected));
    }

    private void RaiseAdapterPowerLimitProperties()
    {
        OnPropertyChanged(nameof(IsAdapterPowerLimitAvailable));
        OnPropertyChanged(nameof(CanChangeAdapterPowerLimit));
        OnPropertyChanged(nameof(AdapterPowerLimitPresetIndex));
        OnPropertyChanged(nameof(AdapterPowerLimitValueText));
        OnPropertyChanged(nameof(AdapterPowerLimitRequestedWatts));
        OnPropertyChanged(nameof(AdapterPowerLimitReadbackWatts));
        OnPropertyChanged(nameof(AdapterPowerLimitReadbackCode));
        OnPropertyChanged(nameof(AdapterPowerLimitReadbackText));
        OnPropertyChanged(nameof(IsAdapterPowerLimit330WSelected));
        OnPropertyChanged(nameof(AdapterPowerLimitStatus));
    }
}
