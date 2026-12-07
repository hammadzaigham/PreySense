using System.Windows;
using System.Windows.Controls;

namespace PreySense.Frontend.Controls
{
    public partial class SettingSliderRow : UserControl
    {
        public static readonly DependencyProperty InputAutomationIdProperty = DependencyProperty.Register(
            nameof(InputAutomationId), typeof(string), typeof(SettingSliderRow), new PropertyMetadata(string.Empty));

        public string InputAutomationId
        {
            get => (string)GetValue(InputAutomationIdProperty);
            set => SetValue(InputAutomationIdProperty, value);
        }

        public static readonly DependencyProperty MinimumLabelProperty = DependencyProperty.Register(
            nameof(MinimumLabel), typeof(string), typeof(SettingSliderRow), new PropertyMetadata(string.Empty));

        public string MinimumLabel
        {
            get => (string)GetValue(MinimumLabelProperty);
            set => SetValue(MinimumLabelProperty, value);
        }

        public static readonly DependencyProperty MaximumLabelProperty = DependencyProperty.Register(
            nameof(MaximumLabel), typeof(string), typeof(SettingSliderRow), new PropertyMetadata(string.Empty));

        public string MaximumLabel
        {
            get => (string)GetValue(MaximumLabelProperty);
            set => SetValue(MaximumLabelProperty, value);
        }

        public static readonly DependencyProperty StateTextProperty = DependencyProperty.Register(
            nameof(StateText), typeof(string), typeof(SettingSliderRow), new PropertyMetadata(string.Empty));

        public string StateText
        {
            get => (string)GetValue(StateTextProperty);
            set => SetValue(StateTextProperty, value);
        }

        public static readonly DependencyProperty IsOverriddenProperty = DependencyProperty.Register(
            nameof(IsOverridden), typeof(bool), typeof(SettingSliderRow), new PropertyMetadata(false));

        public bool IsOverridden
        {
            get => (bool)GetValue(IsOverriddenProperty);
            set => SetValue(IsOverriddenProperty, value);
        }

        public static readonly DependencyProperty CanResetProperty = DependencyProperty.Register(
            nameof(CanReset), typeof(bool), typeof(SettingSliderRow), new PropertyMetadata(false));

        public bool CanReset
        {
            get => (bool)GetValue(CanResetProperty);
            set => SetValue(CanResetProperty, value);
        }

        public static readonly DependencyProperty ResetToolTipProperty = DependencyProperty.Register(
            nameof(ResetToolTip), typeof(string), typeof(SettingSliderRow), new PropertyMetadata(string.Empty));

        public string ResetToolTip
        {
            get => (string)GetValue(ResetToolTipProperty);
            set => SetValue(ResetToolTipProperty, value);
        }

        public static readonly DependencyProperty ResetAutomationIdProperty = DependencyProperty.Register(
            nameof(ResetAutomationId), typeof(string), typeof(SettingSliderRow), new PropertyMetadata(string.Empty));

        public string ResetAutomationId
        {
            get => (string)GetValue(ResetAutomationIdProperty);
            set => SetValue(ResetAutomationIdProperty, value);
        }

        public static readonly DependencyProperty ZeroValueTextProperty = DependencyProperty.Register(
            nameof(ZeroValueText), typeof(string), typeof(SettingSliderRow), new PropertyMetadata(string.Empty));

        public string ZeroValueText
        {
            get => (string)GetValue(ZeroValueTextProperty);
            set => SetValue(ZeroValueTextProperty, value);
        }

        public event EventHandler? ResetRequested;

        private void Reset_Click(object sender, RoutedEventArgs e) =>
            ResetRequested?.Invoke(this, EventArgs.Empty);

        public SettingSliderRow()
        {
            InitializeComponent();
            SyncInnerSliderSnap();
            Services.SliderDebounce.AddDraftValueChangedHandler(InnerSlider, InnerSlider_DraftValueChanged);
        }

        public static readonly DependencyProperty TitleProperty =
            DependencyProperty.Register(
                nameof(Title),
                typeof(string),
                typeof(SettingSliderRow),
                new PropertyMetadata(string.Empty));

        public string Title
        {
            get => (string)GetValue(TitleProperty);
            set => SetValue(TitleProperty, value);
        }

        public static readonly DependencyProperty ValueTextProperty =
            DependencyProperty.Register(
                nameof(ValueText),
                typeof(string),
                typeof(SettingSliderRow),
                new PropertyMetadata(string.Empty));

        public string ValueText
        {
            get => (string)GetValue(ValueTextProperty);
            set => SetValue(ValueTextProperty, value);
        }

