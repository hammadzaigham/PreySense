using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.Json.Serialization;
using PreySense.Core.Hardware;

namespace PreySense.Core.Configuration
{
    /// <summary>
    /// Thread-safe configuration service: typed access, coalesced persistence,
    /// atomic flushed writes, schema migration, and change notifications.
    /// </summary>
    public sealed class ConfigurationService : IDisposable
    {
        public const string ConfigFileName = "preysense.json";
        public static readonly TimeSpan DefaultCoalesceDelay = TimeSpan.FromMilliseconds(200);
        public static readonly TimeSpan MaxCoalesceDelay = TimeSpan.FromSeconds(2);

        internal static readonly JsonSerializerOptions SerializerOptions = new()
        {
            WriteIndented = true,
            IndentSize = 2,
            NewLine = "\n",
            PropertyNameCaseInsensitive = true,
            DefaultIgnoreCondition = JsonIgnoreCondition.Never
        };

        private static readonly JsonSerializerOptions CloneSerializerOptions = new()
        {
            WriteIndented = false,
            PropertyNameCaseInsensitive = true,
            DefaultIgnoreCondition = JsonIgnoreCondition.Never
        };

        internal static string? SingletonConfigPath { private get; set; }
        private static readonly Lazy<ConfigurationService> _instance = new(() => new ConfigurationService(SingletonConfigPath));
        public static ConfigurationService Instance => _instance.Value;

        private readonly object _gate = new();
        private readonly string _configFilePath;
        private PreySenseConfig _currentConfig;
        private string? _persistedJson;
        private DateTime _persistedLastWriteTimeUtc;
        private long _persistedLength = -1;
        private long _revision;
        private long _persistedRevision;
        private bool _persistPending;
        private bool _shuttingDown;
        private bool _disposed;
        private CancellationTokenSource? _coalesceCts;
        private Task _persistLoop = Task.CompletedTask;
        private DateTime _coalesceStartedUtc;
        private readonly TimeSpan _coalesceDelay;
        private string? _cachedProtectedKey;
        private string? _cachedPlaintextKey;

        public string ConfigPath => _configFilePath;
        public long Revision { get { lock (_gate) return _revision; } }
        public long PersistedRevision { get { lock (_gate) return _persistedRevision; } }

        /// <summary>Temp/orphan prefix matches this document's file name so parallel configs in one directory do not collide.</summary>
        private string AtomicTempNamePrefix =>
            string.IsNullOrWhiteSpace(Path.GetFileName(_configFilePath)) ? ConfigFileName : Path.GetFileName(_configFilePath);

        public event EventHandler<ConfigurationChangeEventArgs>? ConfigurationChanged;

        public static string DefaultConfigDirectory
        {
            get
            {
                string? baseDir = AppContext.BaseDirectory;
                if (string.IsNullOrWhiteSpace(baseDir))
                    baseDir = Path.GetDirectoryName(Environment.ProcessPath);
                return string.IsNullOrWhiteSpace(baseDir) ? Directory.GetCurrentDirectory() : baseDir;
            }
        }

        public ConfigurationService(string? customPath = null, TimeSpan? coalesceDelay = null)
        {
            _configFilePath = !string.IsNullOrWhiteSpace(customPath)
                ? customPath
                : Path.Combine(DefaultConfigDirectory, ConfigFileName);
            _coalesceDelay = coalesceDelay ?? DefaultCoalesceDelay;
            string? dir = Path.GetDirectoryName(_configFilePath);
            AtomicJsonDocumentStore.CleanupOrphanTemps(
                string.IsNullOrWhiteSpace(dir) ? DefaultConfigDirectory : dir,
                AtomicTempNamePrefix);
            _currentConfig = LoadOrInitialize();
        }

        public PreySenseConfig GetCurrent()
        {
            lock (_gate)
                return CloneWithCredentials();
        }

        public BatteryConfig GetBatterySettings()
        {
            lock (_gate)
                return _currentConfig.Battery.Clone();
        }

        public GeneralConfig GetGeneralSettings()
        {
            lock (_gate)
                return _currentConfig.General.Clone();
        }

        public LightingConfig GetLightingSettings()
        {
            lock (_gate)
                return _currentConfig.Lighting.Clone();
        }

        public TuningConfig GetTuningSettings()
        {
            lock (_gate)
                return _currentConfig.Tuning.Clone();
        }

        public OverlayConfig GetOverlaySettings()
        {
            lock (_gate)
                return _currentConfig.Overlay.Clone();
        }

        public IReadOnlyList<Mode.GameProfile> GetGameProfiles()
        {
            lock (_gate)
                return _currentConfig.Games.Profiles.Select(profile => profile.Copy()).ToArray();
        }

        /// <summary>Only the resolver settings, without cloning the game library for each visible card.</summary>
        public GamesConfig GetArtworkSettings()
        {
            lock (_gate)
                return new GamesConfig
                {
                    ArtworkCacheEnabled = _currentConfig.Games.ArtworkCacheEnabled,
                    SteamGridDbApiKey = ReadCredential(_currentConfig.Games.SteamGridDbApiKeyProtected)
                };
        }

        internal JsonElement? GetAdvancedCpuTuning()
        {
            lock (_gate)
                return _currentConfig.AdditionalSettings is { } settings &&
                    settings.TryGetValue(CpuAdvancedTuning.ConfigurationKey, out JsonElement value)
                    ? value : null;
        }

        internal CpuThermalLimitSettings? GetCpuThermalLimit()
        {
            lock (_gate)
                return _currentConfig.Tuning.CpuThermalLimit;
        }

        public PreySenseConfig Reload()
        {
            lock (_gate)
            {
                ThrowIfDisposed();
                long nextRevision = _revision + 1;
                _currentConfig = LoadOrInitialize();
                CancelCoalesceLocked();
                _persistPending = false;
                _revision = nextRevision;
                _persistedRevision = _revision;
                return CloneWithCredentials();
            }
        }

