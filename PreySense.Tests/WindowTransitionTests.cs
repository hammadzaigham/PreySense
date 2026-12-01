using System.Runtime.ExceptionServices;
using System.Windows;
using System.Windows.Controls;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
public class WindowTransitionTests
{
    [TestMethod]
    public void Segment_ReversedBeforeCompletion_SettlesAndReleasesAnimation()
    {
        Exception? failure = null;
        var thread = new Thread(() =>
        {
            var indicator = new Border { Width = 30, Height = 20, Margin = new Thickness(2) };
            var window = new Window { Content = indicator, ShowInTaskbar = false, ShowActivated = false };
            try
            {
                Motion.SetSegmentIndex(indicator, 0);
                window.Show();
                window.UpdateLayout();
                var transform = (System.Windows.Media.TranslateTransform)indicator.RenderTransform;
                Motion.SetSegmentIndex(indicator, 1);
                if (Motion.IsAllowed(indicator))
                {
                    // Wait for the render clock to enter the mid-flight window; wall-clock sleeps miss this on CI.
                    PumpUntil(() => transform.HasAnimatedProperties && transform.X > 0.5 && transform.X < 33.5,
                        TimeSpan.FromSeconds(3));
                    double reversingFrom = transform.X;
                    Motion.SetSegmentIndex(indicator, 0);
                    Assert.IsTrue(transform.HasAnimatedProperties || Math.Abs(transform.X - reversingFrom) < 0.5);
                    // Capture must remain continuous through the reverse handoff.
                    Assert.AreEqual(reversingFrom, transform.X, 0.5);
                }
                else
                {
                    Motion.SetSegmentIndex(indicator, 0);
                }

                Motion.SetSegmentIndex(indicator, 1);
                PumpUntil(() => !transform.HasAnimatedProperties && Math.Abs(transform.X - 34.0) < 0.5,
                    TimeSpan.FromSeconds(3));
                Assert.AreEqual(34.0, transform.X, 0.5);
                Assert.IsFalse(transform.HasAnimatedProperties);
            }
            catch (Exception ex) { failure = ex; }
            finally { window.Close(); }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        Assert.IsTrue(thread.Join(TimeSpan.FromSeconds(10)));
        if (failure is not null) ExceptionDispatchInfo.Capture(failure).Throw();
    }

    private static void PumpUntil(Func<bool> condition) => PumpUntil(condition, TimeSpan.FromSeconds(2));

    private static void PumpUntil(Func<bool> condition, TimeSpan timeout)
    {
        if (condition())
            return;
        var frame = new System.Windows.Threading.DispatcherFrame();
        var deadline = System.Diagnostics.Stopwatch.StartNew();
        var timer = new System.Windows.Threading.DispatcherTimer
        {
            Interval = TimeSpan.FromMilliseconds(4)
        };
        timer.Tick += (_, _) => frame.Continue = !condition() && deadline.Elapsed < timeout;
        timer.Start();
        try { System.Windows.Threading.Dispatcher.PushFrame(frame); }
        finally { timer.Stop(); }
        Assert.IsTrue(condition(), "The animation did not reach the expected clock state.");
    }

    [TestMethod]
    public void PrepareEnter_KeepsContentLegible_AndCancelRestoresIdentity()
    {
        Exception? failure = null;
        var thread = new Thread(() =>
        {
            var root = new Border();
            var window = new Window
            {
                AllowsTransparency = false,
                WindowStyle = WindowStyle.None,
                Content = root
            };
            try
            {
                WindowTransition.PrepareEnter(window);
                // Entrance must stay fully opaque — opacity-down fades flash an unthemed clear color.
                Assert.AreEqual(1.0, root.Opacity, 0.001);
                Assert.IsNotNull(root.RenderTransform);

                WindowTransition.Cancel(window);
                Assert.AreEqual(1.0, root.Opacity, 0.001);
            }
            catch (Exception ex) { failure = ex; }
            finally { window.Close(); }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        Assert.IsTrue(thread.Join(TimeSpan.FromSeconds(10)));
        if (failure is not null) ExceptionDispatchInfo.Capture(failure).Throw();
    }

    [TestMethod]
    public void PlayExit_WhenWindowNotVisible_CommitsImmediatelyOnlyIfPredicateAllows()
    {
        Exception? failure = null;
        var thread = new Thread(() =>
        {
            var window = new Window { Content = new Border() };
            try
            {
                bool committed = false;
                WindowTransition.PlayExit(window, () => false, () => committed = true);
                Assert.IsFalse(committed);

                WindowTransition.PlayExit(window, () => true, () => committed = true);
                Assert.IsTrue(committed);
            }
            catch (Exception ex) { failure = ex; }
            finally { window.Close(); }
        });
        thread.SetApartmentState(ApartmentState.STA);
        thread.Start();
        Assert.IsTrue(thread.Join(TimeSpan.FromSeconds(10)));
        if (failure is not null) ExceptionDispatchInfo.Capture(failure).Throw();
    }
}
