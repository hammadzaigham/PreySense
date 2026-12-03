using System.Windows;
using System.Windows.Controls;
using System.Windows.Controls.Primitives;
using System.Windows.Threading;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
[TestCategory("UI")]
[DoNotParallelize]
public class SettingSliderRowResponsivenessTests
{
    private static void OnSta(Action test)
    {
        Exception? failure = null;
        var thread = new Thread(() => { try { test(); } catch (Exception ex) { failure = ex; } });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        Assert.IsTrue(thread.Join(TimeSpan.FromSeconds(10)));
        if (failure != null) System.Runtime.ExceptionServices.ExceptionDispatchInfo.Capture(failure).Throw();
    }

    [TestMethod]
    public void CpuPowerSliderUses5To250W_5WDrag_1WKeyboardAndManualEntry()
        => OnSta(() =>
    {
        var row = new CpuPowerLimitSliderRow { AllowEmpty = true };
        row.Measure(new Size(420, 100));
        row.Arrange(new Rect(0, 0, 420, 100));
        row.UpdateLayout();
        var inner = (Slider)row.FindName("InnerSlider")!;
        var numeric = (TextBox)row.FindName("NumericInputBox")!;
        int commits = 0;
        row.WattsCommitted += (_, _) => commits++;

        Assert.IsNull(row.Watts);
        Assert.AreEqual(string.Empty, numeric.Text);
        Assert.AreEqual(5d, inner.Minimum);
        Assert.AreEqual(250d, inner.Maximum);
        Assert.AreEqual(1d, inner.SmallChange);
        Assert.AreEqual(5d, inner.LargeChange);
        Assert.AreEqual(5d, row.SliderSnapStep);
        Assert.IsTrue(row.AllowNumericInput);
        Assert.IsTrue(row.ShowStepper);
        Assert.AreEqual("W", row.Unit);

        // Values above 250 W clamp to 250 W (no expandable 300 W ceiling).
        row.Watts = 292;
        Assert.AreEqual(250d, inner.Maximum);
        Assert.AreEqual(250d, inner.Value);
        Assert.AreEqual(250, row.Watts);
        Assert.AreEqual("250", numeric.Text);

        // 1 W draft + committed update.
        inner.RaiseEvent(new RoutedPropertyChangedEventArgs<double>(250, 249, SliderDebounce.DraftValueChangedEvent));
        Assert.AreEqual("249", numeric.Text);
        Assert.AreEqual(249, row.Watts);
        Assert.AreEqual(0, commits);
        SliderDebounce.QueueChange(inner, 250, 249);
        SliderDebounce.Flush(inner);
        Assert.AreEqual(1, commits);

        // Arbitrary 1 W manual numeric entry commits cleanly.
        numeric.Text = "137";
        numeric.RaiseEvent(new System.Windows.Input.KeyEventArgs(
            System.Windows.Input.Keyboard.PrimaryDevice,
            new System.Windows.Interop.HwndSource(new System.Windows.Interop.HwndSourceParameters("test")),
            0,
            System.Windows.Input.Key.Enter)
        { RoutedEvent = UIElement.KeyDownEvent });
        Assert.AreEqual(137, row.Watts);
        Assert.AreEqual(137d, inner.Value);
        Assert.AreEqual(2, commits);

        // Clearing numeric box preserves nullable/inherited state when AllowEmpty = true.
        numeric.Text = "";
        numeric.RaiseEvent(new System.Windows.Input.KeyEventArgs(
            System.Windows.Input.Keyboard.PrimaryDevice,
            new System.Windows.Interop.HwndSource(new System.Windows.Interop.HwndSourceParameters("test")),
            0,
            System.Windows.Input.Key.Enter)
        { RoutedEvent = UIElement.KeyDownEvent });
        Assert.IsNull(row.Watts);
        Assert.AreEqual(string.Empty, numeric.Text);
        Assert.AreEqual(3, commits);

        // Switching profiles cancels stale queued slider edits.
        SliderDebounce.QueueChange(inner, 137, 180);
        row.Watts = 120;
        SliderDebounce.Flush(inner);
        Assert.AreEqual(3, commits, "Switching profiles must cancel stale slider edits.");
        Assert.AreEqual(250d, inner.Maximum);
        Assert.AreEqual(120d, inner.Value);
        Assert.AreEqual("120", numeric.Text);
    });