        /// <summary>Validates and persists immediately (durable commit).</summary>
        public ConfigurationPersistResult Save(PreySenseConfig config)
        {
            if (config == null) throw new ArgumentNullException(nameof(config));
            lock (_gate)
            {
                ThrowIfDisposed();
                if (_shuttingDown)
                    throw new InvalidOperationException("Configuration is shutting down.");
                var snapshot = Clone(config);
                snapshot.SchemaVersion = PreySenseConfig.CurrentSchemaVersion;
                Validate(snapshot);
                ExtractCredentials(snapshot);
                return PersistLocked(snapshot, origin: "Save", raiseAccepted: true);
            }
        }

        /// <summary>Mutates and persists immediately (durable). Preferred for verified hardware writes and explicit Saves.
        /// Throws if the disk write fails; in-memory state is unchanged on failure.</summary>
        public void Update(Action<PreySenseConfig> mutator)
        {
            var result = UpdateCore(mutator, durable: true, origin: "Update");
            if (!result.Succeeded && result.Error is not null)
                throw result.Error;
        }

        /// <summary>Mutates in memory and schedules a coalesced disk write. Call <see cref="Flush"/> before relying on disk.</summary>
        public void ScheduleUpdate(Action<PreySenseConfig> mutator) =>
            UpdateCore(mutator, durable: false, origin: "Schedule");

        /// <summary>Mutates and persists immediately; returns the persist result (does not throw on I/O failure).</summary>
        public ConfigurationPersistResult Commit(Action<PreySenseConfig> mutator) =>
            UpdateCore(mutator, durable: true, origin: "Commit");

        private ConfigurationPersistResult UpdateCore(Action<PreySenseConfig> mutator, bool durable, string? origin)
        {
            if (mutator == null) throw new ArgumentNullException(nameof(mutator));
            lock (_gate)
            {
                ThrowIfDisposed();
                if (_shuttingDown)
                    throw new InvalidOperationException("Configuration is shutting down.");

                var draft = CloneWithCredentials();
                mutator(draft);
                // Own a fresh clone so callers cannot mutate the live snapshot via the mutator argument.
                var owned = Clone(draft);
                owned.Overlay.Slots ??= OverlayConfig.CreateDefaultSlots();
                owned.SchemaVersion = PreySenseConfig.CurrentSchemaVersion;
                Validate(owned);
                owned.Overlay.NormalizeCoupledSlots();
                ExtractCredentials(owned);

                if (durable)
                {
                    // Accept in memory only after a successful durable write.
                    return PersistLocked(owned, origin ?? "Commit", raiseAccepted: true);
                }

                _currentConfig = owned;
                _revision++;
                RaiseChangedLocked(ConfigurationPersistKind.AcceptedInMemory, origin);
                SchedulePersistLocked();
                return ConfigurationPersistResult.Ok(_revision, _persistedRevision);
            }
        }

        public PreySenseConfig ResetToDefaults()
        {
            lock (_gate)
            {
                ThrowIfDisposed();
                if (_shuttingDown)
                    throw new InvalidOperationException("Configuration is shutting down.");
                var defaults = new PreySenseConfig { SchemaVersion = PreySenseConfig.CurrentSchemaVersion };
                _cachedProtectedKey = null;
                _cachedPlaintextKey = null;
                var result = PersistLocked(defaults, origin: "Reset", raiseAccepted: true);
                if (!result.Succeeded && result.Error != null)
                    throw result.Error;
                return CloneWithCredentials();
            }
        }

        public ConfigurationPersistResult Flush()
        {
            lock (_gate)
            {
                if (_shuttingDown || _disposed)
                    return ConfigurationPersistResult.Ok(_revision, _persistedRevision, skipped: true);
                CancelCoalesceLocked();
                if (!_persistPending && _revision == _persistedRevision)
                    return ConfigurationPersistResult.Ok(_revision, _persistedRevision, skipped: true);
                return PersistLocked(Clone(_currentConfig), origin: "Flush", raiseAccepted: false);
            }
        }

        public Task<ConfigurationPersistResult> FlushAsync() =>
            Task.Run(Flush);

        /// <summary>Blocks new mutations, flushes pending persistence, then disposes coalesce state.</summary>
        public ConfigurationPersistResult Shutdown()
        {
            lock (_gate)
            {
                if (_disposed) return ConfigurationPersistResult.Ok(_revision, _persistedRevision, skipped: true);
                _shuttingDown = true;
                CancelCoalesceLocked();
                ConfigurationPersistResult result = !_persistPending && _revision == _persistedRevision
                    ? ConfigurationPersistResult.Ok(_revision, _persistedRevision, skipped: true)
                    : PersistLocked(Clone(_currentConfig), origin: "Shutdown", raiseAccepted: false);
                _cachedProtectedKey = null;
                _cachedPlaintextKey = null;
                _disposed = true;
                return result;
            }
        }

        public void Dispose() => Shutdown();

        public void SetSteamGridDbApiKey(string? apiKey)
        {
            Update(cfg =>
            {
                cfg.Games.SteamGridDbApiKey = string.IsNullOrWhiteSpace(apiKey) ? null : apiKey.Trim();
                if (cfg.Games.SteamGridDbApiKey is null)
                    cfg.Games.SteamGridDbApiKeyProtected = null;
            });
        }

