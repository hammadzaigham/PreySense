using System.Reflection;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Input;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.Controls;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;
using PreySense.Mode;

namespace PreySense.Tests;

[TestClass]
public sealed class FanZeroRpmAnchorTests
{
    [TestMethod]
    public void SoftwareZeroDegreePointSurvivesNormalization()
    {
        var profile = new FanCurveProfile
        {
            SoftwareCoolingPoints =
            [
                new() { CpuTempC = 0, GpuTempC = 0, CoolingPercent = 30 },
                new() { CpuTempC = 60, GpuTempC = 65, CoolingPercent = 60 },
            ]
        };
        profile.Normalize();
        Assert.IsNotNull(profile.SoftwareCoolingPoints);
        Assert.AreEqual(0, profile.SoftwareCoolingPoints[0].CpuTempC);
        Assert.AreEqual(0, profile.SoftwareCoolingPoints[0].GpuTempC);
        Assert.AreEqual(30, profile.SoftwareCoolingPoints[0].CoolingPercent);
    }

    [TestMethod]
    public void GraphEditsCapAt100WithoutRewritingSavedHotterPoints()
    {
        int[] temperatures = [55, 85, 115, 120];
        WpfFanCurveControl.SetTemperature(temperatures, 1, 113);
        CollectionAssert.AreEqual(new[] { 55, 100, 115, 120 }, temperatures);
    }

