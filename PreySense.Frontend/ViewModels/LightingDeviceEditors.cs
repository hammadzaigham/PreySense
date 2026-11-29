using CommunityToolkit.Mvvm.ComponentModel;
using PreySense.Core.Configuration;
using PreySense.Rgb;

namespace PreySense.Frontend.ViewModels;

public sealed class LightingLedEditor : ObservableObject
{
    public int Index { get; }
    public string Name { get; }
    private string _colorHex;
    public string ColorHex
    {
        get => _colorHex;
        set { if (SetProperty(ref _colorHex, value)) OnPropertyChanged(nameof(ForegroundHex)); }
    }
    public string ForegroundHex => MainViewModel.ContrastForegroundHex(_colorHex);
    public LightingLedEditor(LightingLedInfo led, string colorHex) => (Index, Name, _colorHex) = (led.Index, led.Name, colorHex);
}

public sealed class ModePowerModeColorEditor : ObservableObject
{
    public byte PowerMode { get; }
    public string Name { get; }
    public string DefaultHex { get; }
    private string _colorHex;
    public string ColorHex
    {
        get => _colorHex;
        set
        {
            string normalized = ModeKeyLighting.NormalizeHex(value);
            if (!SetProperty(ref _colorHex, normalized)) return;
            OnPropertyChanged(nameof(ForegroundHex));
        }
    }
    public string ForegroundHex => MainViewModel.ContrastForegroundHex(_colorHex);
    public ModePowerModeColorEditor(byte powerMode, string name, string defaultHex, string colorHex)
    {
        PowerMode = powerMode;
        Name = name;
        DefaultHex = defaultHex;
        _colorHex = ModeKeyLighting.NormalizeHex(colorHex);
    }
}