        public static void Validate(PreySenseConfig config)
        {
            if (config.General.Theme is { } theme && !Enum.IsDefined(theme))
                throw new ArgumentOutOfRangeException("General.Theme", "Choose a supported application theme.");
            if (!Enum.IsDefined(config.General.AccentMode))
                throw new ArgumentOutOfRangeException("General.AccentMode", "Choose a supported accent mode.");
            if (!ThemePalettes.IsRgb(config.General.CustomAccentColor))
                throw new ArgumentException("Custom accent color must be #RRGGBB.", "General.CustomAccentColor");
            if (config.General.CustomTheme is { } custom && !ThemePalettes.IsReadable(custom))
                throw new ArgumentException("Custom theme colors must be valid and readable.");
            if (config.General.Hotkeys is null || config.General.Hotkeys.Normalize() != config.General.Hotkeys)
                throw new ArgumentException("Invalid or duplicate shortcut.");
            if (!Enum.IsDefined(config.General.ModeKeyBehavior))
                throw new ArgumentException("Invalid Mode Key behavior.");
            if (config.SchemaVersion != PreySenseConfig.CurrentSchemaVersion)
                throw new ArgumentOutOfRangeException(nameof(config.SchemaVersion),
                    $"This build requires SchemaVersion {PreySenseConfig.CurrentSchemaVersion}.");

            if (config.Fans.Calibration is { } cal)
            {
                if (cal.CpuMeasuredMaxRpm is < 1 or > 65535)
                    throw new ArgumentOutOfRangeException("Fans.Calibration.CpuMeasuredMaxRpm", "CPU measured maximum fan RPM must be between 1 and 65535.");
                if (cal.GpuMeasuredMaxRpm is < 1 or > 65535)
                    throw new ArgumentOutOfRangeException("Fans.Calibration.GpuMeasuredMaxRpm", "GPU measured maximum fan RPM must be between 1 and 65535.");
            }

            ValidateModeTuning("Quiet", config.Tuning.Quiet, 0x00);
            ValidateModeTuning("Eco", config.Tuning.Eco, 0x06);
            ValidateModeTuning("Balanced", config.Tuning.Balanced, 0x01);
            ValidateModeTuning("Performance", config.Tuning.Performance, 0x04);
            ValidateModeTuning("Turbo", config.Tuning.Turbo, 0x05);
            config.Tuning.FactoryDefaults ??= new();
            if (config.Tuning.FactoryDefaults is { Count: > 0 })
            {
                foreach (var entry in config.Tuning.FactoryDefaults)
                    NormalizeModeTuning(entry.Value);
                if (!config.Tuning.HasFactoryDefaults)
                    throw new ArgumentException("Factory defaults are incomplete for one or more modes.");
                foreach (var entry in config.Tuning.FactoryDefaults)
                    ValidateModeTuning("FactoryDefaults." + entry.Key, entry.Value, allowMeasuredLimits: true);
            }
            if (config.Tuning.FactoryStaticCpuPl1Watts is not null || config.Tuning.FactoryStaticCpuPl2Watts is not null)
            {
                if (!config.Tuning.HasFactoryStaticCpuLimits)
                    throw new ArgumentException("FactoryStaticCpuPl1Watts/FactoryStaticCpuPl2Watts must both be valid PL1/PL2 watts.");
            }

            if (config.Battery.UsbPowerOffChargingCutoffPercent is not (0 or 10 or 20 or 30))
                throw new ArgumentOutOfRangeException(nameof(config.Battery.UsbPowerOffChargingCutoffPercent), "USB power-off charging cutoff must be 0, 10, 20 or 30 percent.");

            ValidatePowerMode(nameof(config.Session.ActivePowerMode), config.Session.ActivePowerMode);
            ValidatePowerMode(nameof(config.Session.AcPowerMode), config.Session.AcPowerMode);
            ValidatePowerMode(nameof(config.Session.BatteryPowerMode), config.Session.BatteryPowerMode);

            if (config.Session.GpuModePreference is < 0 or > 2)
                throw new ArgumentOutOfRangeException(nameof(config.Session.GpuModePreference), "GpuModePreference must be 0, 1, or 2.");

            if (!Enum.IsDefined(config.Overlay.Theme))
                throw new ArgumentOutOfRangeException("Overlay.Theme", "Choose a supported overlay theme.");
            if (config.Overlay.ScalePercent is < 50 or > 200)
                throw new ArgumentOutOfRangeException(nameof(config.Overlay.ScalePercent), "Overlay scale percent must be between 50 and 200.");
            if (config.Overlay.BackgroundAlphaPercent is < 0 or > 100)
                throw new ArgumentOutOfRangeException(nameof(config.Overlay.BackgroundAlphaPercent), "Overlay background alpha must be between 0 and 100.");
            if (config.Overlay.TextAlphaPercent is < 0 or > 100)
                throw new ArgumentOutOfRangeException(nameof(config.Overlay.TextAlphaPercent), "Overlay text alpha must be between 0 and 100.");

            ValidateHexColor(config.Overlay.BackgroundColorHex);
            ValidateHexColor(config.Overlay.CpuTextColorHex);
            ValidateHexColor(config.Overlay.GpuTextColorHex);
            if (config.Overlay.CornerRadiusPixels is < 0 or > 16)
                throw new ArgumentOutOfRangeException(nameof(config.Overlay.CornerRadiusPixels), "Overlay corner radius must be 0-16 base pixels.");
            if (config.Overlay.EntryGapPixels is < 0 or > 24)
                throw new ArgumentOutOfRangeException(nameof(config.Overlay.EntryGapPixels), "Overlay entry gap must be 0-24 base pixels.");
            config.Overlay.EnsureDeviceMetricsVisible();

            if (config.Overlay.Slots == null)
                config.Overlay.Slots = new List<OverlaySlotConfig>();

            foreach (var slot in config.Overlay.Slots)
            {
                if (slot == null) throw new ArgumentNullException(nameof(slot), "Overlay slot cannot be null.");
                slot.CpuMetric = PreySense.Core.Services.TelemetrySelection.NormalizeCpu(slot.CpuMetric);
                slot.GpuMetric = PreySense.Core.Services.TelemetrySelection.NormalizeGpu(slot.GpuMetric);
            }

            if (config.Lighting.ModeBrightness is < 0 or > 100)
                throw new ArgumentOutOfRangeException(nameof(config.Lighting.ModeBrightness), "Mode brightness must be 0-100.");
            config.Lighting.PowerModeColors ??= new();
            PreySense.Rgb.OemLightingController.ValidatePowerModeColors(config.Lighting.PowerModeColors);
            config.Lighting.Devices ??= new();
            if (config.Lighting.Devices.Count > 128) throw new ArgumentException("Too many lighting device profiles.");
            foreach (var profile in config.Lighting.Devices.Values) PreySense.Rgb.OemLightingController.Validate(profile);
            if (config.Lighting.Keyboard.Brightness is < 0 or > 100)
                throw new ArgumentOutOfRangeException(nameof(config.Lighting.Keyboard.Brightness), "Keyboard brightness must be 0-100.");
            if (config.Lighting.Keyboard.Speed is < 0 or > 100)
                throw new ArgumentOutOfRangeException(nameof(config.Lighting.Keyboard.Speed), "Keyboard speed must be 0-100.");
            if (config.Lighting.Keyboard.SelectedZone is < 1 or > 4)
                throw new ArgumentOutOfRangeException(nameof(config.Lighting.Keyboard.SelectedZone), "Selected zone must be 1-4.");
            if (config.Lighting.Cover.Brightness is < 0 or > 100)
                throw new ArgumentOutOfRangeException(nameof(config.Lighting.Cover.Brightness), "Cover brightness must be 0-100.");
            if (config.Lighting.Cover.Speed is < 0 or > 100)
                throw new ArgumentOutOfRangeException(nameof(config.Lighting.Cover.Speed), "Cover speed must be 0-100.");

            config.Games ??= new GamesConfig();
            config.Games.Enabled = true;
            config.Games.ArtworkCacheEnabled = true;
            config.Games.ScanDirectories ??= new();
            config.Games.Profiles ??= new();
            if (config.Games.Profiles.Count > 2048)
                throw new ArgumentException("Too many game profiles.");
            foreach (var profile in config.Games.Profiles)
            {
                if (profile == null) throw new ArgumentNullException(nameof(profile), "Game profile cannot be null.");
                profile.RuntimeExecutables ??= new();
                if (string.IsNullOrWhiteSpace(profile.Id))
                    profile.Id = Guid.NewGuid().ToString("D");
                ValidateGameProfile(profile);
            }
        }

