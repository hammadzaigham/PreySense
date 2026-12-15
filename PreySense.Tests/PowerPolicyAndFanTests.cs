using System.Diagnostics;
using System.IO;
using System.Runtime.ExceptionServices;
using System.Windows;
using System.Windows.Controls;
using System.Windows.Threading;
using Microsoft.VisualStudio.TestTools.UnitTesting;
using PreySense.Core.Configuration;
using PreySense.Core.Services;
using PreySense.Frontend.Controls;
using PreySense.Frontend.ViewModels;
using PreySense.Frontend.Views;
using PreySense.Helpers;
using PreySense.Mode;

namespace PreySense.Tests
{
    [TestClass]
    public class PowerPolicyAndFanTests
    {
        [TestMethod]
        public void WindowsPowerPolicy_ResolvesDefaultsAndPersistedChoices()
        {
            var config = new PreySenseConfig();
            Assert.IsTrue(config.Tuning.Eco.ApplyWindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Efficiency, WindowsPowerPolicy.Resolve(config.Tuning, 0x06));
            Assert.AreEqual(WindowsPowerMode.Efficiency, WindowsPowerPolicy.Resolve(config.Tuning, 0x00));
            Assert.AreEqual(WindowsPowerMode.Balanced, WindowsPowerPolicy.Resolve(config.Tuning, 0x01));
            Assert.AreEqual(WindowsPowerMode.Performance, WindowsPowerPolicy.Resolve(config.Tuning, 0x04));
            Assert.AreEqual(WindowsPowerMode.Performance, WindowsPowerPolicy.Resolve(config.Tuning, 0x05));
            Assert.IsNull(PreySense.Core.Hardware.WindowsPowerModeService.GuidFor(WindowsPowerMode.Unchanged));

            config.Tuning.Eco.ApplyWindowsPowerMode = false;
            config.Tuning.Turbo.WindowsPowerMode = WindowsPowerMode.Balanced;
            string json = System.Text.Json.JsonSerializer.Serialize(config);
            var reloaded = System.Text.Json.JsonSerializer.Deserialize<PreySenseConfig>(json)!;
            Assert.IsFalse(reloaded.Tuning.Eco.ApplyWindowsPowerMode);
            Assert.AreEqual(WindowsPowerMode.Unchanged, WindowsPowerPolicy.Resolve(reloaded.Tuning, 0x06));
            Assert.AreEqual(WindowsPowerMode.Balanced, WindowsPowerPolicy.Resolve(reloaded.Tuning, 0x05));
        }

        [TestMethod]
        public void OverlayScheme_MapsEcoAndQuietToEfficiency()
        {
            Assert.AreEqual(WindowsPowerPolicy.OverlayEfficiency, WindowsPowerPolicy.OverlaySchemeForMode(0x00));
            Assert.AreEqual(WindowsPowerPolicy.OverlayEfficiency, WindowsPowerPolicy.OverlaySchemeForMode(0x06));
        }

        [TestMethod]
        public void OverlayScheme_MapsBalancedToBalanced()
        {
            Assert.AreEqual(WindowsPowerPolicy.OverlayBalanced, WindowsPowerPolicy.OverlaySchemeForMode(0x01));
        }

        [TestMethod]
        public void OverlayScheme_MapsPerformanceAndTurboToPerformance()
        {
            Assert.AreEqual(WindowsPowerPolicy.OverlayPerformance, WindowsPowerPolicy.OverlaySchemeForMode(0x04));
            Assert.AreEqual(WindowsPowerPolicy.OverlayPerformance, WindowsPowerPolicy.OverlaySchemeForMode(0x05));
        }

