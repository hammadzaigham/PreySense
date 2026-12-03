using System.Reflection;
using System.Windows;
using PreySense.Core.Services;
using PreySense.Frontend.ViewModels;
using System.Windows.Controls;
using System.Windows.Input;
using PreySense.Core.Configuration;
using PreySense.Frontend.Controls;
using PreySense.Frontend.Views;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class FanZeroRpmAnchorTests
{
    [TestMethod]
    public void GraphEditsCapAt100WithoutRewritingSavedHotterPoints()
    {
        int[] temperatures = [55, 85, 115, 120];
        WpfFanCurveControl.SetTemperature(temperatures, 1, 113);
        CollectionAssert.AreEqual(new[] { 55, 100, 115, 120 }, temperatures);
    }

    [TestMethod]
    [TestCategory("UI")]
    public void ZeroBoostAnchorKeepsEstimatedFactoryRpm()
    {
        WpfTestApplication.Invoke(() =>
        {
            var graph = new WpfFanCurveControl
            {
                UseRpmMode = true,
                Temperatures = [50, 75],
                Values = [2000, 4500],
                RpmEvaluator = temp => temp < 60 ? 2000 : 2500
            };
            graph.SetPointValue(0, 6000);
            Assert.AreEqual(2000, graph.Values[0]);
            graph.Temperatures[0] = 65;
            graph.SetPointValue(0, 0);
            Assert.AreEqual(2500, graph.Values[0]);
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void WpfFanCurveControl_LocksAnchorAtZeroRpm_AllowsHorizontalMovement_AndBlocksDelete()
    {
        WpfTestApplication.Invoke(() =>
        {
            var control = new WpfFanCurveControl
            {
                UseRpmMode = true,
                RestrictBelowFactory = false,
                LockFirstPointAtZero = true,
                MinYValue = 0,
                MaximumRpm = 6800,
                Temperatures = [50, 65, 80],
                Values = [0, 2200, 4500]
            };

            // Vertical movement on index 0 is blocked; RPM stays 0.
            control.SetPointValue(0, 2400);
            Assert.AreEqual(0, control.Values[0]);

            // Horizontal movement on index 0 is allowed and clamped to [MinEditableCelsius, Temperatures[1] - 1].
            WpfFanCurveControl.SetTemperature(control.Temperatures, 0, 42);
            Assert.AreEqual(42, control.Temperatures[0]);
            WpfFanCurveControl.SetTemperature(control.Temperatures, 0, 70);
            Assert.AreEqual(64, control.Temperatures[0]);

            // Vertical movement on index 1 succeeds without mutating anchor.
            control.SetPointValue(1, 1800);
            Assert.AreEqual(1800, control.Values[1]);
            Assert.AreEqual(0, control.Values[0]);

            // Delete key on anchor (index 0) is blocked; Delete key on index 1 raises PointRemoveRequested.
            int removedIndex = -1;
            control.PointRemoveRequested += (_, idx) => removedIndex = idx;

            var keySource = new System.Windows.Interop.HwndSource(new System.Windows.Interop.HwndSourceParameters("test")
            {
                Width = 100,
                Height = 100,
                WindowStyle = 0
            });
            try
            {
                control.SelectedIndex = 0;
                var deleteOnAnchor = new KeyEventArgs(Keyboard.PrimaryDevice, keySource, 0, Key.Delete)
                {
                    RoutedEvent = Keyboard.KeyDownEvent
                };
                control.RaiseEvent(deleteOnAnchor);
                Assert.AreEqual(-1, removedIndex);

                control.SelectedIndex = 1;
                var deleteOnPoint1 = new KeyEventArgs(Keyboard.PrimaryDevice, keySource, 0, Key.Delete)
                {
                    RoutedEvent = Keyboard.KeyDownEvent
                };
                control.RaiseEvent(deleteOnPoint1);
                Assert.AreEqual(1, removedIndex);
            }
            finally
            {
                keySource.Dispose();
            }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void FanCurveWindow_EnforcesZeroRpmAnchorReadOnly_GraphEditing_DeletionAndCapacityGuards()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var window = new FanCurveWindow();
            try
            {
                // Redundant point count counters must not exist in Software or Firmware editors.
                Assert.IsNull(window.FindName("SoftwarePointCount"));
                Assert.IsNull(window.FindName("NativePointCount"));

                var table = FactoryFanReference.GetTable(1, 0);
                var profile = FanCurveProfile.CreateDefault(1, table);
                profile.ControlMode = FanControlMode.Custom;
                profile.CustomMethod = CustomFanControlMethod.Software;

                SetField(window, "_profile", profile);
                SetField(window, "_loading", true);
                ((RadioButton)window.FindName("CustomOption")!).IsChecked = true;
                SetField(window, "_loading", false);

                var curve = (WpfFanCurveControl)window.FindName("Curve")!;

                InvokePrivate(window, "SyncCurve");

                // Index 0 (anchor) is selected by default: Temp editable, Target RPM read-only at 0, Delete disabled.
                Assert.AreEqual(0, curve.SelectedIndex);

                // Editing the anchor temperature on anchor preserves 0 RPM.
                curve.Temperatures[0] = 45;
                InvokePrivate(window, "OnCurveEdited");
                Assert.IsNotNull(profile.SoftwareCoolingPoints);
                var points = profile.SoftwareCoolingPoints;
                Assert.AreEqual(45, points[0].CpuTempC);
                Assert.AreEqual(0, points[0].CoolingPercent);
                Assert.AreNotEqual(45, profile.CpuPoints[0].TempC, "The legacy curve remains intact.");

                int countBefore = points.Count;
                InvokePrivate(window, "RemoveControlPoint", 0);
                Assert.HasCount(countBefore, points);

                curve.SelectedIndex = 1;

                for (int temperature = points[0].CpuTempC + 1; temperature <= 100; temperature++)
                    InvokePrivate(window, "AddControlPoint", temperature, 75);

                Assert.IsGreaterThan(10, points.Count);
                Assert.AreEqual(points.Count, points.Select(p => p.CpuTempC).Distinct().Count());
                Assert.AreEqual(points.Count, points.Select(p => p.GpuTempC).Distinct().Count());
                int expandedCount = points.Count;
                InvokePrivate(window, "AddControlPoint", points[1].CpuTempC, 80);
                InvokePrivate(window, "AddControlPoint", 110, 80);
                Assert.HasCount(expandedCount, points);
            }
            finally
            {
                window.Close();
            }
        });
    }

    [TestMethod]
    public void Migration_PrependsZeroRpmAnchor_AndPreservesExistingCurve()
    {
        string path = Path.Combine(Path.GetTempPath(), $"PreySenseZeroRpmMig-{Guid.NewGuid():N}.json");
        try
        {
            string sixLegacyPoints = string.Join(",", Enumerable.Range(0, 6)
                .Select(i => $"{{\"TempC\":{56 + i * 6},\"BoostPercent\":{20 + i * 10},\"TargetRpm\":{1800 + i * 400}}}"));
            string tenLegacyPoints = string.Join(",", Enumerable.Range(0, 10)
                .Select(i => $"{{\"TempC\":{45 + i * 5},\"BoostPercent\":{15 + i * 8},\"TargetRpm\":{1600 + i * 350}}}"));

            File.WriteAllText(path, $$"""
                {
                  "SchemaVersion": 3,
                  "Fans": {
                    "Balanced": {
                      "ControlMode": 2,
                      "CpuPoints": [{{sixLegacyPoints}}],
                      "GpuPoints": [{{tenLegacyPoints}}]
                    }
                  }
                }
                """);

            var cfg = new ConfigurationService(path).GetCurrent();

            // 6-point legacy curve prepends 0 RPM anchor at 55°C and preserves all 6 points -> 7 points.
            var cpu = cfg.Fans.Balanced.CpuPoints!;
            Assert.HasCount(7, cpu);
            Assert.AreEqual(55, cpu[0].TempC);
            Assert.AreEqual(0, cpu[0].BoostPercent);
            Assert.AreEqual(0, cpu[0].TargetRpm);
            Assert.AreEqual(56, cpu[1].TempC);
            Assert.AreEqual(1800, cpu[1].TargetRpm);
            Assert.AreEqual(86, cpu[^1].TempC);

            // The anchor is added without discarding any legacy points.
            var gpu = cfg.Fans.Balanced.GpuPoints!;
            Assert.HasCount(11, gpu);
            Assert.AreEqual(44, gpu[0].TempC);
            Assert.AreEqual(0, gpu[0].BoostPercent);
            Assert.AreEqual(0, gpu[0].TargetRpm);
            Assert.AreEqual(90, gpu[^1].TempC);
        }
        finally
        {
            if (File.Exists(path)) File.Delete(path);
        }
    }

    [TestMethod]
    public void RuntimeEvaluation_LinearlyInterpolatesFromZeroRpmAnchor_WithoutVerticalJump()
    {
        var table = FactoryFanReference.GetTable(1, 0);
        var profile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 0,
            CpuPoints =
            [
                new() { TempC = 45, BoostPercent = 0, TargetRpm = 0 },
                new() { TempC = 65, TargetRpm = 2000 },
                new() { TempC = 85, TargetRpm = 4000 }
            ],
            GpuPoints =
            [
                new() { TempC = 50, BoostPercent = 0, TargetRpm = 0 },
                new() { TempC = 70, TargetRpm = 2400 }
            ]
        };

        // Below and at anchor: 0 RPM (no vertical jump at activation temperature).
        Assert.AreEqual(0, FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 35, gpu: false, table, absoluteOfMaxRpm: true));
        Assert.AreEqual(0, FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 45, gpu: false, table, absoluteOfMaxRpm: true));

        // Linear interpolation between 45°C (0 RPM) and 65°C (2000 RPM) -> 55°C = 1000 RPM.
        Assert.AreEqual(1000, FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 55, gpu: false, table, absoluteOfMaxRpm: true));
        Assert.AreEqual(2000, FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 65, gpu: false, table, absoluteOfMaxRpm: true));

        // Runtime follower agrees with graph evaluator across full sweep.
        var follower = new FanCurveFollower();
        for (int t = 35; t <= 95; t++)
        {
            var (cpuBoost, _, _) = follower.EvaluateProfile(t, t, profile, table, nowMs: t, absoluteOfMaxRpm: true);
            int expectedBoost = FanCurveFollower.EvaluateBoostAtTemperature(profile, t, gpu: false, table, absoluteOfMaxRpm: true);
            Assert.AreEqual(expectedBoost, cpuBoost, $"CPU boost mismatch at {t}°C");
        }
    }

    private static void EnsureFrontendResources()
    {
        var app = System.Windows.Application.Current;
        if (app is null || app.Resources.MergedDictionaries.Count > 0)
            return;
        foreach (string name in new[] { "Colors", "Typography", "Spacing", "LucideIcons", "Controls" })
        {
            app.Resources.MergedDictionaries.Add(new System.Windows.ResourceDictionary
            {
                Source = new Uri($"pack://application:,,,/PreySense;component/Styles/{name}.xaml", UriKind.Absolute)
            });
        }
    }

    private static void SetField(object target, string name, object? value) =>
        target.GetType().GetField(name, BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(target, value);

    private static void InvokePrivate(object target, string name, params object?[] args) =>
        target.GetType().GetMethod(name, BindingFlags.NonPublic | BindingFlags.Instance)!.Invoke(target, args);

    [TestMethod]
    [TestCategory("UI")]
    public void AbsoluteSoftwareGraphEditsOnlySelectedFanTarget()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var hw = DispatchProxy.Create<IHardwareService, NoOpHardwareProxy>();
            ((NoOpHardwareProxy)(object)hw).AbsoluteSoftware = true;
            using var vm = new MainViewModel(hw);
            SetField(vm, "_fanReferenceResolution", FanReferenceResolver.Resolve(new("Predator PHN16S-71", "V1.28", "1.08")));
            Assert.IsTrue(vm.IsSoftwareHybridAbsoluteSupported);
            var window = new FanCurveWindow { DataContext = vm };
            try
            {
                var table = vm.TryGetFactoryFanTable(1)!;
                var profile = FanCurveProfile.CreateDefault(1, table);
                profile.ControlMode = FanControlMode.Custom;
                profile.SoftwareCoolingPoints =
                [
                    new() { CpuTempC = 40, GpuTempC = 35, CpuTargetRpm = 1800, GpuTargetRpm = 1850 },
                    new() { CpuTempC = 80, GpuTempC = 75, CpuTargetRpm = 3600, GpuTargetRpm = 3600 }
                ];
                SetField(window, "_mode", (byte)1);
                SetField(window, "_profile", profile);
                SetField(window, "_loading", true);
                ((RadioButton)window.FindName("CustomOption")!).IsChecked = true;
                SetField(window, "_loading", false);
                InvokePrivate(window, "SyncCurve");

                var curve = (WpfFanCurveControl)window.FindName("Curve")!;
                Assert.AreEqual(3600, curve.Values[1]);
                curve.SelectedIndex = 1;
                curve.SetPointValue(1, 2400);
                InvokePrivate(window, "OnCurveEdited");
                Assert.AreEqual(2400, profile.SoftwareCoolingPoints[1].CpuTargetRpm);
                Assert.AreEqual(3600, profile.SoftwareCoolingPoints[1].GpuTargetRpm);
                Assert.AreEqual(2400, FanCurveFollower.EvaluateTargetRpmAtTemperature(profile, 80, false, table, true));
                var tabs = (LabeledTabSwitcher)window.FindName("FanTabs")!;
                tabs.SelectedIndex = 1;
                InvokePrivate(window, "FanTab_Changed", tabs, new RoutedEventArgs());
                Assert.AreEqual(1850, curve.Values[0]);
            }
            finally
            {
                window.Close();
            }
        });
    }

    private class NoOpHardwareProxy : DispatchProxy
    {
        public bool AbsoluteSoftware { get; set; }

        protected override object? Invoke(MethodInfo? targetMethod, object?[]? args)
        {
            if (targetMethod is null || targetMethod.ReturnType == typeof(void)) return null;
            if (targetMethod.Name is "get_IsNativeFanTableSupported" or "get_IsDirectEcBoostSupported") return AbsoluteSoftware;
            if (targetMethod.ReturnType == typeof(Task)) return Task.CompletedTask;
            if (targetMethod.ReturnType.IsGenericType && targetMethod.ReturnType.GetGenericTypeDefinition() == typeof(Task<>))
            {
                var arg = targetMethod.ReturnType.GetGenericArguments()[0];
                return typeof(Task).GetMethod(nameof(Task.FromResult))!.MakeGenericMethod(arg)
                    .Invoke(null, [arg.IsValueType ? Activator.CreateInstance(arg) : null]);
            }
            return targetMethod.ReturnType.IsValueType ? Activator.CreateInstance(targetMethod.ReturnType) : null;
        }
    }
}