    [TestMethod]
    [TestCategory("UI")]
    public void FirstPoint_AcceptsAnySupportedRpm_AndOptionalZeroRpm_WithoutLockProperty()
    {
        // LockFirstPointAtZero is obsolete and must remain removed.
        Assert.IsNull(typeof(WpfFanCurveControl).GetProperty("LockFirstPointAtZero"));

        WpfTestApplication.Invoke(() =>
        {
            var graph = new WpfFanCurveControl
            {
                Width = 500,
                Height = 360,
                UseRpmMode = true,
                RestrictBelowFactory = false,
                MinYValue = 0,
                MaximumRpm = 6800,
                Temperatures = [50, 75],
                Values = [0, 4500]
            };
            graph.Measure(new Size(500, 360));
            graph.Arrange(new Rect(0, 0, 500, 360));

            // First point accepts any RPM in [0..MaxRpm].
            graph.SetPointValue(0, 3200);
            Assert.AreEqual(3200, graph.Values[0]);

            // Zero RPM remains optional.
            graph.SetPointValue(0, 0);
            Assert.AreEqual(0, graph.Values[0]);

            // Vertical drag upward from 0 RPM moves point 0 above 0 RPM.
            Point origin = graph.At(0, graph.Values[0]);
            Assert.IsTrue(graph.BeginPointEdit(origin));
            graph.DragPoint(new Point(origin.X, origin.Y - 120), snapOverride: false);
            graph.EndPointEdit();
            Assert.IsGreaterThan(0, graph.Values[0]);

            // Values clamp to hardware range.
            graph.SetPointValue(0, 9000);
            Assert.AreEqual(6800, graph.Values[0]);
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

                // Deleting down to a single point succeeds, but deleting the last remaining point is blocked.
                while (points.Count > 1)
                    InvokePrivate(window, "RemoveControlPoint", 0);
                Assert.HasCount(1, points);
                int lastTemp = points[0].CpuTempC;
                InvokePrivate(window, "RemoveControlPoint", 0);
                Assert.HasCount(1, points);
                Assert.AreEqual(lastTemp, points[0].CpuTempC);
            }
            finally
            {
                window.Close();
            }
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    [DoNotParallelize]
    public void FanCurveWindow_MouseDragPoint0Vertically_UpdatesCpuAndGpuAboveZero_AndPersistsAcrossTabsAndSaveReload()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var store = ConfigurationService.Instance;
            var originalConfig = store.GetCurrent();
            var hw = DispatchProxy.Create<IHardwareService, NoOpHardwareProxy>();
            var vm = new MainViewModel(hw);
            SetField(vm, "_fanReferenceResolution", FanReferenceResolver.BundledFallback);
            var window = new FanCurveWindow { DataContext = vm };
            try
            {
                var table = vm.TryGetFactoryFanTable(1) ?? FactoryFanReference.GetTable(1, 0);
                var profile = FanCurveProfile.CreateDefault(1, table);
                profile.ControlMode = FanControlMode.Custom;
                profile.CustomMethod = CustomFanControlMethod.Software;

                SetField(window, "_mode", (byte)1);
                SetField(window, "_profile", profile);
                SetField(window, "_loading", true);
                ((RadioButton)window.FindName("CustomOption")!).IsChecked = true;
                SetField(window, "_loading", false);

                var curve = (WpfFanCurveControl)window.FindName("Curve")!;
                var fanTabs = (LabeledTabSwitcher)window.FindName("FanTabs")!;
                curve.Width = 500;
                curve.Height = 360;
                curve.Measure(new Size(500, 360));
                curve.Arrange(new Rect(0, 0, 500, 360));

                InvokePrivate(window, "SyncCurve");
                Assert.IsTrue(curve.UseRpmMode, "Factory reference table should enable RPM mode.");
                Assert.AreEqual(0, curve.Values[0], "Default first point starts at 0 RPM.");
                int initialCpuTemp = curve.Temperatures[0];

                // 1. Drag point 0 vertically upward on the CPU graph (BeginPointEdit -> incremental DragPoint -> EndPointEdit).
                Point cpuOrigin = curve.At(0, curve.Values[0]);
                Assert.IsTrue(curve.BeginPointEdit(cpuOrigin), "Hit testing must capture point 0 at 0 RPM on CPU graph.");
                curve.DragPoint(new Point(cpuOrigin.X, cpuOrigin.Y - 40), snapOverride: false);
                curve.DragPoint(new Point(cpuOrigin.X, cpuOrigin.Y - 110), snapOverride: false);
                curve.EndPointEdit();

                Assert.IsNotNull(profile.SoftwareCoolingPoints);
                int cpuDraggedRpm = curve.Values[0];
                int cpuDraggedPercent = profile.SoftwareCoolingPoints[0].CoolingPercent;
                Assert.IsGreaterThan(0, cpuDraggedRpm, "Dragging CPU point 0 vertically upward must raise RPM above 0.");
                Assert.IsGreaterThan(0, cpuDraggedPercent, "Dragging CPU point 0 vertically upward must raise CoolingPercent above 0.");
                Assert.AreEqual(initialCpuTemp, profile.SoftwareCoolingPoints[0].CpuTempC);
                Assert.AreEqual(cpuDraggedRpm, curve.LeadInDuty, "CPU lead-in must match point 0's configured RPM.");

                // 2. Switch to GPU tab: nonzero first-point RPM must be preserved.
                fanTabs.SelectedIndex = 1;
                InvokePrivate(window, "FanTab_Changed", fanTabs, new RoutedEventArgs());
                int gpuInitialAfterSwitch = curve.Values[0];
                int initialGpuTemp = curve.Temperatures[0];
                Assert.IsGreaterThan(0, gpuInitialAfterSwitch, "Switching to GPU view must preserve nonzero first-point RPM.");
                Assert.AreEqual(gpuInitialAfterSwitch, curve.LeadInDuty);

                // 3. Drag point 0 vertically upward further on the GPU graph.
                Point gpuOrigin = curve.At(0, curve.Values[0]);
                Assert.IsTrue(curve.BeginPointEdit(gpuOrigin), "Hit testing must capture point 0 on GPU graph.");
                curve.DragPoint(new Point(gpuOrigin.X, gpuOrigin.Y - 80), snapOverride: false);
                curve.EndPointEdit();

                int gpuDraggedRpm = curve.Values[0];
                int gpuDraggedPercent = profile.SoftwareCoolingPoints[0].CoolingPercent;
                Assert.IsGreaterThan(gpuInitialAfterSwitch, gpuDraggedRpm, "Dragging GPU point 0 upward must raise RPM further.");
                Assert.IsGreaterThan(cpuDraggedPercent, gpuDraggedPercent, "Dragging GPU point 0 upward must raise CoolingPercent.");
                Assert.AreEqual(initialGpuTemp, profile.SoftwareCoolingPoints[0].GpuTempC);
                Assert.AreEqual(gpuDraggedRpm, curve.LeadInDuty);

                // 4. Switch back to CPU tab: updated nonzero RPM must be preserved.
                fanTabs.SelectedIndex = 0;
                InvokePrivate(window, "FanTab_Changed", fanTabs, new RoutedEventArgs());
                Assert.IsGreaterThan(cpuDraggedRpm, curve.Values[0], "Switching back to CPU view must preserve updated GPU drag.");
                Assert.AreEqual(curve.Values[0], curve.LeadInDuty);

                // 5. Save and reload through FanCurveStorage: nonzero first point survives persistence.
                FanCurveStorage.Save(1, profile);
                var reloaded = FanCurveStorage.Load(1, table);
                Assert.IsNotNull(reloaded.SoftwareCoolingPoints);
                Assert.AreEqual(gpuDraggedPercent, reloaded.SoftwareCoolingPoints[0].CoolingPercent);
                Assert.AreEqual(initialCpuTemp, reloaded.SoftwareCoolingPoints[0].CpuTempC);
                Assert.AreEqual(initialGpuTemp, reloaded.SoftwareCoolingPoints[0].GpuTempC);

                // 6. FanCurveFollower below first temperature point uses point 0's configured demand instead of 0.
                var follower = new FanCurveFollower();
                var (cpuBelow, gpuBelow, _) = follower.EvaluateProfile(
                    initialCpuTemp - 15, initialGpuTemp - 15, reloaded, table, nowMs: 1000, absoluteOfMaxRpm: true);
                Assert.AreEqual(table.EstimateAbsoluteBoostPercent(reloaded.SoftwareCoolingPoints[0].CpuTargetRpm!.Value, false), cpuBelow);
                Assert.AreEqual(table.EstimateAbsoluteBoostPercent(reloaded.SoftwareCoolingPoints[0].GpuTargetRpm!.Value, true), gpuBelow);
            }
            finally
            {
                window.Close();
                vm.Dispose();
                store.Update(cfg =>
                {
                    cfg.Fans = originalConfig.Fans;
                    cfg.Session = originalConfig.Session;
                });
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
                  "SchemaVersion": 4,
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

            // Legacy CpuPoints/GpuPoints are NOT migrated; SoftwareCoolingPoints stays null to reset to factory defaults.
            Assert.IsNull(cfg.Fans.Balanced.SoftwareCoolingPoints);
            var fallback = FanCurveProfile.CreateDefault(1, FactoryFanReference.GetTable(1));
            Assert.IsNotNull(fallback.SoftwareCoolingPoints);
            Assert.IsTrue(FanCurveProfile.HasValidSoftwareCoolingPoints(fallback.SoftwareCoolingPoints));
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

        // 1. Nonzero first point on SoftwareCoolingPoints (absolute mode):
        var nonzeroProfile = new FanCurveProfile
        {
            ControlMode = FanControlMode.Custom,
            CustomMethod = CustomFanControlMethod.Software,
            InterpolationMode = FanCurveInterpolationMode.Linear,
            HysteresisCelsius = 0,
            DecreaseDelaySeconds = 0,
            SoftwareCoolingPoints =
            [
                new() { CpuTempC = 50, GpuTempC = 55, CpuTargetRpm = 2200, GpuTargetRpm = 2400 },
                new() { CpuTempC = 70, GpuTempC = 75, CpuTargetRpm = 4200, GpuTargetRpm = 4400 }
            ]
        };
        nonzeroProfile.Normalize(1);
        Assert.AreEqual(2200, nonzeroProfile.SoftwareCoolingPoints![0].CpuTargetRpm);
        Assert.AreEqual(2400, nonzeroProfile.SoftwareCoolingPoints[0].GpuTargetRpm);

        // Below first temperature point: maintains configured first-point RPM instead of dropping to 0.
        Assert.AreEqual(2200, FanCurveFollower.EvaluateTargetRpmAtTemperature(nonzeroProfile, 30, gpu: false, table, absoluteOfMaxRpm: true));
        Assert.AreEqual(2200, FanCurveFollower.EvaluateTargetRpmAtTemperature(nonzeroProfile, 50, gpu: false, table, absoluteOfMaxRpm: true));
        Assert.AreEqual(3200, FanCurveFollower.EvaluateTargetRpmAtTemperature(nonzeroProfile, 60, gpu: false, table, absoluteOfMaxRpm: true));
        Assert.AreEqual(2400, FanCurveFollower.EvaluateTargetRpmAtTemperature(nonzeroProfile, 35, gpu: true, table, absoluteOfMaxRpm: true));

        var follower = new FanCurveFollower();
        var (cpuBoostLow, gpuBoostLow, _) = follower.EvaluateProfile(30, 35, nonzeroProfile, table, nowMs: 1000, absoluteOfMaxRpm: true);
        Assert.AreEqual(table.EstimateAbsoluteBoostPercent(2200, false), cpuBoostLow);
        Assert.AreEqual(table.EstimateAbsoluteBoostPercent(2400, true), gpuBoostLow);

        // 2. Nonzero first point on shared SoftwareCoolingPoints (% mode):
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
            SoftwareCoolingPoints =
            [
                new() { CpuTempC = 45, GpuTempC = 50, CpuTargetRpm = 0, GpuTargetRpm = 0 },
                new() { CpuTempC = 65, GpuTempC = 70, CpuTargetRpm = 2000, GpuTargetRpm = 2400 }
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
                cfg.Fans.Turbo.SoftwareCoolingPoints =
                [
                    new() { CpuTempC = 40, GpuTempC = 45, CoolingPercent = 30, CpuTargetRpm = 2500, GpuTargetRpm = 2600 },
                    new() { CpuTempC = 80, GpuTempC = 80, CoolingPercent = 80, CpuTargetRpm = 5000, GpuTargetRpm = 5200 }
                ];
            });

            var reloaded = new ConfigurationService(path).GetCurrent();
            Assert.IsNotNull(reloaded.Fans.Balanced.SoftwareCoolingPoints);
            Assert.AreEqual(40, reloaded.Fans.Balanced.SoftwareCoolingPoints[0].CoolingPercent);
            Assert.AreEqual(42, reloaded.Fans.Balanced.SoftwareCoolingPoints[0].CpuTempC);

            Assert.IsNotNull(reloaded.Fans.Turbo.SoftwareCoolingPoints);
            Assert.AreEqual(2500, reloaded.Fans.Turbo.SoftwareCoolingPoints[0].CpuTargetRpm);
            Assert.AreEqual(40, reloaded.Fans.Turbo.SoftwareCoolingPoints[0].CpuTempC);
            Assert.AreEqual(2600, reloaded.Fans.Turbo.SoftwareCoolingPoints[0].GpuTargetRpm);
        }
        finally
        {
            if (File.Exists(path)) File.Delete(path);
        }
    }