        public static void ValidateGameProfile(PreySense.Mode.GameProfile profile)
        {
            ArgumentNullException.ThrowIfNull(profile);
            if (!Enum.IsDefined(profile.FanMode))
                throw new ArgumentOutOfRangeException(nameof(profile.FanMode));
            if (profile.PowerMode is not (0 or 1 or 4 or 5 or 6))
                throw new ArgumentOutOfRangeException(nameof(profile.PowerMode), "Game PowerMode must be 0, 1, 4, 5, or 6.");
            if (profile.CpuPl1Watts is < Driver.CpuPowerLimitConfiguration.MinPowerLimitWatts or > Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts)
                throw new ArgumentOutOfRangeException(nameof(profile.CpuPl1Watts));
            if (profile.CpuPl2Watts is < Driver.CpuPowerLimitConfiguration.MinPowerLimitWatts or > Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts)
                throw new ArgumentOutOfRangeException(nameof(profile.CpuPl2Watts));
            if (profile.TauSeconds is < 0 or > 449)
                throw new ArgumentOutOfRangeException(nameof(profile.TauSeconds));
            if (profile.CpuBoostMode is < 0 or > 6)
                throw new ArgumentOutOfRangeException(nameof(profile.CpuBoostMode));
            if (profile.CpuPCoreMaxFrequencyMhz is < 0 or > 10000)
                throw new ArgumentOutOfRangeException(nameof(profile.CpuPCoreMaxFrequencyMhz));
            if (profile.CpuECoreMaxFrequencyMhz is < 0 or > 10000)
                throw new ArgumentOutOfRangeException(nameof(profile.CpuECoreMaxFrequencyMhz));
            if (profile.GpuPowerCapWatts is < 5 or > 999)
                throw new ArgumentOutOfRangeException(nameof(profile.GpuPowerCapWatts));
        }

        private static void ValidateHexColor(string? color)
        {
            if (color == null || color.Length != 7 || color[0] != '#' ||
                !uint.TryParse(color.AsSpan(1), System.Globalization.NumberStyles.AllowHexSpecifier,
                    System.Globalization.CultureInfo.InvariantCulture, out _))
                throw new ArgumentException("Overlay colors must use #RRGGBB hexadecimal notation.");
        }

        private static void ValidatePowerMode(string name, byte mode)
        {
            if (mode is not (0 or 1 or 4 or 5 or 6))
                throw new ArgumentOutOfRangeException(name, $"{name} must be 0, 1, 4, 5, or 6.");
        }