        public static readonly DependencyProperty ValueProperty =
            DependencyProperty.Register(
                nameof(Value),
                typeof(double),
                typeof(SettingSliderRow),
                new FrameworkPropertyMetadata(0.0, FrameworkPropertyMetadataOptions.BindsTwoWayByDefault, OnValueChanged));

        private bool _updatingSliderFromCode;

        protected void SetSliderValueFromCode(double value)
        {
            _updatingSliderFromCode = true;
            try { SetCurrentValue(ValueProperty, value); }
            finally
            {
                Services.SliderDebounce.Cancel(InnerSlider);
                _updatingSliderFromCode = false;
            }
        }

        private static void OnValueChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
        {
            var row = (SettingSliderRow)d;
            double next = (double)e.NewValue;
            if (row.InnerSlider != null && Math.Abs(row.InnerSlider.Value - next) > 0.0001)
                row.InnerSlider.SetCurrentValue(System.Windows.Controls.Primitives.RangeBase.ValueProperty, next);
            row.SyncNumericInputText();
        }

        public double Value
        {
            get => (double)GetValue(ValueProperty);
            set => SetValue(ValueProperty, value);
        }

        public static readonly DependencyProperty MinimumProperty =
            DependencyProperty.Register(
                nameof(Minimum),
                typeof(double),
                typeof(SettingSliderRow),
                new PropertyMetadata(0.0));

        public double Minimum
        {
            get => (double)GetValue(MinimumProperty);
            set => SetValue(MinimumProperty, value);
        }

        public static readonly DependencyProperty MaximumProperty =
            DependencyProperty.Register(
                nameof(Maximum),
                typeof(double),
                typeof(SettingSliderRow),
                new PropertyMetadata(100.0));

        public double Maximum
        {
            get => (double)GetValue(MaximumProperty);
            set => SetValue(MaximumProperty, value);
        }

        public static readonly DependencyProperty LargeChangeProperty =
            DependencyProperty.Register(
                nameof(LargeChange),
                typeof(double),
                typeof(SettingSliderRow),
                new PropertyMetadata(10.0));

        public double LargeChange
        {
            get => (double)GetValue(LargeChangeProperty);
            set => SetValue(LargeChangeProperty, value);
        }

        public static readonly DependencyProperty SmallChangeProperty =
            DependencyProperty.Register(
                nameof(SmallChange),
                typeof(double),
                typeof(SettingSliderRow),
                new PropertyMetadata(1.0));

        public double SmallChange
        {
            get => (double)GetValue(SmallChangeProperty);
            set => SetValue(SmallChangeProperty, value);
        }

        public static readonly DependencyProperty TickFrequencyProperty =
            DependencyProperty.Register(
                nameof(TickFrequency),
                typeof(double),
                typeof(SettingSliderRow),
                new PropertyMetadata(1.0));

        public double TickFrequency
        {
            get => (double)GetValue(TickFrequencyProperty);
            set => SetValue(TickFrequencyProperty, value);
        }

        public static readonly DependencyProperty IsSnapToTickEnabledProperty =
            DependencyProperty.Register(
                nameof(IsSnapToTickEnabled),
                typeof(bool),
                typeof(SettingSliderRow),
                new PropertyMetadata(true, OnIsSnapToTickEnabledChanged));

        private static void OnIsSnapToTickEnabledChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
        {
            var row = (SettingSliderRow)d;
            row.SyncInnerSliderSnap();
        }

        private void SyncInnerSliderSnap()
        {
            if (InnerSlider != null)
                InnerSlider.IsSnapToTickEnabled = !AllowNumericInput && IsSnapToTickEnabled;
        }

        public bool IsSnapToTickEnabled
        {
            get => (bool)GetValue(IsSnapToTickEnabledProperty);
            set => SetValue(IsSnapToTickEnabledProperty, value);
        }

        public static readonly DependencyProperty StepIncrementProperty =
            DependencyProperty.Register(
                nameof(StepIncrement),
                typeof(double),
                typeof(SettingSliderRow),
                new PropertyMetadata(0.0));

        public double StepIncrement
        {
            get => (double)GetValue(StepIncrementProperty);
            set => SetValue(StepIncrementProperty, value);
        }

        public static readonly DependencyProperty ShowStepperProperty =
            DependencyProperty.Register(
                nameof(ShowStepper),
                typeof(bool),
                typeof(SettingSliderRow),
                new PropertyMetadata(false, OnShowStepperChanged));

        public bool ShowStepper
        {
            get => (bool)GetValue(ShowStepperProperty);
            set => SetValue(ShowStepperProperty, value);
        }

        private static void OnShowStepperChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
        {
            var row = (SettingSliderRow)d;
            if (row.StepperPanel != null)
                row.StepperPanel.Visibility = (bool)e.NewValue ? Visibility.Visible : Visibility.Collapsed;
        }