    [TestMethod]
    [TestCategory("UI")]
    public void WpfFanCurveControl_FixedZeroToHundredAxis_LeadInMatchesFirstPoint_AndSupportsShiftGridSnapping()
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
                Values = [1500, 3000, 5000],
                LeadInDuty = 1500
            };
            control.Measure(new Size(462, 238));
            control.Arrange(new Rect(0, 0, 462, 238));

            // Fixed 0°C–100°C axis — no dynamic left-edge expansion/contraction.
            Assert.AreEqual(0, control.CurrentPlotMinCelsius, "Software/Firmware graphs share a fixed 0°C left edge.");
            CollectionAssert.Contains(control.GetVisibleTemperatureGridTicks(), 0);
            CollectionAssert.Contains(control.GetVisibleTemperatureGridTicks(), 100);
            Assert.AreEqual(1500, control.LeadInDuty, "Software visual lead-in must mirror first-point RPM.");

            // Plot width = 462 - 62 = 400px, fixed span = 100 - 0 = 100°C.
            double originX = 46 + 400.0 * (35 - 0) / 100.0;
            double originY = 12 + 200.0 * (1.0 - 1500.0 / 6000.0);
            Assert.IsTrue(control.BeginPointEdit(new Point(originX, originY)));

            // 1. Drag left ~17°C (deltaX = -68px -> 35 - 17 = 18°C): temperature drops; axis stays at 0°C.
            control.DragPoint(new Point(originX - 68, originY - 22), snapOverride: false);
            int tempFree = control.Temperatures[0];
            int rpmFree = control.Values[0];
            Assert.IsLessThan(30, tempFree, "Dragging left must allow temperatures below the old 30°C floor.");
            Assert.AreEqual(0, control.CurrentPlotMinCelsius, "Axis must remain fixed at 0°C.");

            // 2. Press Shift mid-drag at the EXACT same cursor position -> snaps to 5°C & 5% of max RPM.
            control.DragPoint(new Point(originX - 68, originY - 22), snapOverride: true);
            Assert.AreEqual(0, control.Temperatures[0] % 5, "Shift drag must snap temperature to 5°C increment.");
            Assert.AreEqual(control.SnapTargetValue(control.Values[0]), control.Values[0], "Shift drag must snap RPM to 5% of max RPM.");

            // 3. Release Shift mid-drag -> returns to exact unrestricted coordinates without jumping.
            control.DragPoint(new Point(originX - 68, originY - 22), snapOverride: false);
            Assert.AreEqual(tempFree, control.Temperatures[0], "Releasing Shift mid-drag must restore exact unrestricted temperature without oscillation.");
            Assert.AreEqual(rpmFree, control.Values[0], "Releasing Shift mid-drag must restore exact unrestricted RPM.");

            // 4. Drag back right; axis remains fixed at 0°C.
            control.DragPoint(new Point(originX + 40, originY), snapOverride: false);
            Assert.IsGreaterThan(35, control.Temperatures[0]);
            Assert.AreEqual(0, control.CurrentPlotMinCelsius, "Axis must remain fixed at 0°C after dragging right.");

            // 5. Lead-in tracks first-point RPM after the drag (window SyncCurve sets this; mirror here).
            control.LeadInDuty = control.Values[0];
            Assert.AreEqual(control.Values[0], control.LeadInDuty);
            control.SetPointValue(0, 0);
            control.LeadInDuty = control.Values[0];
            Assert.AreEqual(0, control.LeadInDuty, "Zero first-point RPM must keep lead-in at 0 RPM.");

            // 6. Point insertion while Shift is held snaps to nearest visible grid intersection.
            var (insertTemp, insertRpm) = control.ResolveInsertCoordinates(new Point(46 + 212, 112), snapOverride: true);
            CollectionAssert.Contains(control.GetVisibleTemperatureGridTicks(), insertTemp);
            Assert.AreEqual(control.SnapTargetValue(insertRpm), insertRpm);
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void SoftwareRpmInsertionUsesTheRenderedLeadInForAbsoluteAndFactoryBoost()
    {
        WpfTestApplication.Invoke(() =>
        {
            var table = FactoryFanReference.GetTable(1);
            var control = new WpfFanCurveControl
            {
                Width = 462,
                Height = 238,
                UseRpmMode = true,
                MaximumRpm = table.MaxCpuRpm,
                Temperatures = [90, 95],
                Values = [3000, 5000]
            };
            control.Measure(new Size(462, 238));
            control.Arrange(new Rect(0, 0, 462, 238));
            var profile = new FanCurveProfile
            {
                SoftwareCoolingPoints =
                [
                    new() { CpuTempC = 90, GpuTempC = 90, CoolingPercent = 25 },
                    new() { CpuTempC = 95, GpuTempC = 95, CoolingPercent = 70 }
                ]
            };
            int transition = table.Stages[0].CpuRiseC;
            Assert.IsTrue(transition > 0 && transition < 90);
            var first = new Point(46, 100);
            var later = new Point(46 + 4 * transition, 100);

            control.RpmEvaluator = temperature => FanCurveFollower.EvaluateTargetRpmAtTemperature(
                profile, temperature, gpu: false, table, absoluteOfMaxRpm: true);
            var absoluteLeadIn = control.ResolveInsertCoordinates(first, snapOverride: false);
            Assert.AreEqual((0, table.EstimateAbsoluteTargetRpm(25)), absoluteLeadIn);
            Assert.AreEqual((transition, absoluteLeadIn.Value), control.ResolveInsertCoordinates(later, snapOverride: false));

            control.RpmEvaluator = temperature => FanCurveFollower.EvaluateTargetRpmAtTemperature(
                profile, temperature, gpu: false, table);
            var boostLeadIn = control.ResolveInsertCoordinates(first, snapOverride: false);
            Assert.AreEqual((0, table.EstimateTargetRpmAtTemperature(0, 25)), boostLeadIn);
            var nextEstimate = control.ResolveInsertCoordinates(later, snapOverride: false);
            Assert.AreEqual((transition, table.EstimateTargetRpmAtTemperature(transition, 25)), nextEstimate);
            Assert.IsGreaterThan(boostLeadIn.Value, nextEstimate.Value);
        });
    }

    [TestMethod]
    [TestCategory("UI")]
    public void NativeFanStageGraph_DragsSelectedStageWhenHandlesCoincide()
    {
        WpfTestApplication.Invoke(() =>
        {
            EnsureFrontendResources();
            var graph = new NativeFanStageGraph();
            graph.Measure(new Size(462, 238));
            graph.Arrange(new Rect(0, 0, 462, 238));
            NativeFanPlotPoint[] stages = [new(0, -1, 0, 0), new(1, 0, 0, 0)];
            graph.Update(stages, stages, maximumRpm: 6000, selected: 1);
            int draggedStage = -1;
            graph.StageDragged += (stage, _, _, _, _, _) => draggedStage = stage;

            Point position = graph.Position(stages[1], gpu: false);
            Assert.IsTrue(graph.BeginDragAt(position));
            Assert.IsTrue(graph.MoveDragTo(new Point(position.X, position.Y - 20), snapOverride: false));
            Assert.AreEqual(1, draggedStage);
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
        if (app is null || app.TryFindResource("WindowContentMargin") is not null)
            return;
        foreach (string name in new[] { "Colors", "Typography", "Spacing", "LucideIcons", "Controls" })
        {
            app.Resources.MergedDictionaries.Add(new ResourceDictionary
            {
                Source = new Uri($"pack://application:,,,/PreySense;component/Styles/{name}.xaml", UriKind.Absolute)
            });
        }
    }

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

    private static void SetField(object target, string name, object? value) =>
        target.GetType().GetField(name, BindingFlags.NonPublic | BindingFlags.Instance)!.SetValue(target, value);

    private static void InvokePrivate(object target, string name, params object?[] args) =>
        target.GetType().GetMethod(name, BindingFlags.NonPublic | BindingFlags.Instance)!.Invoke(target, args);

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