        private static void ValidateModeTuning(string modeName, ModeTuningConfig mode, byte? acerMode = null, bool allowMeasuredLimits = false)
        {
            NormalizeModeTuning(mode, acerMode);

            int maxWatts = allowMeasuredLimits ? 1000 : Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts;
            if (mode.CpuPl1Watts is < Driver.CpuPowerLimitConfiguration.MinPowerLimitWatts || mode.CpuPl1Watts > maxWatts)
                throw new ArgumentOutOfRangeException($"Tuning.{modeName}.CpuPl1Watts", $"PL1 for {modeName} must be between {Driver.CpuPowerLimitConfiguration.MinPowerLimitWatts}W and {maxWatts}W.");
            if (mode.CpuPl2Watts is < Driver.CpuPowerLimitConfiguration.MinPowerLimitWatts || mode.CpuPl2Watts > maxWatts)
                throw new ArgumentOutOfRangeException($"Tuning.{modeName}.CpuPl2Watts", $"PL2 for {modeName} must be between {Driver.CpuPowerLimitConfiguration.MinPowerLimitWatts}W and {maxWatts}W.");
            if (mode.TauSeconds is < 0 or > 449)
                throw new ArgumentOutOfRangeException($"Tuning.{modeName}.TauSeconds", $"Tau for {modeName} must be between 0s and 449s.");
            if (mode.CpuBoostMode is < 0 or > 6)
                throw new ArgumentOutOfRangeException($"Tuning.{modeName}.CpuBoostMode", $"CpuBoostMode for {modeName} must be between 0 and 6.");
            ValidateProcessorPolicyValue(mode.CpuPCoreMaxFrequencyMhz, nameof(mode.CpuPCoreMaxFrequencyMhz), 10000);
            ValidateProcessorPolicyValue(mode.CpuECoreMaxFrequencyMhz, nameof(mode.CpuECoreMaxFrequencyMhz), 10000);
            if (mode.GpuWatts is < 1 or > 999)
                throw new ArgumentOutOfRangeException($"Tuning.{modeName}.GpuWatts", $"GPU target watts for {modeName} must be between 1W and 999W.");
            if (mode.GpuPowerCapWatts is < 5 or > 999)
                throw new ArgumentOutOfRangeException($"Tuning.{modeName}.GpuPowerCapWatts", $"GPU power cap for {modeName} must be between 5W and 999W.");

            void ValidateProcessorPolicyValue(int? value, string property, int maximum)
            {
                if (value is < 0 || value > maximum)
                    throw new ArgumentOutOfRangeException($"Tuning.{modeName}.{property}", value, $"{property} for {modeName} must be between 0 and {maximum}.");
            }
        }

        private static void NormalizeFanMode(ModeFanCurveConfig? mode)
        {
            if (mode is null) return;
            if (mode.SoftwareCoolingPoints is not null &&
                !Mode.FanCurveProfile.HasValidSoftwareCoolingPoints(mode.SoftwareCoolingPoints))
            {
                mode.SoftwareCoolingPoints = null;
            }
        }

        private static void NormalizeLoadedModeCpuLimits(ModeTuningConfig? mode)
        {
            if (mode is null) return;
            if (mode.CpuPl1Watts > Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts)
                mode.CpuPl1Watts = Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts;
            if (mode.CpuPl2Watts > Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts)
                mode.CpuPl2Watts = Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts;
        }

        private static void NormalizeModeTuning(ModeTuningConfig mode, byte? acerMode = null)
        {
            if (mode.AdditionalSettings is { Count: 0 })
                mode.AdditionalSettings = null;

            if (mode.CpuBoostMode is null && mode.CpuBoost is bool legacyBoost)
                mode.CpuBoostMode = legacyBoost ? 1 : 0;
            if (mode.CpuBoostMode is >= 0 and <= 6)
                mode.CpuBoost = mode.CpuBoostMode > 0;
            if (mode.WindowsPowerMode == PreySense.Mode.WindowsPowerMode.Unchanged)
            {
                mode.ApplyWindowsPowerMode = false;
                mode.WindowsPowerMode = acerMode is byte m && PreySense.Mode.WindowsPowerPolicy.IsKnownMode(m)
                    ? PreySense.Mode.WindowsPowerPolicy.DefaultFor(m)
                    : null;
            }
        }

        private PreySenseConfig LoadOrInitialize()
        {
            if (!File.Exists(_configFilePath))
            {
                _persistedJson = null;
                _persistedLastWriteTimeUtc = default;
                _persistedLength = -1;
                _cachedProtectedKey = null;
                _cachedPlaintextKey = null;
                _revision = 0;
                _persistedRevision = 0;
                return new PreySenseConfig { SchemaVersion = PreySenseConfig.CurrentSchemaVersion };
            }

            try
            {
                string json = File.ReadAllText(_configFilePath);
                using var document = JsonDocument.Parse(json);
                if (document.RootElement.ValueKind != JsonValueKind.Object)
                    throw new InvalidDataException("Configuration root must be a JSON object.");

                // Deserialization is case-insensitive. Do not accept a second version
                // that contradicts the one used for the compatibility check.
                if (document.RootElement.EnumerateObject().Count(p =>
                        p.Name.Equals(nameof(PreySenseConfig.SchemaVersion), StringComparison.OrdinalIgnoreCase)) > 1)
                    throw new InvalidDataException("Duplicate SchemaVersion. The file was not modified.");

                int schemaVersion = 0;
                if (document.RootElement.TryGetProperty(nameof(PreySenseConfig.SchemaVersion), out var version)
                    && version.TryGetInt32(out int parsed))
                    schemaVersion = parsed;

                if (schemaVersion > PreySenseConfig.CurrentSchemaVersion)
                    throw new InvalidDataException(
                        $"Configuration SchemaVersion {schemaVersion} is newer than this build ({PreySenseConfig.CurrentSchemaVersion}). The file was not modified.");

                if (schemaVersion < 1)
                    throw new InvalidDataException("Configuration SchemaVersion is missing or unsupported. The file was not modified.");

                if (schemaVersion < PreySenseConfig.CurrentSchemaVersion)
                    throw new InvalidDataException(
                        $"Configuration SchemaVersion {schemaVersion} is no longer supported (minimum supported baseline is v3.3.3 / SchemaVersion {PreySenseConfig.CurrentSchemaVersion}). Upgrade through PreySense v3.3.3 first. The file was not modified.");

                var loaded = JsonSerializer.Deserialize<PreySenseConfig>(json, SerializerOptions);
                if (loaded == null)
                    throw new InvalidDataException("Deserialized configuration was null.");

                NormalizeLoaded(loaded);
                bool credentialsChanged = SealAndMigrateCredentials(loaded);

                loaded.SchemaVersion = PreySenseConfig.CurrentSchemaVersion;
                loaded.Overlay.NormalizeCoupledSlots();
                Validate(loaded);

                // Persist migrated / sealed document when the on-disk bytes differ.
                string canonical = SerializeForFile(loaded);
                _persistedJson = !credentialsChanged
                    && schemaVersion == PreySenseConfig.CurrentSchemaVersion
                    && string.Equals(json, canonical, StringComparison.Ordinal)
                    ? json
                    : null;
                if (_persistedJson is null)
                {
                    AtomicJsonDocumentStore.WriteAtomic(_configFilePath, canonical, AtomicTempNamePrefix);
                    _persistedJson = canonical;
                }
                RecordPersistedFileMetadata();
                _revision = 1;
                _persistedRevision = 1;
                return loaded;
            }
            catch (Exception ex) when (ex is not InvalidOperationException)
            {
                throw new InvalidOperationException($"Failed to load configuration file '{_configFilePath}': {ex.Message}", ex);
            }
        }

