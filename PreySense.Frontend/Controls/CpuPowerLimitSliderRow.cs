using PreySense.Core.Driver;
using System.Windows.Input;

namespace PreySense.Frontend.Controls;

public sealed class CpuPowerLimitSliderRow : SettingSliderRow
{
    private const int PreferredMaximumWatts = 250;
    private bool _loading;
    private int? _watts;

    public CpuPowerLimitSliderRow()
    {
        SmallChange = LargeChange = TickFrequency = SliderSnapStep = 1;
        IsSnapToTickEnabled = true;
        Watts = null;
        DraftValueChanged += (_, e) => UpdateDraft(e.NewValue);
        ValueChanged += (_, e) =>
        {
            if (_loading) return;
            UpdateDraft(e.NewValue);
            WattsCommitted?.Invoke(this, System.EventArgs.Empty);
        };
    }

    public event System.EventHandler? WattsCommitted;

    public bool AllowEmpty { get; set; }

    protected override void OnPreviewKeyDown(KeyEventArgs e)
    {
        base.OnPreviewKeyDown(e);
        if (e.Handled || e.Key != Key.Delete || !AllowEmpty || !_watts.HasValue) return;
        Watts = null;
        WattsCommitted?.Invoke(this, System.EventArgs.Empty);
        e.Handled = true;
    }

    public int? Watts
    {
        get => _watts;
        set
        {
            _loading = true;
            try
            {
                _watts = value;
                Minimum = CpuPowerLimitConfiguration.MinPowerLimitWatts;
                Maximum = System.Math.Clamp(value ?? PreferredMaximumWatts,
                    PreferredMaximumWatts, CpuPowerLimitConfiguration.MaxPowerLimitWatts);
                SetSliderValueFromCode(value ?? Minimum);
                ValueText = value is int watts ? $"{watts} W" : "—";
            }
            finally { _loading = false; }
        }
    }

    private void UpdateDraft(double value)
    {
        if (_loading) return;
        _watts = (int)System.Math.Round(value);
        ValueText = $"{_watts} W";
    }
}
