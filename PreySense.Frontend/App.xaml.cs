using System;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows;
using System.Windows.Threading;
using DashboardShowReason = PreySense.Frontend.MainWindow.DashboardShowReason;

namespace PreySense.Frontend
{
    public partial class App : Application
    {
        private static Mutex? _singleInstanceMutex;
        private static EventWaitHandle? _showAppEvent;
        private static Thread? _showAppThread;
        private static CancellationTokenSource? _startupBackgroundCts;
        private static volatile bool _exiting;
        private static bool _ownsSingleInstanceMutex;
        private IDisposable? _captureAutoHideScope;
        private bool _startupCompleted;
        private bool _diagnosticOnly;
        private Core.Configuration.ConfigurationService? _configuration;
        private bool _sessionEnding;
        private nint _direct3D11Module;
        private const string SingleInstanceMutexName = "PreySenseApp_Unique_System_Mutex_999";

        internal static bool IsCaptureSession { get; } =
            string.Equals(Environment.GetEnvironmentVariable("PREYSENSE_CAPTURE_SESSION"), "1", StringComparison.Ordinal);

        public App()
        {
            // SoftwareOnly avoids the ~109–202 ms/frame Intel D3D9Ex (igd9trinity32.dll) presentation
            // stall observed under RenderMode.Default. WPF still uses D3D9 for display discovery.
            System.Windows.Media.RenderOptions.ProcessRenderMode = System.Windows.Interop.RenderMode.SoftwareOnly;
            // Install before InitializeComponent/OnStartup can load resources or configuration.
            DispatcherUnhandledException += (_, args) =>
            {
                args.Handled = true;
                if (_startupCompleted)
                {
                    Services.StartupDiagnostics.CreateReport(args.Exception);
                    return;
                }
                ShowStartupFailure(args.Exception);
                Shutdown(1);
            };
            AppDomain.CurrentDomain.UnhandledException += (_, args) =>
                Services.StartupDiagnostics.CreateReport(args.ExceptionObject as Exception
                    ?? new Exception(args.ExceptionObject?.ToString() ?? "Unknown application failure."));
        }

        internal bool SuppressStartupForTests { get; set; }

        protected override void OnStartup(StartupEventArgs e)
        {
            if (SuppressStartupForTests)
                return;

            try
            {
                string? command = e.Args.FirstOrDefault()?.ToLowerInvariant();
                bool experimentalDiagnostic = Services.ExperimentalBuild.IsDiagnosticCommand(command);
                bool zpcActpWriteCommand = Core.Diagnostics.ZpcFanValidation.IsActpWriteCommand(command);
                _diagnosticOnly = experimentalDiagnostic || zpcActpWriteCommand;
                if (Services.ExperimentalBuild.IsEnabled &&
                    File.Exists(Path.Combine(AppContext.BaseDirectory, "PreySense.exe")))
                    throw new InvalidOperationException("Extract PreySense Experimental into a separate folder from your stable installation.");

                if (experimentalDiagnostic && !Services.ExperimentalBuild.IsEnabled)
                {
                    Console.Error.WriteLine("Use the experimental executable for diagnostic commands.");
                    Shutdown(64);
                    return;
                }

                if (command == "--diagnose-gpu-power")
                {
                    if (e.Args.Length != 1)
                        throw new InvalidOperationException("Use the experimental executable with --diagnose-gpu-power only.");
                    ShutdownMode = ShutdownMode.OnExplicitShutdown;
                    _ = RunGpuPowerDiagnosticAsync();
                    return;
                }

                if (command == "--diagnose-wmi-fans")
                {
                    if (e.Args.Length != 1)
                        throw new InvalidOperationException("Use the experimental executable with --diagnose-wmi-fans only.");
                    ShutdownMode = ShutdownMode.OnExplicitShutdown;
                    _ = RunWmiFanDiagnosticAsync();
                    return;
                }

                if (command is "--validate-compass-ec" or "--recover-compass-ec")
                {
                    ShutdownMode = ShutdownMode.OnExplicitShutdown;
                    bool recovery = command == "--recover-compass-ec";
                    if (e.Args.Length != (recovery ? 3 : 2) || e.Args[1] != "--consent")
                        throw new InvalidOperationException("Read the tester guide and pass --consent to start the direct EC validation.");
                    using var mutex = new Mutex(true, SingleInstanceMutexName, out bool ownsMutex);
                    if (!ownsMutex)
                        throw new InvalidOperationException("Exit the other PreySense instance before the test.");
                    try
                    {
                        string report = Path.Combine(AppContext.BaseDirectory, $"compass-ec-{Guid.NewGuid():N}.json");
                        int result = Core.Diagnostics.CompassFanValidation.Run(report, recovery ? e.Args[2] : null);
                        MessageBox.Show($"Diagnostic results saved to {report}", "PreySense Experimental");
                        Shutdown(result);
                    }
                    finally
                    {
                        Core.Hardware.CpuDriverRuntime.Dispose();
                        mutex.ReleaseMutex();
                    }
                    return;
                }

                if (command == "--validate-macan-ec")
                {
                    if (e.Args.Length != 2 || e.Args[1] != "--consent")
                        throw new InvalidOperationException("Read the Macan tester guide and pass --consent to start the EC validation.");
                    ShutdownMode = ShutdownMode.OnExplicitShutdown;
                    _ = RunMacanFanDiagnosticAsync();
                    return;
                }

                if (zpcActpWriteCommand)
                {
                    ShutdownMode = ShutdownMode.OnExplicitShutdown;
                    Shutdown(Core.Diagnostics.ZpcFanValidation.RunActpWriteCommand(e.Args));
                    return;
                }

                if (experimentalDiagnostic)
                {
                    ShutdownMode = ShutdownMode.OnExplicitShutdown;
                    if (!Core.Diagnostics.ZpcFanValidation.TryHandleCliArgs(e.Args, out int zpcExitCode))
                        throw new InvalidOperationException("Recognized diagnostic command has no handler.");
                    Shutdown(zpcExitCode);
                    return;
                }

                if (Services.TuningCommand.IsCliInvocation(e.Args))
                {
                    ShutdownMode = ShutdownMode.OnExplicitShutdown;
                    Shutdown(Services.TuningCommandExecution.Run(e.Args, SingleInstanceMutexName));
                    return;
                }

                StartApplication(e);
            }
            catch (Exception ex)
            {
                if (_diagnosticOnly)
                {
                    Console.Error.WriteLine(ex.Message);
                    Shutdown(1);
                    return;
                }
                ShowStartupFailure(ex);
                Shutdown(1);
            }
        }