        private static void NormalizeLoaded(PreySenseConfig loaded)
        {
            loaded.General ??= new GeneralConfig();
            if (loaded.General.CustomTheme is { } custom && !ThemePalettes.IsReadable(custom))
                loaded.General.CustomTheme = null;
            if (loaded.General.Theme == ApplicationTheme.Custom && loaded.General.CustomTheme is null)
                loaded.General.Theme = GeneralConfig.DefaultTheme;
            loaded.General.Hotkeys = (loaded.General.Hotkeys ?? new HotkeyConfig()).Normalize();
            if (!Enum.IsDefined(loaded.General.ModeKeyBehavior))
                loaded.General.ModeKeyBehavior = ModeKeyBehavior.Cycle;
            if (!Enum.IsDefined(loaded.General.AccentMode))
                loaded.General.AccentMode = AccentColorMode.ThemeDefault;
            if (!ThemePalettes.IsRgb(loaded.General.CustomAccentColor))
            {
                loaded.General.CustomAccentColor = "#00AEC7";
                if (loaded.General.AccentMode == AccentColorMode.Custom)
                    loaded.General.AccentMode = AccentColorMode.ThemeDefault;
            }
            loaded.Display ??= new DisplayConfig();
            loaded.Battery ??= new BatteryConfig();
            loaded.Session ??= new SessionConfig();
            loaded.Tuning ??= new TuningConfig();
            loaded.Tuning.FactoryDefaults ??= new();
            if (loaded.Tuning.AdapterPowerPresetVersion < 1)
            {
                // Fresh v3.4.6.6 configurations could save an explicit confirmation before
                // the first reload initialized the preset version. Older presets lack it.
                if (loaded.Tuning.AdapterPowerLimitWatts == 330 && loaded.Tuning.AdapterPowerLimitConfirmedWatts != 330)
                    loaded.Tuning.AdapterPowerLimitWatts = null;
                loaded.Tuning.AdapterPowerPresetVersion = 1;
            }
            loaded.Fans ??= new FanConfig();
            // Migrate saved Software Custom decrease delay to 0; 4.5 s falling EMA handles deceleration.
            loaded.Fans.DecreaseDelaySeconds = 0;
            if (!Enum.IsDefined((Mode.SoftwareFanResponseMode)loaded.Fans.SoftwareResponseMode))
                loaded.Fans.SoftwareResponseMode = (int)Mode.SoftwareFanResponseMode.Balanced;
            NormalizeFanMode(loaded.Fans.Quiet);
            NormalizeFanMode(loaded.Fans.Eco);
            NormalizeFanMode(loaded.Fans.Balanced);
            NormalizeFanMode(loaded.Fans.Performance);
            NormalizeFanMode(loaded.Fans.Turbo);
            loaded.Lighting ??= new LightingConfig();
            loaded.Overlay ??= new OverlayConfig();
            loaded.Games ??= new GamesConfig();
            loaded.Games.Enabled = true;
            loaded.Games.ArtworkCacheEnabled = true;
            loaded.Games.ScanDirectories ??= new();
            loaded.Games.Profiles ??= new();
            foreach (var profile in loaded.Games.Profiles)
            {
                if (profile != null)
                {
                    profile.RuntimeExecutables ??= new();
                    if (string.IsNullOrWhiteSpace(profile.Id))
                        profile.Id = Guid.NewGuid().ToString("D");
                    Games.GogLibraryImporter.RecoverLegacyStoreIdentity(profile);
                    if (profile.CpuPl1Watts > Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts)
                        profile.CpuPl1Watts = Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts;
                    if (profile.CpuPl2Watts > Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts)
                        profile.CpuPl2Watts = Driver.CpuPowerLimitConfiguration.MaxPowerLimitWatts;
                }
            }

            loaded.Tuning.Quiet ??= new ModeTuningConfig();
            loaded.Tuning.Eco ??= new ModeTuningConfig();
            loaded.Tuning.Balanced ??= new ModeTuningConfig();
            loaded.Tuning.Performance ??= new ModeTuningConfig();
            loaded.Tuning.Turbo ??= new ModeTuningConfig();
            loaded.Lighting.Keyboard ??= new KeyboardLightingConfig();
            loaded.Lighting.Cover ??= new CoverLightingConfig();
            loaded.Lighting.PowerModeColors = PreySense.Rgb.ModeKeyLighting.OnlyCustomOverrides(loaded.Lighting.PowerModeColors);
            loaded.Lighting.Devices ??= new();
            loaded.Overlay.Slots ??= OverlayConfig.CreateDefaultSlots();

            NormalizeLoadedModeCpuLimits(loaded.Tuning.Quiet);
            NormalizeLoadedModeCpuLimits(loaded.Tuning.Eco);
            NormalizeLoadedModeCpuLimits(loaded.Tuning.Balanced);
            NormalizeLoadedModeCpuLimits(loaded.Tuning.Performance);
            NormalizeLoadedModeCpuLimits(loaded.Tuning.Turbo);
            NormalizeModeTuning(loaded.Tuning.Quiet, 0x00);
            NormalizeModeTuning(loaded.Tuning.Eco, 0x06);
            NormalizeModeTuning(loaded.Tuning.Balanced, 0x01);
            NormalizeModeTuning(loaded.Tuning.Performance, 0x04);
            NormalizeModeTuning(loaded.Tuning.Turbo, 0x05);
            if (loaded.Tuning.FactoryDefaults is { Count: > 0 })
            {
                foreach (var entry in loaded.Tuning.FactoryDefaults.Values)
                    NormalizeModeTuning(entry);
            }
        }