        private void StepUp_Click(object sender, RoutedEventArgs e) => StepBy(1);
        private void StepDown_Click(object sender, RoutedEventArgs e) => StepBy(-1);

        private void StepBy(int direction)
        {
            double step = StepIncrement > 0 ? StepIncrement : (TickFrequency > 0 ? TickFrequency : SmallChange);
            if (step <= 0) step = 1.0;
            double oldValue = Value;
            double raw = oldValue + direction * step;
            double snapped = Math.Round(raw / step, MidpointRounding.AwayFromZero) * step;
            double next = Math.Clamp(snapped, Minimum, Maximum);
            if (Math.Abs(next - oldValue) <= 0.0001) return;
            SetSliderValueFromCode(next);
            var args = new RoutedPropertyChangedEventArgs<double>(oldValue, next, System.Windows.Controls.Primitives.RangeBase.ValueChangedEvent);
            DraftValueChanged?.Invoke(this, args);
            ValueChanged?.Invoke(this, args);
        }

        public event RoutedPropertyChangedEventHandler<double>? DraftValueChanged;
        public event RoutedPropertyChangedEventHandler<double>? ValueChanged;

        public static readonly DependencyProperty AllowNumericInputProperty =
            DependencyProperty.Register(
                nameof(AllowNumericInput),
                typeof(bool),
                typeof(SettingSliderRow),
                new PropertyMetadata(false, OnAllowNumericInputChanged));

        public bool AllowNumericInput
        {
            get => (bool)GetValue(AllowNumericInputProperty);
            set => SetValue(AllowNumericInputProperty, value);
        }

        private static void OnAllowNumericInputChanged(DependencyObject d, DependencyPropertyChangedEventArgs e)
        {
            var row = (SettingSliderRow)d;
            bool allow = (bool)e.NewValue;
            if (row.ValueTextBlock != null)
                row.ValueTextBlock.Visibility = allow ? Visibility.Collapsed : Visibility.Visible;
            if (row.NumericInputPanel != null)
                row.NumericInputPanel.Visibility = allow ? Visibility.Visible : Visibility.Collapsed;
            row.SyncInnerSliderSnap();
            row.SyncNumericInputText();
        }

        public static readonly DependencyProperty UnitProperty =
            DependencyProperty.Register(
                nameof(Unit),
                typeof(string),
                typeof(SettingSliderRow),
                new PropertyMetadata(string.Empty));

        public string Unit
        {
            get => (string)GetValue(UnitProperty);
            set => SetValue(UnitProperty, value);
        }

        public static readonly DependencyProperty SliderSnapStepProperty =
            DependencyProperty.Register(
                nameof(SliderSnapStep),
                typeof(double),
                typeof(SettingSliderRow),
                new PropertyMetadata(0.0));

        public double SliderSnapStep
        {
            get => (double)GetValue(SliderSnapStepProperty);
            set => SetValue(SliderSnapStepProperty, value);
        }

        protected virtual bool IsNumericValueEmpty => false;

        protected virtual bool CanClearNumericInput => false;

        protected virtual void OnNumericInputCleared() { }

        protected void RefreshNumericInputText() => SyncNumericInputText(Value);

        private void SyncNumericInputText() => SyncNumericInputText(Value);

        private void SyncNumericInputText(double value)
        {
            if (!AllowNumericInput || NumericInputBox == null || NumericInputBox.IsKeyboardFocusWithin)
                return;
            NumericInputBox.Text = IsNumericValueEmpty
                ? string.Empty
                : Math.Round(value).ToString("0", System.Globalization.CultureInfo.CurrentCulture);
        }

        /// <summary>
        /// Immediate draft UI: keep local Value / numeric readout in sync while SliderDebounce
        /// still defers committed <see cref="ValueChanged"/> for hardware/persistence.
        /// </summary>
        private void ApplyDraftDisplay(double next)
        {
            var binding = System.Windows.Data.BindingOperations.GetBinding(this, ValueProperty);
            bool twoWayLiveSource = binding?.Mode is System.Windows.Data.BindingMode.TwoWay or System.Windows.Data.BindingMode.Default &&
                binding.UpdateSourceTrigger is System.Windows.Data.UpdateSourceTrigger.PropertyChanged
                    or System.Windows.Data.UpdateSourceTrigger.Default;
            // OneWay / unbound: update local Value for display. TwoWay+live source: avoid writing VM during drag.
            if (!twoWayLiveSource && Math.Abs(Value - next) > 0.0001)
                SetCurrentValue(ValueProperty, next);
            else
                SyncNumericInputText(next);

            if (!AllowNumericInput &&
                !string.IsNullOrEmpty(Unit) &&
                System.Windows.Data.BindingOperations.GetBinding(this, ValueTextProperty) is null)
            {
                long rounded = (long)Math.Round(next);
                ValueText = rounded == 0 && !string.IsNullOrEmpty(ZeroValueText)
                    ? ZeroValueText
                    : $"{rounded:0} {Unit}".TrimEnd();
            }
        }