        private async Task RunGpuPowerDiagnosticAsync()
        {
            try
            {
                string report = Path.Combine(AppContext.BaseDirectory, $"gpu-power-{Guid.NewGuid():N}.json");
                using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(20));
                using var transport = new GpuPower.Windows.NativeRuntimeTransport();
                await using (var output = new FileStream(report, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                    await transport.WriteCapabilityReportAsync(output, timeout.Token);
                MessageBox.Show($"GPU power capability report saved to {report}", "PreySense Experimental");
                Shutdown();
            }
            catch (Exception ex)
            {
                ShowStartupFailure(ex);
                Shutdown(1);
            }
        }

        private async Task RunMacanFanDiagnosticAsync()
        {
            try
            {
                using var mutex = new Mutex(true, SingleInstanceMutexName, out bool ownsMutex);
                if (!ownsMutex)
                    throw new InvalidOperationException("Exit the other PreySense instance before the test.");
                try
                {
                    string report = Path.Combine(AppContext.BaseDirectory, $"macan-ec-{Guid.NewGuid():N}.json");
                    int result = await Task.Run(() => Mode.NativeEcFanTableController.RunMacanFanValidation(report));
                    MessageBox.Show($"Diagnostic results saved to {report}", "PreySense Experimental");
                    Shutdown(result);
                }
                finally
                {
                    Core.Hardware.CpuDriverRuntime.Dispose();
                    mutex.ReleaseMutex();
                }
            }
            catch (Exception ex)
            {
                ShowStartupFailure(ex);
                Shutdown(1);
            }
        }

        private async Task RunWmiFanDiagnosticAsync()
        {
            try
            {
                string report = Path.Combine(AppContext.BaseDirectory, $"wmi-fans-{Guid.NewGuid():N}.json");
                await Task.Run(() =>
                {
                    using var controller = new Helpers.WmiController();
                    using var output = new FileStream(report, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                    controller.WriteFanCapabilityReport(output);
                });
                MessageBox.Show($"WMI fan capability report saved to {report}", "PreySense Experimental");
                Shutdown();
            }
            catch (Exception ex)
            {
                ShowStartupFailure(ex);
                Shutdown(1);
            }
        }

        private bool _failureReported;
        private void ShowStartupFailure(Exception exception)
        {
            if (_failureReported) return;
            _failureReported = true;
            string report = Services.StartupDiagnostics.CreateReport(exception);
            try { MessageBox.Show(report, "PreySense could not start", MessageBoxButton.OK, MessageBoxImage.Error); }
            catch { /* Logging must still work when Windows cannot display a dialog. */ }
        }

        private void StartApplication(StartupEventArgs e)
        {
            base.OnStartup(e);
            ShutdownMode = ShutdownMode.OnExplicitShutdown;
            if (IsCaptureSession)
                _captureAutoHideScope ??= Services.AutoHideScope.Enter();
            Deactivated += (_, _) =>
            {
                if (MainWindow is MainWindow mainWindow) mainWindow.QueueAutoHide();
            };

            // Single instance Mutex check
            _singleInstanceMutex = new Mutex(true, SingleInstanceMutexName, out bool createdNew);
            _ownsSingleInstanceMutex = createdNew;
            if (!createdNew)
            {
                try
                {
                    using var ev = EventWaitHandle.OpenExisting("PreySense_Show_App_Event");
                    ev.Set();
                }
                catch { }

                Shutdown(0);
                return;
            }

            _configuration = Core.Configuration.ConfigurationService.Instance;
            Services.LocalizationService.Initialize();
            _configuration.ConfigurationChanged += OnConfigurationChanged;
            var initialGeneral = _configuration.GetCurrent().General;
            AppLogger.SetDebugLogging(initialGeneral.DebugLogging);
            Core.Services.TemperatureDisplay.SetPreference(initialGeneral.TemperatureUnit);
            Services.ThemeManager.LoadAndApply();
            Services.DashboardNavigationFocus.Initialize();

            // Start cross-process show event listener
            try
            {
                _showAppEvent = new EventWaitHandle(false, EventResetMode.AutoReset, "PreySense_Show_App_Event");
                _showAppThread = new Thread(() =>
                {
                    while (!_exiting)
                    {
                        try
                        {
                            _showAppEvent.WaitOne();
                            if (_exiting || Dispatcher.HasShutdownStarted) break;
                            Dispatcher.BeginInvoke(() =>
                            {
                                if (MainWindow is MainWindow mw)
                                {
                                    mw.ShowDashboard(DashboardShowReason.SecondInstance);
                                }
                            });
                        }
                        catch (ObjectDisposedException) { break; }
                        catch (ThreadAbortException) { break; }
                        catch (Exception ex)
                        {
                            AppLogger.Error($"Show-app listener stopped: {ex}");
                            break;
                        }
                    }
                })
                {
                    IsBackground = true,
                    Name = "PreySense_ShowAppListener"
                };
                _showAppThread.Start();
            }
            catch { }

            bool startMinimized = e.Args.Any(arg =>
                arg.Equals("--minimized", StringComparison.OrdinalIgnoreCase) ||
                arg.Equals("-minimized", StringComparison.OrdinalIgnoreCase) ||
                arg.Equals("-hidden", StringComparison.OrdinalIgnoreCase) ||
                arg.Equals("--hidden", StringComparison.OrdinalIgnoreCase) ||
                arg.Equals("/minimized", StringComparison.OrdinalIgnoreCase) ||
                arg.Equals("/hidden", StringComparison.OrdinalIgnoreCase) ||
                arg.Equals("--tray", StringComparison.OrdinalIgnoreCase));

            // WPF's D3D9 display discovery can leave NVIDIA treating the process as a
            // legacy Direct3D application during an Advanced Optimus return (#154).
            // Retain the system D3D11 runtime while these windows exist. This creates no graphics device.
            if (!NativeLibrary.TryLoad(Path.Combine(Environment.SystemDirectory, "d3d11.dll"), out _direct3D11Module))
                AppLogger.Debug("Could not retain the Direct3D 11 runtime for Advanced Optimus compatibility.");

            var mainWindow = new MainWindow();
            MainWindow = mainWindow;
            var viewModel = (ViewModels.MainViewModel)mainWindow.DataContext;
            Services.OverlayBridge.StartIfNeeded();

            _startupBackgroundCts = new CancellationTokenSource();
            ScheduleStartupUpdateCheck(_startupBackgroundCts.Token);

            if (startMinimized)
            {
                // Stay tray-only while hidden; ShowInTaskbar=True on MainWindow shows it in taskbar once opened.
                mainWindow.WindowState = WindowState.Normal;
                mainWindow.Hide();
                viewModel.NotifyApplicationReady();
            }
            else
            {
                void OnFirstRender(object? sender, EventArgs args)
                {
                    mainWindow.ContentRendered -= OnFirstRender;
                    viewModel.NotifyApplicationReady();
                }
                mainWindow.ContentRendered += OnFirstRender;
                mainWindow.ShowDashboard();
            }
            _startupCompleted = true;
            Services.GameArtworkBitmapCache.ScheduleWarmup(mainWindow, viewModel, _startupBackgroundCts.Token);
            AppLogger.Info($"PreySense {typeof(App).Assembly.GetName().Version} started (PID {Environment.ProcessId}, minimized={startMinimized}).");
        }

        private static void OnConfigurationChanged(object? sender, Core.Configuration.ConfigurationChangeEventArgs e)
        {
            AppLogger.SetDebugLogging(e.Snapshot.General.DebugLogging);
            Core.Services.TemperatureDisplay.SetPreference(e.Snapshot.General.TemperatureUnit);
        }

        protected override void OnSessionEnding(SessionEndingCancelEventArgs e)
        {
            base.OnSessionEnding(e);
            if (e.Cancel || _sessionEnding)
                return;

            _sessionEnding = true;
            AppLogger.Info($"PreySense session ending (PID {Environment.ProcessId}, reason={e.ReasonSessionEnding}).");
            if (MainWindow?.DataContext is not ViewModels.MainViewModel vm)
            {
                AppLogger.Flush(TimeSpan.FromMilliseconds(500));
                return;
            }

            using var deadline = new CancellationTokenSource(TimeSpan.FromSeconds(4));
            var cleanup = vm.PrepareGameModeShutdownAsync(deadline.Token);
            if (!cleanup.IsCompleted)
            {
                // WPF must keep dispatching while the hardware worker restores owned state.
                var frame = new DispatcherFrame();
                _ = cleanup.WaitAsync(deadline.Token).ContinueWith(
                    task =>
                    {
                        if (task.IsFaulted)
                            AppLogger.Error($"Session-ending game restoration failed: {task.Exception}");
                        frame.Continue = false;
                    }, TaskScheduler.Default);
                Dispatcher.PushFrame(frame);
            }
            if (!cleanup.IsCompletedSuccessfully)
                AppLogger.Error("Session-ending game restoration did not complete within the shutdown budget.");
            AppLogger.Flush(TimeSpan.FromMilliseconds(500));
        }

        protected override void OnExit(ExitEventArgs e)
        {
            if (_diagnosticOnly || !_ownsSingleInstanceMutex)
            {
                AppLogger.Shutdown();
                _singleInstanceMutex?.Dispose();
                base.OnExit(e);
                return;
            }
            _exiting = true;
            try { _startupBackgroundCts?.Cancel(); } catch { }
            try { _showAppEvent?.Set(); } catch (ObjectDisposedException) { }
            try
            {
                if (MainWindow is MainWindow mw)
                    mw.DisposeSessionResources();
                else if (MainWindow?.DataContext is ViewModels.MainViewModel vm)
                    vm.PersistSessionSettings(includeLighting: false);
                Views.ModeToastWindow.Shutdown();
            }
            catch (Exception ex) { AppLogger.Error($"Application exit cleanup failed: {ex}"); }
            finally
            {
                AppLogger.Info($"PreySense shutting down (PID {Environment.ProcessId}).");
                if (_configuration is { } configuration)
                {
                    configuration.ConfigurationChanged -= OnConfigurationChanged;
                    try { configuration.Shutdown(); }
                    catch (Exception ex) { AppLogger.Error($"Configuration exit cleanup failed: {ex}"); }
                }
                AppLogger.Shutdown();
                try { _showAppThread?.Join(250); } catch { }
                _startupBackgroundCts?.Dispose();
                _startupBackgroundCts = null;
                _captureAutoHideScope?.Dispose();
                _captureAutoHideScope = null;
                _showAppEvent?.Dispose();
                if (_ownsSingleInstanceMutex) _singleInstanceMutex?.ReleaseMutex();
                _singleInstanceMutex?.Dispose();
            }

            try { base.OnExit(e); }
            finally
            {
                if (_direct3D11Module != 0)
                {
                    NativeLibrary.Free(_direct3D11Module);
                    _direct3D11Module = 0;
                }
            }
        }

        private static void ScheduleStartupUpdateCheck(CancellationToken cancellationToken)
        {
            if (cancellationToken.IsCancellationRequested || _exiting)
                return;
            Services.UpdateCheckService.StartAutoCheckScheduler(cancellationToken, TimeSpan.FromSeconds(5));
        }
    }
}