        private ConfigurationPersistResult PersistLocked(PreySenseConfig snapshot, string? origin, bool raiseAccepted)
        {
            try
            {
                Validate(snapshot);
                string json = SerializeForFile(snapshot);
                if (IsAlreadyPersisted(json))
                {
                    _currentConfig = snapshot;
                    _persistPending = false;
                    if (_revision == 0) _revision = 1;
                    _persistedRevision = _revision;
                    RaiseChangedLocked(ConfigurationPersistKind.Persisted, origin,
                        acceptedAt: raiseAccepted ? _persistedRevision : null);
                    return ConfigurationPersistResult.Ok(_revision, _persistedRevision, skipped: true);
                }

                string dir = Path.GetDirectoryName(_configFilePath) ?? DefaultConfigDirectory;
                Directory.CreateDirectory(dir);
                AtomicJsonDocumentStore.WriteAtomic(_configFilePath, json, AtomicTempNamePrefix);

                _currentConfig = snapshot;
                _persistedJson = json;
                RecordPersistedFileMetadata();
                _persistPending = false;
                long? acceptedAt = raiseAccepted ? _persistedRevision : null;
                if (raiseAccepted) _revision++;
                _persistedRevision = _revision;
                RaiseChangedLocked(ConfigurationPersistKind.Persisted, origin, acceptedAt: acceptedAt);
                return ConfigurationPersistResult.Ok(_revision, _persistedRevision);
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Configuration persist failed: {ex}");
                RaiseChangedLocked(ConfigurationPersistKind.PersistFailed, origin, ex);
                return ConfigurationPersistResult.Fail(_revision, _persistedRevision, ex);
            }
        }

        private void SchedulePersistLocked()
        {
            _persistPending = true;
            if (_coalesceCts is null)
                _coalesceStartedUtc = DateTime.UtcNow;

            _coalesceCts?.Cancel();
            _coalesceCts?.Dispose();
            var cts = new CancellationTokenSource();
            _coalesceCts = cts;
            CancellationToken token = cts.Token;

            TimeSpan delay = _coalesceDelay;
            TimeSpan remaining = MaxCoalesceDelay - (DateTime.UtcNow - _coalesceStartedUtc);
            if (delay > remaining)
                delay = remaining;

            _persistLoop = Task.Run(async () =>
            {
                try
                {
                    if (delay > TimeSpan.Zero)
                        await Task.Delay(delay, token).ConfigureAwait(false);
                    lock (_gate)
                    {
                        if (ReferenceEquals(_coalesceCts, cts))
                            Flush();
                    }
                }
                catch (OperationCanceledException) { }
                catch (Exception ex)
                {
                    AppLogger.Error($"Configuration coalesce flush failed: {ex}");
                }
            }, CancellationToken.None);
        }

        private void CancelCoalesceLocked()
        {
            try { _coalesceCts?.Cancel(); } catch { }
            try { _coalesceCts?.Dispose(); } catch { }
            _coalesceCts = null;
        }

        private void RecordPersistedFileMetadata()
        {
            try
            {
                var info = new FileInfo(_configFilePath);
                if (info.Exists)
                {
                    _persistedLastWriteTimeUtc = info.LastWriteTimeUtc;
                    _persistedLength = info.Length;
                    return;
                }
            }
            catch (Exception ex)
            {
                AppLogger.Log($"ConfigurationService.RecordPersistedFileMetadata error: {ex.Message}");
            }
            _persistedLastWriteTimeUtc = default;
            _persistedLength = -1;
        }

        private bool IsAlreadyPersisted(string json)
        {
            if (!string.Equals(json, _persistedJson, StringComparison.Ordinal))
                return false;
            try
            {
                var info = new FileInfo(_configFilePath);
                if (!info.Exists)
                    return false;
                if (_persistedLength >= 0 && info.LastWriteTimeUtc == _persistedLastWriteTimeUtc && info.Length == _persistedLength)
                    return true;
                if (string.Equals(File.ReadAllText(_configFilePath), json, StringComparison.Ordinal))
                {
                    _persistedLastWriteTimeUtc = info.LastWriteTimeUtc;
                    _persistedLength = info.Length;
                    return true;
                }
                return false;
            }
            catch (IOException) { return false; }
            catch (UnauthorizedAccessException) { return false; }
        }

        private static string SerializeForFile(PreySenseConfig config)
        {
            string[] modeOrder = ["Quiet", "Eco", "Balanced", "Performance", "Turbo"];
            var defaults = config.Tuning.FactoryDefaults;
            config.Tuning.FactoryDefaults = modeOrder.Where(defaults.ContainsKey)
                .Concat(defaults.Keys.Except(modeOrder).Order(StringComparer.Ordinal))
                .ToDictionary(mode => mode, mode => defaults[mode]);
            // Never write the decrypted API key. Protected blob stays in SteamGridDbApiKeyProtected.
            string? key = config.Games.SteamGridDbApiKey;
            config.Games.SteamGridDbApiKey = null;
            try { return JsonSerializer.Serialize(config, SerializerOptions); }
            finally { config.Games.SteamGridDbApiKey = key; }
        }

        private static PreySenseConfig Clone(PreySenseConfig source)
        {
            // Compact UTF-8 JSON round-trip clone avoids hand-written Clone omissions and shared mutable graphs
            // without paying indentation or UTF-16 string allocation costs.
            byte[] utf8 = JsonSerializer.SerializeToUtf8Bytes(source, CloneSerializerOptions);
            return JsonSerializer.Deserialize<PreySenseConfig>(utf8, CloneSerializerOptions)
                ?? throw new InvalidOperationException("Failed to clone configuration.");
        }

