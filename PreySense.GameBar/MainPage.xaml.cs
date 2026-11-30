using System;
using Microsoft.Gaming.XboxGameBar;
using PreySense.GameBar.Models;
using PreySense.GameBar.ViewModels;
using Windows.UI.Core;
using Windows.UI.Xaml;
using Windows.UI.Xaml.Controls;
using Windows.UI.Xaml.Navigation;

namespace PreySense.GameBar
{
    public sealed partial class MainPage : Page
    {
        private XboxGameBarWidget _widget;

        public MainPage()
        {
            InitializeComponent();
            ViewModel = new WidgetViewModel();
            DataContext = ViewModel;
            Loaded += MainPage_Loaded;
            Unloaded += MainPage_Unloaded;
            if (Application.Current != null)
            {
                Application.Current.Suspending += App_Suspending;
                Application.Current.Resuming += App_Resuming;
            }
        }

        public WidgetViewModel ViewModel { get; }

        protected override void OnNavigatedTo(NavigationEventArgs e)
        {
            base.OnNavigatedTo(e);

            XboxGameBarWidget widget = e.Parameter as XboxGameBarWidget;
            if (widget != null)
            {
                AttachWidget(widget);
            }
        }

        private void AttachWidget(XboxGameBarWidget widget)
        {
            DetachWidget();

            _widget = widget;
            _widget.HorizontalResizeSupported = true;
            _widget.VerticalResizeSupported = true;
            _widget.PinningSupported = true;
            _widget.MinWindowSize = new Windows.Foundation.Size(320, 360);
            _widget.MaxWindowSize = new Windows.Foundation.Size(720, 900);

            _widget.CompactModeEnabledChanged += Widget_CompactModeEnabledChanged;
            _widget.PinnedChanged += Widget_PinnedChanged;
            _widget.WindowBoundsChanged += Widget_WindowBoundsChanged;
            _widget.VisibleChanged += Widget_VisibleChanged;
            _widget.CloseRequested += Widget_CloseRequested;

            SyncWidgetState();
            if (_widget.Visible)
            {
                _ = ViewModel.ConnectAndSyncAsync();
            }
        }

        private void DetachWidget()
        {
            if (_widget == null)
            {
                return;
            }

            _widget.CompactModeEnabledChanged -= Widget_CompactModeEnabledChanged;
            _widget.PinnedChanged -= Widget_PinnedChanged;
            _widget.WindowBoundsChanged -= Widget_WindowBoundsChanged;
            _widget.VisibleChanged -= Widget_VisibleChanged;
            _widget.CloseRequested -= Widget_CloseRequested;
            _widget = null;
        }

        private async void MainPage_Loaded(object sender, RoutedEventArgs e)
        {
            if (_widget == null)
            {
                await ViewModel.ConnectAndSyncAsync();
            }
        }

        private void MainPage_Unloaded(object sender, RoutedEventArgs e)
        {
            Loaded -= MainPage_Loaded;
            Unloaded -= MainPage_Unloaded;
            if (Application.Current != null)
            {
                Application.Current.Suspending -= App_Suspending;
                Application.Current.Resuming -= App_Resuming;
            }
            DetachWidget();
            ViewModel.Dispose();
        }

        private void App_Suspending(object sender, Windows.ApplicationModel.SuspendingEventArgs e)
        {
            ViewModel.Disconnect();
        }

        private async void App_Resuming(object sender, object e)
        {
            await Dispatcher.RunAsync(CoreDispatcherPriority.Normal, async () =>
            {
                if (_widget == null || _widget.Visible)
                {
                    await ViewModel.ConnectAndSyncAsync();
                }
            });
        }

        private void SyncWidgetState()
        {
            if (_widget == null)
            {
                return;
            }

            ViewModel.IsCompactMode = _widget.CompactModeEnabled;
            ViewModel.IsPinned = _widget.Pinned;
            ViewModel.WidgetWidth = _widget.WindowBounds.Width > 0 ? _widget.WindowBounds.Width : 400;
        }

        private async void Widget_CompactModeEnabledChanged(XboxGameBarWidget sender, object args)
        {
            await Dispatcher.RunAsync(CoreDispatcherPriority.Normal, () =>
            {
                if (_widget != null)
                {
                    ViewModel.IsCompactMode = _widget.CompactModeEnabled;
                }
            });
        }

        private async void Widget_PinnedChanged(XboxGameBarWidget sender, object args)
        {
            await Dispatcher.RunAsync(CoreDispatcherPriority.Normal, () =>
            {
                if (_widget != null)
                {
                    ViewModel.IsPinned = _widget.Pinned;
                }
            });
        }

        private async void Widget_WindowBoundsChanged(XboxGameBarWidget sender, object args)
        {
            await Dispatcher.RunAsync(CoreDispatcherPriority.Normal, () =>
            {
                if (_widget != null && _widget.WindowBounds.Width > 0)
                {
                    ViewModel.WidgetWidth = _widget.WindowBounds.Width;
                }
            });
        }

        private async void Widget_VisibleChanged(XboxGameBarWidget sender, object args)
        {
            await Dispatcher.RunAsync(CoreDispatcherPriority.Normal, async () =>
            {
                if (_widget == null)
                {
                    return;
                }

                if (_widget.Visible)
                {
                    await ViewModel.ConnectAndSyncAsync();
                }
                else
                {
                    ViewModel.Disconnect();
                }
            });
        }

        private void Widget_CloseRequested(XboxGameBarWidget sender, XboxGameBarWidgetCloseRequestedEventArgs args)
        {
            ViewModel.Disconnect();
            DetachWidget();
        }

        private void ModeEco_Click(object sender, RoutedEventArgs e)
        {
            ViewModel.SelectedMode = PerformanceMode.Eco;
        }

        private void ModeQuiet_Click(object sender, RoutedEventArgs e)
        {
            ViewModel.SelectedMode = PerformanceMode.Quiet;
        }

        private void ModeBalanced_Click(object sender, RoutedEventArgs e)
        {
            ViewModel.SelectedMode = PerformanceMode.Balanced;
        }

        private void ModePerformance_Click(object sender, RoutedEventArgs e)
        {
            ViewModel.SelectedMode = PerformanceMode.Performance;
        }

        private void ModeTurbo_Click(object sender, RoutedEventArgs e)
        {
            ViewModel.SelectedMode = PerformanceMode.Turbo;
        }

        private void FanAuto_Click(object sender, RoutedEventArgs e)
        {
            ViewModel.SelectedFanMode = FanMode.Auto;
        }

        private void FanMax_Click(object sender, RoutedEventArgs e)
        {
            ViewModel.SelectedFanMode = FanMode.Max;
        }

        private void FanCustom_Click(object sender, RoutedEventArgs e)
        {
            ViewModel.SelectedFanMode = FanMode.Custom;
        }
    }
}