        private void CommitNumericInput()
        {
            if (!AllowNumericInput || NumericInputBox == null) return;
            string trimmed = NumericInputBox.Text.Trim();
            if (string.IsNullOrEmpty(trimmed) && CanClearNumericInput)
            {
                NumericInputBox.Text = string.Empty;
                OnNumericInputCleared();
                return;
            }
            if (!int.TryParse(trimmed, System.Globalization.NumberStyles.Integer, System.Globalization.CultureInfo.CurrentCulture, out int parsed))
            {
                NumericInputBox.Text = IsNumericValueEmpty
                    ? string.Empty
                    : Math.Round(Value).ToString("0", System.Globalization.CultureInfo.CurrentCulture);
                return;
            }
            int min = (int)Math.Ceiling(Minimum);
            int max = Math.Max(min, (int)Math.Floor(Maximum));
            int clamped = Math.Clamp(parsed, min, max);
            NumericInputBox.Text = clamped.ToString("0", System.Globalization.CultureInfo.CurrentCulture);
            double oldValue = Value;
            bool wasEmpty = IsNumericValueEmpty;
            if (!wasEmpty && Math.Abs(clamped - oldValue) <= 0.0001) return;
            SetSliderValueFromCode(clamped);
            var args = new RoutedPropertyChangedEventArgs<double>(oldValue, clamped, System.Windows.Controls.Primitives.RangeBase.ValueChangedEvent);
            DraftValueChanged?.Invoke(this, args);
            ValueChanged?.Invoke(this, args);
        }

        private void NumericInputBox_KeyDown(object sender, System.Windows.Input.KeyEventArgs e)
        {
            if (e.Key == System.Windows.Input.Key.Enter)
            {
                CommitNumericInput();
                System.Windows.Input.Keyboard.ClearFocus();
                e.Handled = true;
            }
            else if (e.Key == System.Windows.Input.Key.Escape)
            {
                if (NumericInputBox != null)
                    NumericInputBox.Text = IsNumericValueEmpty
                        ? string.Empty
                        : Math.Round(Value).ToString("0", System.Globalization.CultureInfo.CurrentCulture);
                System.Windows.Input.Keyboard.ClearFocus();
                e.Handled = true;
            }
        }

        private void NumericInputBox_LostKeyboardFocus(object sender, System.Windows.Input.KeyboardFocusChangedEventArgs e) =>
            CommitNumericInput();

        private double ApplySliderSnap(double raw)
        {
            if (SliderSnapStep <= 0 || InnerSlider == null) return raw;
            if (!InnerSlider.IsMouseCaptureWithin) return raw;
            double snapped = Math.Round(raw / SliderSnapStep, MidpointRounding.AwayFromZero) * SliderSnapStep;
            return Math.Clamp(snapped, Minimum, Maximum);
        }

        private void InnerSlider_DraftValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
        {
            if (_updatingSliderFromCode) return;
            double next = ApplySliderSnap(e.NewValue);
            if (Math.Abs(InnerSlider.Value - next) > 0.0001)
            {
                _updatingSliderFromCode = true;
                try { InnerSlider.SetCurrentValue(System.Windows.Controls.Primitives.RangeBase.ValueProperty, next); }
                finally { _updatingSliderFromCode = false; }
            }
            ApplyDraftDisplay(next);
            DraftValueChanged?.Invoke(this, new RoutedPropertyChangedEventArgs<double>(e.OldValue, next, e.RoutedEvent));
        }

        private void InnerSlider_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
        {
            if (_updatingSliderFromCode) return;
            double next = ApplySliderSnap(e.NewValue);
            if (Math.Abs(InnerSlider.Value - next) > 0.0001)
            {
                _updatingSliderFromCode = true;
                try { InnerSlider.SetCurrentValue(System.Windows.Controls.Primitives.RangeBase.ValueProperty, next); }
                finally { _updatingSliderFromCode = false; }
            }
            if (Math.Abs(Value - next) > 0.0001)
                SetCurrentValue(ValueProperty, next);
            else
                SyncNumericInputText(next);
            ValueChanged?.Invoke(this, new RoutedPropertyChangedEventArgs<double>(e.OldValue, next, e.RoutedEvent));
        }
    }
}