        private PreySenseConfig CloneWithCredentials()
        {
            // Reads and change notifications start from an already validated, owned
            // snapshot. Keep the JSON boundary for caller-supplied mutations and saves.
            var clone = _currentConfig.Clone();
            HydrateCredentials(clone);
            return clone;
        }

        private void HydrateCredentials(PreySenseConfig config) =>
            config.Games.SteamGridDbApiKey = ReadCredential(config.Games.SteamGridDbApiKeyProtected);

        private string? ReadCredential(string? protectedValue)
        {
            if (string.IsNullOrWhiteSpace(protectedValue))
            {
                _cachedProtectedKey = null;
                _cachedPlaintextKey = null;
                return null;
            }

            if (string.Equals(_cachedProtectedKey, protectedValue, StringComparison.Ordinal))
                return _cachedPlaintextKey;

            try
            {
                string plain = DpapiStringProtector.UnprotectFromBase64(protectedValue);
                _cachedProtectedKey = protectedValue;
                _cachedPlaintextKey = plain;
                return plain;
            }
            catch (Exception ex)
            {
                AppLogger.Error($"Credential hydrate failed: {ex.Message}");
                // Leave plaintext null; keep Protected so the blob is not wiped on decrypt failure.
                return null;
            }
        }

        /// <summary>
        /// Seal an available plaintext value. Explicit clearing clears the protected value too.
        /// </summary>
        private void ExtractCredentials(PreySenseConfig config)
        {
            if (string.IsNullOrWhiteSpace(config.Games.SteamGridDbApiKey))
            {
                config.Games.SteamGridDbApiKey = null;
                return;
            }

            ProtectPlaintextIntoConfig(config);
        }

        /// <summary>
        /// Seals plaintext SteamGridDB keys into <see cref="GamesConfig.SteamGridDbApiKeyProtected"/>.
        /// Existing protected blobs are preserved when plaintext is absent.
        /// </summary>
        private bool SealAndMigrateCredentials(PreySenseConfig config)
        {
            if (string.IsNullOrWhiteSpace(config.Games.SteamGridDbApiKey))
            {
                config.Games.SteamGridDbApiKey = null;
                return false;
            }

            string? beforeProtected = config.Games.SteamGridDbApiKeyProtected;
            ProtectPlaintextIntoConfig(config);
            return !string.Equals(beforeProtected, config.Games.SteamGridDbApiKeyProtected, StringComparison.Ordinal);
        }

        private void ProtectPlaintextIntoConfig(PreySenseConfig config)
        {
            string plain = config.Games.SteamGridDbApiKey!.Trim();
            if (!string.IsNullOrWhiteSpace(config.Games.SteamGridDbApiKeyProtected))
            {
                if (string.Equals(_cachedProtectedKey, config.Games.SteamGridDbApiKeyProtected, StringComparison.Ordinal) &&
                    string.Equals(_cachedPlaintextKey, plain, StringComparison.Ordinal))
                {
                    config.Games.SteamGridDbApiKey = null;
                    return;
                }
                try
                {
                    string existing = DpapiStringProtector.UnprotectFromBase64(config.Games.SteamGridDbApiKeyProtected);
                    _cachedProtectedKey = config.Games.SteamGridDbApiKeyProtected;
                    _cachedPlaintextKey = existing;
                    if (string.Equals(existing, plain, StringComparison.Ordinal))
                    {
                        config.Games.SteamGridDbApiKey = null;
                        return;
                    }
                }
                catch
                {
                    // Existing blob is unusable; re-protect below.
                }
            }

            string protectedValue = DpapiStringProtector.ProtectToBase64(plain);
            string roundTrip = DpapiStringProtector.UnprotectFromBase64(protectedValue);
            if (!string.Equals(roundTrip, plain, StringComparison.Ordinal))
                throw new InvalidOperationException("SteamGridDB credential protection verification failed.");

            _cachedProtectedKey = protectedValue;
            _cachedPlaintextKey = plain;
            config.Games.SteamGridDbApiKeyProtected = protectedValue;
            config.Games.SteamGridDbApiKey = null;
        }

        private readonly object _notificationGate = new();
        private long _nextNotification;
        private long _lastNotification;

        private void RaiseChangedLocked(ConfigurationPersistKind kind, string? origin, Exception? error = null,
            long? acceptedAt = null)
        {
            if (ConfigurationChanged is null) return;
            ConfigurationChangeEventArgs Snapshot(ConfigurationPersistKind change, long persistedRevision) => new()
            {
                Revision = _revision,
                PersistedRevision = persistedRevision,
                Kind = change,
                Snapshot = CloneWithCredentials(),
                Origin = origin,
                Error = error
            };
            // Queue a durable update as one work item. Separate workers can deliver Persisted
            // first, causing the stale-notification guard to discard AcceptedInMemory.
            var accepted = acceptedAt is long previous ? Snapshot(ConfigurationPersistKind.AcceptedInMemory, previous) : null;
            var args = Snapshot(kind, _persistedRevision);
            long notification = ++_nextNotification;
            ThreadPool.QueueUserWorkItem(_ =>
            {
                lock (_notificationGate)
                {
                    if (notification <= _lastNotification) return;
                    _lastNotification = notification;
                    if (accepted is not null) Notify(accepted);
                    Notify(args);
                }
            });

            void Notify(ConfigurationChangeEventArgs change)
            {
                try { ConfigurationChanged?.Invoke(this, change); }
                catch (Exception ex) { AppLogger.Error($"ConfigurationChanged handler failed: {ex}"); }
            }
        }

        private void ThrowIfDisposed()
        {
            if (_disposed) throw new ObjectDisposedException(nameof(ConfigurationService));
        }
    }
}