        [TestMethod]
        public void WindowFooters_UseSharedBottomMargin()
        {
            string root = TestRepoPaths.FindRepoRoot();
            string spacing = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Styles", "Spacing.xaml"));
            string controls = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Styles", "Controls.xaml"));
            string mainWindow = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "MainWindow.xaml"));
            Assert.Contains("x:Key=\"WindowFooterMargin\"", spacing);
            StringAssert.Matches(spacing, new System.Text.RegularExpressions.Regex(@"14,\d+,14,14"));
            Assert.Contains("{StaticResource WindowFooterMargin}", controls);
            Assert.DoesNotContain("Margin=\"0,10,0,0\"", mainWindow);
        }

        [TestMethod]
        public void DisplayManager_PrimaryGpuNameCacheSurvivesUntilInvalidated()
        {
            DisplayManager.InvalidatePrimaryDisplayGpuNameCache();
            string? first = DisplayManager.GetPrimaryDisplayGpuName();
            string? second = DisplayManager.GetPrimaryDisplayGpuName();
            Assert.AreEqual(first, second);
            DisplayManager.InvalidatePrimaryDisplayGpuNameCache();
            string? third = DisplayManager.GetPrimaryDisplayGpuName();
            Assert.AreEqual(first, third);
        }

        [TestMethod]
        public void EcFanPolicy_ClampsDutyToZeroThrough100()
        {
            Assert.AreEqual(0, EcFanPolicy.ClampDuty(-10));
            Assert.AreEqual(0, EcFanPolicy.ClampDuty(0));
            Assert.AreEqual(40, EcFanPolicy.ClampDuty(40));
            Assert.AreEqual(100, EcFanPolicy.ClampDuty(120));
        }

        [TestMethod]
        public void PowerEvents_NormalizeExternalPowerToAc()
        {
            Assert.IsTrue(WmiController.TryParseAcerPowerEvent(new byte[] { 8, 0 }, out var battery));
            Assert.AreEqual(PowerSourceKind.Battery, battery);
            Assert.IsTrue(WmiController.TryParseAcerPowerEvent(new byte[] { 8, 1 }, out var ac));
            Assert.AreEqual(PowerSourceKind.Ac, ac);
            Assert.IsTrue(WmiController.TryParseAcerPowerEvent(new byte[] { 8, 4 }, out var external));
            Assert.AreEqual(PowerSourceKind.Ac, external);
        }

        [TestMethod]
        public void FanCurveWindow_HidesCurveEditor_InAutoOrMaxMode()
        {
            string root = TestRepoPaths.FindRepoRoot();
            string fanWindowXaml = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Views", "FanCurveWindow.xaml"));
            string fanWindowCs = File.ReadAllText(Path.Combine(root, "PreySense.Frontend", "Views", "FanCurveWindow.xaml.cs"));

            Assert.Contains("x:Name=\"CustomContent\"", fanWindowXaml);
            Assert.Contains("x:Name=\"FanTabs\"", fanWindowXaml);
            Assert.Contains("x:Name=\"Curve\"", fanWindowXaml);
            Assert.Contains("x:Name=\"CurveEditor\"", fanWindowXaml);
            Assert.Contains("WpfFanCurveControl", fanWindowXaml);

            Assert.Contains("CustomContent.Visibility = isCustom ? Visibility.Visible : Visibility.Collapsed;", fanWindowCs);
            Assert.Contains("CurveEditor.Visibility = isCustom && curves && !isNative ? Visibility.Visible : Visibility.Collapsed;", fanWindowCs);
            Assert.Contains("CurveEditor.IsEnabled = isCustom && curves && !isNative && !_applying;", fanWindowCs);
            Assert.Contains("FooterPanel.Visibility = showFooter ? Visibility.Visible : Visibility.Collapsed;", fanWindowCs);
        }

        [TestMethod]
        public void TuningAndFansDropdowns_SynchronizeActivePowerMode_AndRestoreOnFailure()
        {
            if (Environment.GetEnvironmentVariable("PREYSENSE_MODE_SYNC_CHILD") != "1")
            {
                var start = new ProcessStartInfo("dotnet")
                {
                    UseShellExecute = false,
                    RedirectStandardOutput = true,
                    RedirectStandardError = true,
                    CreateNoWindow = true
                };
                start.ArgumentList.Add("vstest");
                start.ArgumentList.Add(typeof(PowerPolicyAndFanTests).Assembly.Location);
                start.ArgumentList.Add("/TestCaseFilter:FullyQualifiedName=" +
                    typeof(PowerPolicyAndFanTests).FullName + "." + nameof(TuningAndFansDropdowns_SynchronizeActivePowerMode_AndRestoreOnFailure));
                start.Environment["PREYSENSE_MODE_SYNC_CHILD"] = "1";
                using var process = Process.Start(start)!;
                var output = process.StandardOutput.ReadToEndAsync();
                var error = process.StandardError.ReadToEndAsync();
                if (!process.WaitForExit(30000))
                {
                    process.Kill(entireProcessTree: true);
                    Assert.Fail("Isolated mode-sync UI test timed out.");
                }
                Assert.AreEqual(0, process.ExitCode, output.GetAwaiter().GetResult() + error.GetAwaiter().GetResult());
                return;
            }

            Exception? failure = null;
            var thread = new Thread(() =>
            {
                // Use a plain Application: PreySense.Frontend.App installs production
                // DispatcherUnhandledException → Shutdown(1) before startup completes, and
                // single-instance Startup can tear down the harness mid-assertion.
                var app = new Application { ShutdownMode = ShutdownMode.OnExplicitShutdown };
                try
                {
                    foreach (string name in new[] { "Colors", "Typography", "Spacing", "LucideIcons", "Controls" })
                    {
                        app.Resources.MergedDictionaries.Add(new ResourceDictionary
                        {
                            Source = new Uri($"pack://application:,,,/PreySense;component/Styles/{name}.xaml", UriKind.Absolute)
                        });
                    }
                    PreySense.Frontend.Services.LocalizationService.SetLanguage("en-US", persist: false);

                    var store = ConfigurationService.Instance;
                    var original = store.GetCurrent();
                    MainViewModel? vm = null;
                    try
                    {
                        store.Update(cfg =>
                        {
                            cfg.Session.ActivePowerMode = 1;
                            cfg.Session.AcPowerMode = 1;
                            cfg.Session.BatteryPowerMode = 6;
                            cfg.Games.Profiles.Clear();
                        });

                        var hw = new RecordingModeHardware();
                        vm = new MainViewModel(hw);
                        vm.ModeToastPresenter = (_, _) => { };

                        var tuning = new ModeSettingsWindow
                        {
                            DataContext = vm,
                            ShowActivated = false,
                            ShowInTaskbar = false,
                            WindowStartupLocation = WindowStartupLocation.Manual,
                            Left = -10000,
                            Top = -10000
                        };
                        var fans = new FanCurveWindow
                        {
                            DataContext = vm,
                            ShowActivated = false,
                            ShowInTaskbar = false,
                            WindowStartupLocation = WindowStartupLocation.Manual,
                            Left = -10000,
                            Top = -10000
                        };

                        try
                        {
                            tuning.Show();
                            fans.Show();
                            WaitUntil(() => tuning.IsLoaded && fans.IsLoaded);

                            var comboMode = (ComboBox)tuning.FindName("ComboModeSelect");
                            var profileRow = (SettingDropdownRow)fans.FindName("ProfileRow");
                            Assert.AreEqual(2, comboMode.SelectedIndex);
                            Assert.AreEqual("Balanced", profileRow.SelectedItem);
                            WaitUntil(() => profileRow.IsEnabled);

                            // 1. Selecting Performance in Tuning switches ActivePowerMode and syncs Fans dropdown.
                            hw.SetCalls.Clear();
                            comboMode.SelectedIndex = 3;
                            WaitUntil(() => vm.ActivePowerMode == 0x04 && !vm.IsModeSelectionPending() && Equals(profileRow.SelectedItem, "Performance"));
                            Assert.AreEqual((byte)0x04, hw.CurrentPowerMode);
                            Assert.AreEqual(1, hw.SetCalls.Count(m => m == 0x04));

                            // 2. Selecting Turbo in Fans switches ActivePowerMode and syncs Tuning dropdown.
                            hw.SetCalls.Clear();
                            profileRow.SelectedItem = "Turbo";
                            WaitUntil(() => vm.ActivePowerMode == 0x05 && !vm.IsModeSelectionPending() && comboMode.SelectedIndex == 4);
                            Assert.AreEqual((byte)0x05, hw.CurrentPowerMode);
                            Assert.AreEqual(1, hw.SetCalls.Count(m => m == 0x05));

                            // 3. External ActivePowerMode change syncs both dropdowns without extra writes.
                            hw.SetCalls.Clear();
                            var externalSwitch = vm.SetModeAsync((byte)0x00);
                            WaitUntil(() => externalSwitch.IsCompleted && !vm.IsModeSelectionPending());
                            externalSwitch.GetAwaiter().GetResult();
                            WaitUntil(() => comboMode.SelectedIndex == 1 && Equals(profileRow.SelectedItem, "Quiet"));
                            Assert.AreEqual(1, hw.SetCalls.Count(m => m == 0x00));

                            // 4. Failed switch from Tuning restores Tuning dropdown to actual active mode (Quiet).
                            hw.FailNextSwitch = true;
                            comboMode.SelectedIndex = 2; // Balanced
                            WaitUntil(() => !vm.IsModeSelectionPending() && vm.ActivePowerMode == 0x00 && comboMode.SelectedIndex == 1);
                            Assert.AreEqual("Quiet", profileRow.SelectedItem);

                            // 5. Failed switch from Fans restores Fans dropdown to actual active mode (Quiet).
                            hw.FailNextSwitch = true;
                            profileRow.SelectedItem = "Turbo";
                            WaitUntil(() => !vm.IsModeSelectionPending() && vm.ActivePowerMode == 0x00 && Equals(profileRow.SelectedItem, "Quiet"));
                            Assert.AreEqual(1, comboMode.SelectedIndex);

                            store.Save(original);
                        }
                        finally
                        {
                            fans.Close();
                            tuning.Close();
                        }
                    }
                    finally
                    {
                        vm?.Dispose();
                    }
                }
                catch (Exception ex) { failure = ex; }
                finally { app.Shutdown(); }
            });
            thread.SetApartmentState(ApartmentState.STA);
            thread.Start();
            Assert.IsTrue(thread.Join(TimeSpan.FromSeconds(40)), "Mode-sync UI test timed out.");
            if (failure is not null) ExceptionDispatchInfo.Capture(failure).Throw();
        }

        private static void WaitUntil(Func<bool> condition, int timeoutMs = 8000)
        {
            var deadline = Environment.TickCount64 + timeoutMs;
            while (!condition())
            {
                if (Environment.TickCount64 > deadline)
                    Assert.Fail("Timed out waiting for UI/dispatcher condition.");
                Dispatcher.CurrentDispatcher.Invoke(DispatcherPriority.Background, new Action(() => { }));
                Thread.Sleep(15);
            }
        }

        private sealed class RecordingModeHardware : MockHardwareService
        {
            public List<byte> SetCalls { get; } = new();
            public bool FailNextSwitch { get; set; }

            public override PowerSourceKind GetPowerSource() => PowerSourceKind.Ac;

            public override bool SetPowerMode(byte mode)
            {
                if (FailNextSwitch)
                {
                    FailNextSwitch = false;
                    return false;
                }
                SetCalls.Add(mode);
                return base.SetPowerMode(mode);
            }
        }
    }
}



