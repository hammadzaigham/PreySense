using System.Collections.ObjectModel;
using System.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using PreySense.Core.Configuration;
using PreySense.Rgb;

namespace PreySense.Frontend.ViewModels;

public partial class MainViewModel
{
    private int _modeLightingBrightness = 100;
    public int ModeLightingBrightness
    {
        get => _modeLightingBrightness;
        set
        {
            int brightness = Math.Clamp(value, 0, 100);
            if (!SetProperty(ref _modeLightingBrightness, brightness)) return;
            OnPropertyChanged(nameof(SecondaryBrightness));
            NotifySecondaryLightingState();
            if (_isLoadingLighting) return;
            NoteUserLightingSelectionChanged();
            ConfigurationService.Instance.Update(config => config.Lighting.ModeBrightness = brightness);
            if (!_disposed && _dispatcher != null) _ = ApplySharedModePaletteAsync();
        }
    }

    internal void StepSharedModeBrightness(int delta) =>
        ModeLightingBrightness = StepFnBrightness(ModeLightingBrightness, delta);

    private Dictionary<string, string> _keyboardPowerModeColors = new();
    public ObservableCollection<ModePowerModeColorEditor> KeyboardModeColorEditors { get; } = new();
    private ModePowerModeColorEditor? _selectedKeyboardModeColor;
    public ModePowerModeColorEditor? SelectedKeyboardModeColor
    {
        get => _selectedKeyboardModeColor;
        set
        {
            if (SetProperty(ref _selectedKeyboardModeColor, value))
                OnPropertyChanged(nameof(HasSelectedKeyboardModeColor));
        }
    }
    public bool HasSelectedKeyboardModeColor => SelectedKeyboardModeColor != null;

    private void LoadKeyboardModeColors(IReadOnlyDictionary<string, string>? colors)
    {
        _modeLightingBrightness = ConfigurationService.Instance.GetLightingSettings().ModeBrightness;
        OnPropertyChanged(nameof(ModeLightingBrightness));
        _keyboardPowerModeColors = ModeKeyLighting.OnlyCustomOverrides(colors);
        foreach (var editor in KeyboardModeColorEditors)
            editor.PropertyChanged -= OnKeyboardModeColorEdited;
        KeyboardModeColorEditors.Clear();
        foreach (var slot in ModeKeyLighting.Slots)
        {
            var editor = new ModePowerModeColorEditor(slot.PowerMode, slot.Name, slot.DefaultHex,
                ModeKeyLighting.SharedColorFor(_keyboardPowerModeColors, slot.PowerMode));
            editor.PropertyChanged += OnKeyboardModeColorEdited;
            KeyboardModeColorEditors.Add(editor);
        }
        SelectedKeyboardModeColor = KeyboardModeColorEditors.FirstOrDefault(e => e.PowerMode == ActivePowerMode)
            ?? KeyboardModeColorEditors.FirstOrDefault();
    }

    [RelayCommand]
    public void ResetModeColors()
    {
        bool wasLoading = _isLoadingLighting;
        _isLoadingLighting = true;
        try
        {
            _keyboardPowerModeColors = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (var editor in KeyboardModeColorEditors)
                editor.ColorHex = editor.DefaultHex;
            ConfigurationService.Instance.Update(config =>
                config.Lighting.PowerModeColors = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase));
        }
        finally
        {
            _isLoadingLighting = wasLoading;
        }
        NoteUserLightingSelectionChanged();
        UpdateKeyboardForMode(ActivePowerMode);
        NotifySecondaryLightingState();
        if (_disposed || _dispatcher == null) return;
        _ = ApplySharedModePaletteAsync();
    }

    private void OnKeyboardModeColorEdited(object? sender, PropertyChangedEventArgs e)
    {
        if (_isLoadingLighting || e.PropertyName != nameof(ModePowerModeColorEditor.ColorHex)) return;
        NoteUserLightingSelectionChanged();
        _keyboardPowerModeColors = ModeKeyLighting.OnlyCustomOverrides(KeyboardModeColorEditors
            .ToDictionary(editor => ModeKeyLighting.Key(editor.PowerMode), editor => editor.ColorHex));
        ConfigurationService.Instance.Update(config =>
            config.Lighting.PowerModeColors = new(_keyboardPowerModeColors, StringComparer.OrdinalIgnoreCase));
        // Editing a different slot must not repaint the current mode or move selection.
        if (sender is not ModePowerModeColorEditor edited || edited.PowerMode != ActivePowerMode) return;
        UpdateKeyboardForMode(ActivePowerMode);
        NotifySecondaryLightingState();
        if (_disposed || _dispatcher == null) return;
        _ = ApplySharedModePaletteAsync();
    }
    internal async Task ApplySharedModePaletteAsync(bool restoreSyncedCover = false,
        bool restoreTimeout = false, Func<bool>? stillCurrent = null)
    {
        if (_disposed) return;
        LightingWork work = LightingWork.None;
        if (_lightingWorker != null && _dispatcher != null && _zoneHexColors != null)
        {
            bool keyboardMode = string.Equals(_lightingEffectTag, "MODE", StringComparison.OrdinalIgnoreCase)
                || string.Equals(_lightingEffectTag, "HW:Mode", StringComparison.OrdinalIgnoreCase);
            if (keyboardMode) work |= LightingWork.Keyboard;
            if (CoverLightingMode == 4 || (IsCoverSyncWithKeyboard && (keyboardMode || restoreSyncedCover)))
                work |= LightingWork.Cover;
            if (work != LightingWork.None) await QueueLighting(work | LightingWork.Restore);
        }
        if (_disposed || stillCurrent?.Invoke() == false) return;
        bool wroteSharedHid = await Task.Run(() => ReapplyExtendedModeLighting(
            includeOtherHotkeyProfiles: restoreSyncedCover, primaryIncluded: work.HasFlag(LightingWork.Keyboard)));
        bool primaryWrite = work.HasFlag(LightingWork.Keyboard) || (work.HasFlag(LightingWork.Cover) && _hw.IsCoverLightingAvailable);
        if (!_disposed && stillCurrent?.Invoke() != false && (restoreTimeout || wroteSharedHid || primaryWrite))
            await QueueLighting(LightingWork.Timeout);
    }
}

