using System;
using PreySense.Core.Services;
using System.Globalization;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;

namespace PreySense.Frontend.Controls
{
    public partial class SettingValueRow : UserControl
    {
        private bool _syncingText;
        private bool _committingFromEnter;
        public bool AllowEmpty { get; set; }
        private bool _isTemperature;

        // Value, bounds, step and events always use Celsius; only the text box uses the display unit.
        public bool IsTemperature
        {
            get => _isTemperature;
            set
            {
                _isTemperature = value;
                if (value) Unit = TemperatureDisplay.Current.Unit;
                SyncTextFromValue();
            }
        }
        public string UnavailableText { get; set; } = string.Empty;

        public SettingValueRow()
        {
            InitializeComponent();
            InnerValueBox.LostFocus += (_, _) =>
            {
                if (_committingFromEnter) return;
                CommitText(notify: true);
            };
            InnerValueBox.KeyDown += OnValueKeyDown;
            InnerValueBox.TextChanged += OnTextChanged;
            Loaded += (_, _) => SyncTextFromValue();
        }

        public static readonly DependencyProperty UnitWidthProperty =
            DependencyProperty.Register(nameof(UnitWidth), typeof(double), typeof(SettingValueRow),
                new PropertyMetadata(double.NaN));

        public double UnitWidth
        {
            get => (double)GetValue(UnitWidthProperty);
            set => SetValue(UnitWidthProperty, value);
        }

        public static readonly DependencyProperty IsValueEnabledProperty =
            DependencyProperty.Register(nameof(IsValueEnabled), typeof(bool), typeof(SettingValueRow),
                new PropertyMetadata(true));

        public bool IsValueEnabled
        {
            get => (bool)GetValue(IsValueEnabledProperty);
            set => SetValue(IsValueEnabledProperty, value);
        }

        public static readonly DependencyProperty CommitOnTextChangedProperty =
            DependencyProperty.Register(nameof(CommitOnTextChanged), typeof(bool), typeof(SettingValueRow),
                new PropertyMetadata(true));

        public bool CommitOnTextChanged
        {
            get => (bool)GetValue(CommitOnTextChangedProperty);
            set => SetValue(CommitOnTextChangedProperty, value);
        }

        public event EventHandler? ValueCommitted;

        public static readonly DependencyProperty TitleProperty =
            DependencyProperty.Register(
                nameof(Title),
                typeof(string),
                typeof(SettingValueRow),
                new PropertyMetadata(string.Empty));

        public string Title
        {
            get => (string)GetValue(TitleProperty);
            set => SetValue(TitleProperty, value);
        }

        public static readonly DependencyProperty ValueProperty =
            DependencyProperty.Register(
                nameof(Value),
                typeof(double),
                typeof(SettingValueRow),
                new FrameworkPropertyMetadata(0d, FrameworkPropertyMetadataOptions.BindsTwoWayByDefault, OnValueChanged));

        public double Value
        {
            get => (double)GetValue(ValueProperty);
            set => SetValue(ValueProperty, value);
        }

        public static readonly DependencyProperty MinimumProperty =
            DependencyProperty.Register(
                nameof(Minimum),
                typeof(double),
                typeof(SettingValueRow),
                new PropertyMetadata(double.NaN));

        public double Minimum
        {
            get => (double)GetValue(MinimumProperty);
            set => SetValue(MinimumProperty, value);
        }

        public static readonly DependencyProperty MaximumProperty =
            DependencyProperty.Register(
                nameof(Maximum),
                typeof(double),
                typeof(SettingValueRow),
                new PropertyMetadata(double.NaN));

        public double Maximum
        {
            get => (double)GetValue(MaximumProperty);
            set => SetValue(MaximumProperty, value);
        }

        public static readonly DependencyProperty DecimalPlacesProperty =
            DependencyProperty.Register(
                nameof(DecimalPlaces),
                typeof(int),
                typeof(SettingValueRow),
                new PropertyMetadata(0, OnDisplayFormatChanged));

        public int DecimalPlaces
        {
            get => (int)GetValue(DecimalPlacesProperty);
            set => SetValue(DecimalPlacesProperty, value);
        }

        public static readonly DependencyProperty UnitProperty =
            DependencyProperty.Register(
                nameof(Unit),
                typeof(string),
                typeof(SettingValueRow),
                new PropertyMetadata("W"));

        public string Unit
        {
            get => (string)GetValue(UnitProperty);
            set => SetValue(UnitProperty, value);
        }

        public static readonly DependencyProperty ValueAutomationIdProperty =
            DependencyProperty.Register(
                nameof(ValueAutomationId),
                typeof(string),
                typeof(SettingValueRow),
                new PropertyMetadata(string.Empty));

        public string ValueAutomationId
        {
            get => (string)GetValue(ValueAutomationIdProperty);
            set => SetValue(ValueAutomationIdProperty, value);
        }

        public static readonly DependencyProperty StepIncrementProperty =
            DependencyProperty.Register(
                nameof(StepIncrement),
                typeof(double),
                typeof(SettingValueRow),
                new PropertyMetadata(0d));

        public double StepIncrement
        {
            get => (double)GetValue(StepIncrementProperty);
            set => SetValue(StepIncrementProperty, value);
        }

        public static readonly DependencyProperty ShowStepperProperty =
            DependencyProperty.Register(
                nameof(ShowStepper),
                typeof(bool),
                typeof(SettingValueRow),
                new PropertyMetadata(false, OnShowStepperChanged));

