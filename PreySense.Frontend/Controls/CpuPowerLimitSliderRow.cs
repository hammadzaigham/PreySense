using PreySense.Core.Driver;
using System.Windows.Input;

namespace PreySense.Frontend.Controls;

public sealed class CpuPowerLimitSliderRow : SettingSliderRow
{
    private bool _loading;
    private int? _watts;

    public CpuPowerLimitSliderRow()
    {
        Minimum = CpuPowerLimitConfiguration.MinPowerLimitWatts;
        Maximum = CpuPowerLimitConfiguration.MaxPowerLimitWatts;
        SmallChange = 1;
        LargeChange = 5;
        TickFrequency = 5;
        SliderSnapStep = 5;
        StepIncrement = 1;
        ShowStepper = true;
        AllowNumericInput = true;
        Unit = "W";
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

    protected override bool IsNumericValueEmpty => !_watts.HasValue;

    protected override bool CanClearNumericInput => AllowEmpty;

    protected override void OnNumericInputCleared()
    {
        if (!AllowEmpty || !_watts.HasValue) return;
        Watts = null;
        WattsCommitted?.Invoke(this, System.EventArgs.Empty);
    }

    protected override void OnPreviewKeyDown(KeyEventArgs e)
    {
        base.OnPreviewKeyDown(e);
        if (e.Handled || e.Key != Key.Delete || !AllowEmpty || !_watts.HasValue) return;
        if (e.OriginalSource is System.Windows.Controls.TextBox) return;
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
                int? clamped = value is int raw ? CpuPowerLimitConfiguration.ClampPl1Watts(raw) : null;
                _watts = clamped;
                Minimum = CpuPowerLimitConfiguration.MinPowerLimitWatts;
                Maximum = CpuPowerLimitConfiguration.MaxPowerLimitWatts;
                SetSliderValueFromCode(clamped ?? Minimum);
                ValueText = clamped is int watts ? $"{watts} W" : "—";
                RefreshNumericInputText();
            }
            finally { _loading = false; }
        }
    }

    private void UpdateDraft(double value)
    {
        if (_loading) return;
        _watts = CpuPowerLimitConfiguration.ClampPl1Watts((int)System.Math.Round(value));
        ValueText = $"{_watts} W";
        RefreshNumericInputText();
    }
}
