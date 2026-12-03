using System.Reflection;
using System.Windows;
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
    public void FirstPoint_AcceptsAnySupportedRpm_AndOptionalZeroRpm_WhenUnlocked()
    {
        WpfTestApplication.Invoke(() =>
        {
            var graph = new WpfFanCurveControl
            {
                UseRpmMode = true,
                RestrictBelowFactory = false,
                MinYValue = 0,
                MaximumRpm = 6800,
                Temperatures = [50, 75],
                Values = [2000, 4500]
            };

            // Default LockFirstPointAtZero is false: first point accepts any RPM in [0..MaxRpm].
            Assert.IsFalse(graph.LockFirstPointAtZero);
            graph.SetPointValue(0, 3200);
            Assert.AreEqual(3200, graph.Values[0]);

            // Zero RPM remains optional.
            graph.SetPointValue(0, 0);
            Assert.AreEqual(0, graph.Values[0]);

            // Values clamp to hardware range.
            graph.SetPointValue(0, 9000);
            Assert.AreEqual(6800, graph.Values[0]);
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void WpfFanCurveControl_LocksAnchorAtZeroRpm_OnlyWhenExplicitlyEnabled()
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

            control.SetPointValue(0, 2400);
            Assert.AreEqual(0, control.Values[0]);

            WpfFanCurveControl.SetTemperature(control.Temperatures, 0, 42);
            Assert.AreEqual(42, control.Temperatures[0]);
            WpfFanCurveControl.SetTemperature(control.Temperatures, 0, 70);
            Assert.AreEqual(64, control.Temperatures[0]);
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void FanCurveWindow_AllowsNonzeroFirstPointEdit_InsertBeforeFirst_AndDeleteFirstWhenMultipleExist()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var window = new FanCurveWindow();
            try
            {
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

                Assert.AreEqual(0, curve.SelectedIndex);
                Assert.IsFalse(curve.LockFirstPointAtZero);

                // Editing index 0 updates BOTH temperature AND cooling level (OnCurveEdited no longer excludes index 0).
                curve.Temperatures[0] = 45;
                curve.SetPointValue(0, 2400);
                InvokePrivate(window, "OnCurveEdited");

                Assert.IsNotNull(profile.SoftwareCoolingPoints);
                var points = profile.SoftwareCoolingPoints;
                Assert.AreEqual(45, points[0].CpuTempC);
                Assert.IsGreaterThan(0, points[0].CoolingPercent, "Index 0 cooling level must update when dragged to nonzero RPM.");
                Assert.AreEqual(curve.Values[0], curve.LeadInDuty, "Lead-in below first point must match first point's configured RPM.");

                // Inserting a point before index 0 is allowed.
                int countBeforeInsert = points.Count;
                InvokePrivate(window, "AddControlPoint", 35, 1800);
                Assert.HasCount(countBeforeInsert + 1, points);
                Assert.AreEqual(35, points[0].CpuTempC);

                // Removing index 0 is allowed when more than 1 point remains.
                int countBeforeRemove = points.Count;
                InvokePrivate(window, "RemoveControlPoint", 0);
                Assert.HasCount(countBeforeRemove - 1, points);
                Assert.AreEqual(45, points[0].CpuTempC);
            }
            finally
            {
                window.Close();
            }
        });
    }

    [TestMethod]
    public void Migration_PreservesExistingFirstPointWithoutPrependingZeroRpmAnchor()
    {
        string path = Path.Combine(Path.GetTempPath(), $"PreySenseNoAnchorMig-{Guid.NewGuid():N}.json");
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

            // Existing 6-point CPU curve is preserved intact with its original nonzero first point.
            var cpu = cfg.Fans.Balanced.CpuPoints!;
            Assert.HasCount(6, cpu);
            Assert.AreEqual(56, cpu[0].TempC);
            Assert.AreEqual(20, cpu[0].BoostPercent);
            Assert.AreEqual(1800, cpu[0].TargetRpm);
            Assert.AreEqual(86, cpu[^1].TempC);

            // Existing 10-point GPU curve is preserved intact with its original nonzero first point.
            var gpu = cfg.Fans.Balanced.GpuPoints!;
            Assert.HasCount(10, gpu);
            Assert.AreEqual(45, gpu[0].TempC);
            Assert.AreEqual(15, gpu[0].BoostPercent);
            Assert.AreEqual(1600, gpu[0].TargetRpm);
            Assert.AreEqual(90, gpu[^1].TempC);
        }
        finally
        {
            if (File.Exists(path)) File.Delete(path);
        }
    }

    [TestMethod]
    public void RuntimeEvaluation_MaintainsNonzeroFirstPointBelowFirstTemp_AndPreservesOptionalZeroRpm()
    {
        var table = FactoryFanReference.GetTable(1, 0);

        // 1. Nonzero first point on independent CpuPoints/GpuPoints (absolute mode):
        var nonzeroProfile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 0,
            CpuPoints =
            [
                new() { TempC = 50, TargetRpm = 2200 },
                new() { TempC = 70, TargetRpm = 4200 }
            ],
            GpuPoints =
            [
                new() { TempC = 55, TargetRpm = 2400 },
                new() { TempC = 75, TargetRpm = 4400 }
            ]
        };
        nonzeroProfile.Normalize(1);
        Assert.AreEqual(2200, nonzeroProfile.CpuPoints[0].TargetRpm);
        Assert.AreEqual(2400, nonzeroProfile.GpuPoints[0].TargetRpm);

        // Below first temperature point: maintains configured first-point RPM instead of dropping to 0.
        Assert.AreEqual(2200, FanCurveFollower.EvaluateTargetRpmAtTemperature(nonzeroProfile, 30, gpu: false, table, absoluteOfMaxRpm: true));
        Assert.AreEqual(2200, FanCurveFollower.EvaluateTargetRpmAtTemperature(nonzeroProfile, 50, gpu: false, table, absoluteOfMaxRpm: true));
        Assert.AreEqual(3200, FanCurveFollower.EvaluateTargetRpmAtTemperature(nonzeroProfile, 60, gpu: false, table, absoluteOfMaxRpm: true));
        Assert.AreEqual(2400, FanCurveFollower.EvaluateTargetRpmAtTemperature(nonzeroProfile, 35, gpu: true, table, absoluteOfMaxRpm: true));

        var follower = new FanCurveFollower();
        var (cpuBoostLow, gpuBoostLow, _) = follower.EvaluateProfile(30, 35, nonzeroProfile, table, nowMs: 1000, absoluteOfMaxRpm: true);
        Assert.AreEqual(table.EstimateAbsoluteBoostPercent(2200, false), cpuBoostLow);
        Assert.AreEqual(table.EstimateAbsoluteBoostPercent(2400, true), gpuBoostLow);

        // 2. Nonzero first point on shared SoftwareCoolingPoints:
        var sharedProfile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 0,
            SoftwareCoolingPoints =
            [
                new() { CpuTempC = 50, GpuTempC = 50, CoolingPercent = 35 },
                new() { CpuTempC = 80, GpuTempC = 80, CoolingPercent = 85 }
            ]
        };
        sharedProfile.Normalize(1);
        Assert.IsNotNull(sharedProfile.SoftwareCoolingPoints);
        Assert.AreEqual(35, sharedProfile.SoftwareCoolingPoints[0].CoolingPercent);
        Assert.AreEqual(35, FanCurveFollower.EvaluateCoolingDemandAtTemperature(sharedProfile.SoftwareCoolingPoints, 25, gpu: false));
        Assert.AreEqual(35, FanCurveFollower.EvaluateCoolingDemandAtTemperature(sharedProfile.SoftwareCoolingPoints, 25, gpu: true));

        // 3. Optional 0 RPM first point still works identically.
        var zeroProfile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 0,
            CpuPoints =
            [
                new() { TempC = 45, BoostPercent = 0, TargetRpm = 0 },
                new() { TempC = 65, TargetRpm = 2000 }
            ],
            GpuPoints =
            [
                new() { TempC = 50, BoostPercent = 0, TargetRpm = 0 },
                new() { TempC = 70, TargetRpm = 2400 }
            ]
        };
        Assert.AreEqual(0, FanCurveFollower.EvaluateTargetRpmAtTemperature(zeroProfile, 35, gpu: false, table, absoluteOfMaxRpm: true));
        Assert.AreEqual(1000, FanCurveFollower.EvaluateTargetRpmAtTemperature(zeroProfile, 55, gpu: false, table, absoluteOfMaxRpm: true));
    }

    [TestMethod]
    public void NonzeroFirstPoint_SurvivesSaveReloadAndModeSwitching()
    {
        string path = Path.Combine(Path.GetTempPath(), $"PreySenseFirstPtRoundTrip-{Guid.NewGuid():N}.json");
        try
        {
            var svc = new ConfigurationService(path);
            svc.Update(cfg =>
            {
                cfg.Fans.Balanced.ControlMode = (int)FanControlMode.Custom;
                cfg.Fans.Balanced.SoftwareCoolingPoints =
                [
                    new() { CpuTempC = 42, GpuTempC = 44, CoolingPercent = 40 },
                    new() { CpuTempC = 75, GpuTempC = 75, CoolingPercent = 80 }
                ];
                cfg.Fans.Turbo.ControlMode = (int)FanControlMode.Custom;
                cfg.Fans.Turbo.CpuPoints =
                [
                    new() { TempC = 40, BoostPercent = 30, TargetRpm = 2500 },
                    new() { TempC = 80, BoostPercent = 80, TargetRpm = 5000 }
                ];
                cfg.Fans.Turbo.GpuPoints =
                [
                    new() { TempC = 45, BoostPercent = 35, TargetRpm = 2600 },
                    new() { TempC = 80, BoostPercent = 85, TargetRpm = 5200 }
                ];
            });

            var reloaded = new ConfigurationService(path).GetCurrent();
            Assert.IsNotNull(reloaded.Fans.Balanced.SoftwareCoolingPoints);
            Assert.AreEqual(40, reloaded.Fans.Balanced.SoftwareCoolingPoints[0].CoolingPercent);
            Assert.AreEqual(42, reloaded.Fans.Balanced.SoftwareCoolingPoints[0].CpuTempC);

            Assert.IsNotNull(reloaded.Fans.Turbo.CpuPoints);
            Assert.AreEqual(2500, reloaded.Fans.Turbo.CpuPoints[0].TargetRpm);
            Assert.AreEqual(40, reloaded.Fans.Turbo.CpuPoints[0].TempC);
            Assert.AreEqual(2600, reloaded.Fans.Turbo.GpuPoints![0].TargetRpm);
        }
        finally
        {
            if (File.Exists(path)) File.Delete(path);
        }
    }

    [TestMethod]
    [TestCategory("UI")]
    public void WpfFanCurveControl_HorizontalDragExpandsAndContractsAxisSmoothly_AndSupportsShiftGridSnapping()
    {
        WpfTestApplication.Invoke(() =>
        {
            var control = new WpfFanCurveControl
            {
                Width = 462,
                Height = 238,
                UseRpmMode = true,
                RestrictBelowFactory = false,
                MinYValue = 0,
                MaximumRpm = 6000,
                Temperatures = [35, 65, 85],
                Values = [1500, 3000, 5000]
            };
            control.Measure(new Size(462, 238));
            control.Arrange(new Rect(0, 0, 462, 238));

            // Default displayed minimum is 30°C.
            Assert.AreEqual(30, control.CurrentPlotMinCelsius);

            // Start dragging point 0 (35°C, 1500 RPM) left past the 30°C boundary.
            // Plot width = 462 - 62 = 400px, initial span = 100 - 30 = 70°C.
            double originX = 46 + 400.0 * (35 - 30) / 70.0;
            double originY = 12 + 200.0 * (1.0 - 1500.0 / 6000.0);
            Assert.IsTrue(control.BeginPointEdit(new Point(originX, originY)));

            // 1. Drag left ~17°C (deltaX = -97px -> 35 - 17 = 18°C): axis expands to 10°C without jumping!
            control.DragPoint(new Point(originX - 97, originY - 22), snapOverride: false);
            int tempFree = control.Temperatures[0];
            int rpmFree = control.Values[0];
            Assert.IsLessThan(30, tempFree, "Dragging left beyond 30°C must lower temperature below 30°C.");
            Assert.AreEqual(10, control.CurrentPlotMinCelsius, "Axis must expand in 10°C increments to 10°C.");

            // 2. Press Shift mid-drag at the EXACT same cursor position -> snaps to nearest 10°C & visible RPM grid intersection!
            control.DragPoint(new Point(originX - 97, originY - 22), snapOverride: true);
            Assert.AreEqual(0, control.Temperatures[0] % 10, "Shift drag must snap temperature to 10°C grid.");
            CollectionAssert.Contains(control.GetVisibleValueGridTicks(), control.Values[0], "Shift drag must snap RPM to visible Y grid tick.");

            // 3. Release Shift mid-drag -> immediately returns to exact unrestricted coordinates without jumping or sensitivity shift!
            control.DragPoint(new Point(originX - 97, originY - 22), snapOverride: false);
            Assert.AreEqual(tempFree, control.Temperatures[0], "Releasing Shift mid-drag must restore exact unrestricted temperature without oscillation.");
            Assert.AreEqual(rpmFree, control.Values[0], "Releasing Shift mid-drag must restore exact unrestricted RPM.");

            // 4. Drag back right past 30°C -> axis automatically contracts back to 30°C!
            control.DragPoint(new Point(originX + 40, originY), snapOverride: false);
            Assert.IsGreaterThan(35, control.Temperatures[0]);
            Assert.AreEqual(30, control.CurrentPlotMinCelsius, "Axis must contract back to 30°C when lower temperatures are no longer needed.");

            // 5. Point insertion while Shift is held snaps to nearest visible grid intersection.
            var (insertTemp, insertRpm) = control.ResolveInsertCoordinates(new Point(46 + 212, 112), snapOverride: true);
            CollectionAssert.Contains(control.GetVisibleTemperatureGridTicks(), insertTemp);
            CollectionAssert.Contains(control.GetVisibleValueGridTicks(), insertRpm);
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void NativeFanStageGraph_ShiftSnapsGridIntersection_AndLeadInSnapsRpmOnly()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var graph = new NativeFanStageGraph
            {
                Width = 462,
                Height = 238,
                CanAdd = true
            };
            graph.Measure(new Size(462, 238));
            graph.Arrange(new Rect(0, 0, 462, 238));

            var stages = new[]
            {
                new NativeFanPlotPoint(0, -1, 1500, 1500),
                new NativeFanPlotPoint(1, 55, 2400, 2400),
                new NativeFanPlotPoint(2, 75, 4200, 4200)
            };
            graph.Update(stages, stages, maximumRpm: 6000, selected: 1);

            int draggedStage = -1, draggedTemp = -999, draggedRpmDelta = 0;
            graph.StageDragged += (s, t, _, _, _, delta) =>
            {
                draggedStage = s;
                draggedTemp = t;
                draggedRpmDelta = delta;
            };

            // 1. Normal stage drag: free vs Shift-snapped mid-drag.
            Point stage1Pos = graph.Position(stages[1], gpu: false);
            Assert.IsTrue(graph.BeginDragAt(stage1Pos));
            Point targetPos = new(stage1Pos.X + 23, stage1Pos.Y - 27); // off-grid delta

            Assert.IsTrue(graph.MoveDragTo(targetPos, snapOverride: false));
            int freeTemp = draggedTemp;
            int freeRpm = stages[1].CpuRpm + draggedRpmDelta;
            Assert.AreNotEqual(0, freeTemp % 10, "Unrestricted drag must allow fine-grained temperature.");

            Assert.IsTrue(graph.MoveDragTo(targetPos, snapOverride: true));
            Assert.AreEqual(1, draggedStage);
            Assert.AreEqual(0, draggedTemp % 10, "Shift drag must snap Firmware stage temperature to 10°C grid.");
            CollectionAssert.Contains(graph.GetVisibleRpmGridTicks(), stages[1].CpuRpm + draggedRpmDelta,
                "Shift drag must snap Firmware stage RPM to visible RPM grid tick.");

            // Release Shift mid-drag -> returns to unrestricted values.
            Assert.IsTrue(graph.MoveDragTo(targetPos, snapOverride: false));
            Assert.AreEqual(freeTemp, draggedTemp);
            Assert.AreEqual(freeRpm, stages[1].CpuRpm + draggedRpmDelta);
            graph.EndDrag();

            // 2. Stage 0 lead-in drag: Shift snaps RPM only (temperature stays -1).
            Point leadInPos = graph.Position(stages[0], gpu: false);
            Assert.IsTrue(graph.BeginDragAt(leadInPos));
            Assert.IsTrue(graph.MoveDragTo(new Point(leadInPos.X + 40, leadInPos.Y - 33), snapOverride: true));
            Assert.AreEqual(0, draggedStage);
            Assert.AreEqual(-1, draggedTemp, "Firmware Stage 0 lead-in has no temperature coordinate.");
            CollectionAssert.Contains(graph.GetVisibleRpmGridTicks(), stages[0].CpuRpm + draggedRpmDelta,
                "Shift drag on Stage 0 lead-in must snap RPM to visible grid tick.");
            graph.EndDrag();

            // 3. Point insertion with Shift snaps temperature to visible grid.
            int snappedInsertTemp = graph.ResolveInsertTemperature(46 + 178, snapOverride: true);
            CollectionAssert.Contains(graph.GetVisibleTemperatureGridTicks(), snappedInsertTemp);
        });
    }

    private static void EnsureFrontendResources()
    {
        var app = Application.Current;
        if (app is null || app.Resources.MergedDictionaries.Count > 0)
            return;
        foreach (string name in new[] { "Colors", "Typography", "Spacing", "LucideIcons", "Controls" })
        {
            app.Resources.MergedDictionaries.Add(new ResourceDictionary
            {
                Source = new Uri($"pack://application:,,,/PreySense;component/Styles/{name}.xaml", UriKind.Absolute)
            });
        }
    }

    private static void SetField(object target, string name, object? value) =>
        target.GetType().GetField(name, BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(target, value);

    private static void InvokePrivate(object target, string name, params object?[] args) =>
        target.GetType().GetMethod(name, BindingFlags.NonPublic | BindingFlags.Instance)!.Invoke(target, args);
}