        public bool ShowStepper
        {
            get => (bool)GetValue(ShowStepperProperty);
            set => SetValue(ShowStepperProperty, value);
        }

        private static void OnShowStepperChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
        {
            var row = (SettingValueRow)d;
            if (row.StepperPanel != null)
                row.StepperPanel.Visibility = (bool)e.NewValue ? Visibility.Visible : Visibility.Collapsed;
        }

        private void StepUp_Click(object sender, RoutedEventArgs e) => StepBy(1);
        private void StepDown_Click(object sender, RoutedEventArgs e) => StepBy(-1);

        private void StepBy(int direction)
        {
            double step = StepIncrement > 0 ? StepIncrement : 1d;
            double current = double.IsFinite(Value)
                ? Value
                : (double.IsFinite(Minimum) ? Minimum : 0d);
            double raw = double.IsFinite(Value) ? current + direction * step : current;
            double next = Clamp(SnapToStep(raw));
            SetCurrentValue(ValueProperty, next);
            SyncTextFromValue();
            ValueCommitted?.Invoke(this, EventArgs.Empty);
        }

        private double SnapToStep(double value)
        {
            if (StepIncrement <= 0 || double.IsNaN(value) || double.IsInfinity(value))
                return value;
            return Math.Round(value / StepIncrement, MidpointRounding.AwayFromZero) * StepIncrement;
        }

        private static void OnValueChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
        {
            var row = (SettingValueRow)d;
            double clamped = row.Clamp((double)e.NewValue);
            if (Math.Abs(clamped - (double)e.NewValue) > 0.0001)
            {
                row.SetCurrentValue(ValueProperty, clamped);
                return;
            }

            row.SyncTextFromValue();
        }

        private static void OnDisplayFormatChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
        {
            ((SettingValueRow)d).SyncTextFromValue();
        }

        private void OnValueKeyDown(object sender, KeyEventArgs e)
        {
            if (e.Key != Key.Enter)
                return;
            _committingFromEnter = true;
            try
            {
                CommitText(notify: true);
                Keyboard.ClearFocus();
            }
            finally { _committingFromEnter = false; }
            e.Handled = true;
        }

        private void OnTextChanged(object sender, TextChangedEventArgs e)
        {
            if (_syncingText || !CommitOnTextChanged)
                return;
            if (!TryParse(InnerValueBox.Text, out double parsed))
                return;
            if (!IsInRange(parsed))
                return;
            if (Math.Abs(Value - parsed) <= 0.0001)
                return;
            SetCurrentValue(ValueProperty, parsed);
            ValueCommitted?.Invoke(this, EventArgs.Empty);
        }

        public void CommitText(bool notify = true)
        {
            if (AllowEmpty && string.IsNullOrWhiteSpace(InnerValueBox.Text))
            {
                SetCurrentValue(ValueProperty, double.NaN);
                if (notify) ValueCommitted?.Invoke(this, EventArgs.Empty);
                return;
            }
            if (!TryParse(InnerValueBox.Text, out double parsed))
            {
                if (AllowEmpty) SetCurrentValue(ValueProperty, double.NaN);
                SyncTextFromValue();
                return;
            }
            SetCurrentValue(ValueProperty, Clamp(SnapToStep(parsed)));
            SyncTextFromValue();
            if (notify)
                ValueCommitted?.Invoke(this, EventArgs.Empty);
        }

        private void SyncTextFromValue()
        {
            if (InnerValueBox == null)
                return;
            string formatted = double.IsFinite(Value) ? Format(Value) : UnavailableText;
            if (InnerValueBox.Text == formatted)
                return;
            _syncingText = true;
            InnerValueBox.Text = formatted;
            _syncingText = false;
        }

        private bool IsInRange(double value)
        {
            if (double.IsFinite(Minimum) && value < Minimum)
                return false;
            if (double.IsFinite(Maximum) && value > Maximum)
                return false;
            return true;
        }

        private double Clamp(double value)
        {
            if (AllowEmpty && double.IsNaN(value)) return value;
            if (double.IsNaN(value) || double.IsInfinity(value))
                value = double.IsFinite(Minimum) ? Minimum : 0;
            if (double.IsFinite(Minimum))
                value = Math.Max(Minimum, value);
            if (double.IsFinite(Maximum))
                value = Math.Min(Maximum, value);
            return value;
        }

        private bool TryParse(string? text, out double value)
        {
            bool parsed = double.TryParse(text, NumberStyles.Float, CultureInfo.CurrentCulture, out value)
                || double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out value);
            if (parsed && IsTemperature)
            {
                if (!double.IsFinite(value)) return false;
                // Round to a whole hardware Celsius step before applying the existing bounds.
                value = Math.Round(TemperatureDisplay.Current.ToCelsius(value), MidpointRounding.AwayFromZero);
            }
            return parsed;
        }

        private string Format(double value)
        {
            if (AllowEmpty && double.IsNaN(value)) return string.Empty;
            if (IsTemperature) return TemperatureDisplay.Current.FormatNumber(value);
            int places = Math.Clamp(DecimalPlaces, 0, 6);
            if (places == 0)
            {
                if (Math.Abs(value - Math.Round(value)) < 0.0001)
                    return Math.Round(value).ToString(CultureInfo.CurrentCulture);
                return value.ToString("0.#", CultureInfo.CurrentCulture);
            }

            return value.ToString("0." + new string('0', places), CultureInfo.CurrentCulture);
        }
    }
}
