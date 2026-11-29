using System.ComponentModel;
using System.Windows;
using PreySense.Core.Driver;
using PreySense.Frontend.ViewModels;

namespace PreySense.Frontend.Views;

public partial class GamesWindow : Window
{
    private bool _updatingEditor;
    private MainViewModel? _viewModel;

    private void GameEnabled_Changed(object sender, RoutedEventArgs e)
    {
        if (sender is System.Windows.Controls.Primitives.ToggleButton { DataContext: PreySense.Mode.GameProfile game } toggle
            && _viewModel is { } vm)
        {
            game.Enabled = toggle.IsChecked == true;
            if (ReferenceEquals(vm.SelectedGameProfile, game)) vm.SelectedGameEnabled = game.Enabled;
            if (IsLoaded && !_updatingEditor)
                SaveSelectedProfileWithPendingInputs();
        }
    }

    public GamesWindow()
    {
        InitializeComponent();
        MaxHeight = Math.Max(400, SystemParameters.WorkArea.Height - 48);
        UpdateScrollLimit();
        Loaded += async (_, _) =>
        {
            try
            {
                UpdateScrollLimit();
                if (_viewModel is { } vm) await vm.RefreshGpuPowerCapAsync();
            }
            catch (Exception ex)
            {
                AppLogger.Error($"GamesWindow_Loaded: {ex}");
            }
        };
        IsVisibleChanged += (_, _) => { if (IsVisible) LoadGameControls(); };
        DataContextChanged += (_, _) =>
        {
            if (_viewModel is not null) _viewModel.PropertyChanged -= ViewModelChanged;
            _viewModel = DataContext as MainViewModel;
            if (_viewModel is not null) _viewModel.PropertyChanged += ViewModelChanged;
            LoadGameControls();
        };
        Closed += (_, _) => { if (_viewModel is not null) _viewModel.PropertyChanged -= ViewModelChanged; };
    }

    private void UpdateScrollLimit()
    {
        var available = new Size(Width, double.PositiveInfinity);
        GamesTitleBar.Measure(available);
        GamesFooter.Measure(available);
        GamesScroll.MaxHeight = Math.Max(1, MaxHeight - GamesTitleBar.DesiredSize.Height - GamesFooter.DesiredSize.Height);
        InvalidateMeasure();
    }

    private void ViewModelChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(MainViewModel.SelectedGameProfile) or nameof(MainViewModel.SelectedGameModeName)
            or nameof(MainViewModel.GpuPowerCapState)) LoadGameControls();
    }

    private void LoadGameControls()
    {
        _updatingEditor = true;
        try
        {
            var game = _viewModel?.SelectedGameProfile;
            GameTauSlider.Maximum = CpuPowerLimitConfiguration.TauSliderMaximum;
            GameTauSlider.Value = CpuPowerLimitConfiguration.TauStepIndex(game?.TauSeconds ?? 0);
            var state = _viewModel?.GpuPowerCapState;
            GameGpuPowerPanel.IsEnabled = state is not null;
            GameGpuPowerCap.Minimum = state?.MinimumWatts ?? 5;
            int? target = game is null ? null : _viewModel?.GetGameGpuCapTarget(game);
            GameGpuPowerCap.Maximum = state?.MaximumWatts ?? Math.Max(5, game?.GpuPowerCapWatts ?? 5);
            GameGpuPowerCap.Value = MainViewModel.SnapToFiveWatts(target ?? 5, (int)GameGpuPowerCap.Minimum, (int)GameGpuPowerCap.Maximum);
            GameGpuPowerCap.ValueText = target.HasValue && (state is not null || game?.GpuPowerCapWatts.HasValue == true)
                ? $"{GameGpuPowerCap.Value:0} W" : "—";
            UpdateLabels();
        }
        finally { _updatingEditor = false; }
    }

    private void UpdateLabels()
    {
        if (GameTauLabel is null) return;
        int seconds = CpuPowerLimitConfiguration.TauSecondsForIndex((int)Math.Round(GameTauSlider.Value));
        string tau = CpuPowerLimitConfiguration.FormatTauSelection(seconds);
        GameTauLabel.Text = tau == "Off" ? Services.LocalizationService.Translate(tau) : tau;
    }

    private void GameTau_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        UpdateLabels();
        if (!_updatingEditor && _viewModel?.SelectedGameProfile is { } game)
            game.TauSeconds = CpuPowerLimitConfiguration.TauSecondsForIndex((int)Math.Round(GameTauSlider.Value));
    }

    private void GameGpuCap_DraftChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        if (!_updatingEditor)
        {
            int watts = MainViewModel.SnapToFiveWatts(e.NewValue, (int)GameGpuPowerCap.Minimum, (int)GameGpuPowerCap.Maximum);
            GameGpuPowerCap.ValueText = $"{watts} W";
        }
    }

    private void GameGpuCap_ValueChanged(object sender, RoutedPropertyChangedEventArgs<double> e)
    {
        GameGpuCap_DraftChanged(sender, e);
        if (!_updatingEditor && _viewModel?.SelectedGameProfile is { } game)
            game.GpuPowerCapWatts = MainViewModel.SnapToFiveWatts(e.NewValue, (int)GameGpuPowerCap.Minimum, (int)GameGpuPowerCap.Maximum);
    }

    private void SaveSelectedProfileWithPendingInputs()
    {
        GamePl1.CommitText();
        GamePl2.CommitText();
        if (_viewModel?.SelectedGameProfile is { } game)
        {
            if (game.ApplyGpuLimits && _viewModel?.GpuPowerCapState is not null)
                game.GpuPowerCapWatts = (int)Math.Round(GameGpuPowerCap.Value);
            game.CpuPl1Watts = double.IsFinite(GamePl1.Value) ? (int)Math.Round(GamePl1.Value) : null;
            game.CpuPl2Watts = double.IsFinite(GamePl2.Value) ? (int)Math.Round(GamePl2.Value) : null;
        }
        _viewModel?.SaveSelectedGameProfile();
    }

    private void SaveGame_Click(object sender, RoutedEventArgs e)
    {
        SaveSelectedProfileWithPendingInputs();
    }
}