    [TestMethod]
    public void DraftUpdatesNumericInputBeforeCommittedValueChanged() => OnSta(() =>
    {
        var row = new SettingSliderRow
        {
            Minimum = 5,
            Maximum = 175,
            AllowNumericInput = true,
            Unit = "W",
            SliderSnapStep = 5,
            Value = 100
        };
        row.Measure(new Size(420, 120));
        row.Arrange(new Rect(0, 0, 420, 120));
        row.UpdateLayout();

        var inner = (Slider)row.FindName("InnerSlider")!;
        var numeric = (TextBox)row.FindName("NumericInputBox")!;
        Assert.AreEqual("100", numeric.Text);

        int commits = 0;
        int drafts = 0;
        double draftValue = -1;
        row.ValueChanged += (_, _) => commits++;
        row.DraftValueChanged += (_, e) => { drafts++; draftValue = e.NewValue; };

        inner.RaiseEvent(new RoutedPropertyChangedEventArgs<double>(100, 125, SliderDebounce.DraftValueChangedEvent));

        Assert.AreEqual(1, drafts);
        Assert.AreEqual(125d, draftValue);
        Assert.AreEqual(0, commits, "Hardware/commit ValueChanged must stay deferred during draft.");
        Assert.AreEqual(125d, row.Value, 0.001);
        Assert.AreEqual("125", numeric.Text);
    });

    [TestMethod]
    public void DraftUpdatesUnitValueTextWhenNumericInputDisabled() => OnSta(() =>
    {
        var row = new SettingSliderRow
        {
            Minimum = 0,
            Maximum = 100,
            AllowNumericInput = false,
            Unit = "%",
            Value = 40,
            ValueText = "40 %"
        };
        row.Measure(new Size(420, 120));
        row.Arrange(new Rect(0, 0, 420, 120));
        row.UpdateLayout();

        var inner = (Slider)row.FindName("InnerSlider")!;
        inner.RaiseEvent(new RoutedPropertyChangedEventArgs<double>(40, 70, SliderDebounce.DraftValueChangedEvent));

        Assert.AreEqual(70d, row.Value, 0.001);
        Assert.AreEqual("70 %", row.ValueText);
    });

    [TestMethod]
    public void CaptureDefersCommitWhileDraftDisplayCanAdvanceIndependently() => OnSta(() =>
    {
        var slider = new Slider { Minimum = 0, Maximum = 100, Value = 10 };
        SliderDebounce.SetEnabled(slider, true);
        int commits = 0;
        double latestCommit = -1;
        slider.ValueChanged += (_, e) => { commits++; latestCommit = e.NewValue; };

        var row = new SettingSliderRow
        {
            Minimum = 0,
            Maximum = 100,
            AllowNumericInput = true,
            Unit = "W",
            Value = 10
        };
        row.Measure(new Size(420, 120));
        row.Arrange(new Rect(0, 0, 420, 120));
        row.UpdateLayout();
        var numeric = (TextBox)row.FindName("NumericInputBox")!;
        var inner = (Slider)row.FindName("InnerSlider")!;

        var previous = SliderDebounce.IsDragCaptureActive;
        bool captured = true;
        SliderDebounce.IsDragCaptureActive = s => ReferenceEquals(s, slider) && captured;
        try
        {
            SliderDebounce.QueueChange(slider, 10, 55);
            inner.RaiseEvent(new RoutedPropertyChangedEventArgs<double>(10, 55, SliderDebounce.DraftValueChangedEvent));

            Assert.AreEqual("55", numeric.Text);
            Assert.AreEqual(0, commits);

            var frame = new DispatcherFrame();
            var stop = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(200) };
            stop.Tick += (_, _) => { stop.Stop(); frame.Continue = false; };
            stop.Start();
            Dispatcher.PushFrame(frame);
            Assert.AreEqual(0, commits, "Capture must defer hardware commit past the debounce timer.");

            captured = false;
            slider.RaiseEvent(new System.Windows.Input.MouseButtonEventArgs(
                System.Windows.Input.Mouse.PrimaryDevice, 0, System.Windows.Input.MouseButton.Left)
            {
                RoutedEvent = UIElement.PreviewMouseLeftButtonUpEvent,
                Handled = true
            });

            Assert.AreEqual(1, commits);
            Assert.AreEqual(55d, latestCommit);
        }
        finally
        {
            SliderDebounce.IsDragCaptureActive = previous;
        }
    });
}
