using System.Runtime.ExceptionServices;
using System.Windows;
using System.Windows.Controls;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
public class WindowTransitionTests
{
    [TestMethod]
    public void PrepareEnter_SetsRootOpacityToZero_AndCancelRestoresIdentity()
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
                Assert.AreEqual(0.0, root.Opacity, 0.001);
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
