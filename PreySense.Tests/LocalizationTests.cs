using System.Globalization;
using System.Text.RegularExpressions;
using System.Xml.Linq;
using PreySense.Core.Configuration;
using PreySense.Frontend.Localization;
using PreySense.Frontend.Services;

namespace PreySense.Tests;

[TestClass]
[DoNotParallelize]
public class LocalizationTests
{
    private static readonly string[] Cultures = ["zh-CN", "zh-TW", "hi-IN", "es-ES", "fr-FR", "tr-TR"];

    private static string LocalizationDir
    {
        get
        {
            string root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, "..", "..", "..", "..", "PreySense.Frontend", "Localization"));
            Assert.IsTrue(Directory.Exists(root), $"Missing localization folder: {root}");
            return root;
        }
    }

    private static Dictionary<string, string> ReadResx(string path)
    {
        var doc = XDocument.Load(path);
        var map = new Dictionary<string, string>(StringComparer.Ordinal);
        foreach (var data in doc.Root!.Elements("data"))
        {
            string? name = data.Attribute("name")?.Value;
            if (string.IsNullOrEmpty(name)) continue;
            string value = data.Element("value")?.Value ?? string.Empty;
            Assert.IsFalse(map.ContainsKey(name), $"Duplicate resource key: {name} in {Path.GetFileName(path)}");
            map[name] = value;
        }
        return map;
    }

    [TestMethod]
    public void Resx_Files_HaveMatchingKeysAndPlaceholders()
    {
        var english = ReadResx(Path.Combine(LocalizationDir, "Strings.resx"));
        Assert.IsGreaterThan(100, english.Count, "Expected a substantial English resource set.");

        foreach (string culture in Cultures)
        {
            var localized = ReadResx(Path.Combine(LocalizationDir, $"Strings.{culture}.resx"));
            foreach (string key in english.Keys)
                Assert.IsTrue(localized.ContainsKey(key), $"{culture}: missing key {key}");
            foreach (string key in localized.Keys)
                Assert.IsTrue(english.ContainsKey(key), $"{culture}: unexpected key {key}");

            foreach (var (key, enValue) in english)
            {
                string tr = localized[key];
                Assert.IsFalse(string.IsNullOrWhiteSpace(tr), $"{culture}: empty {key}");
                var enPlaceholders = Regex.Matches(enValue, @"\{\d+[^}]*\}").Select(m => m.Value).Order().ToArray();
                var trPlaceholders = Regex.Matches(tr, @"\{\d+[^}]*\}").Select(m => m.Value).Order().ToArray();
                CollectionAssert.AreEqual(enPlaceholders, trPlaceholders, $"{culture}: placeholders {key}");
            }
        }
    }

    [TestMethod]
    public void ResourceManager_FallsBackAndSwitchesAtRuntime()
    {
        string previous = LocalizationService.CurrentLanguage;
        try
        {
            LocalizationService.SetLanguage("en-US", persist: false);
            Assert.AreEqual("Quit", LocalizationService.Get("Quit"));
            Assert.AreEqual("PreySense • Lighting", LocalizationService.WindowTitle("Lighting"));
            Assert.AreEqual(0, LocalizationService.LanguageIndex);

            LocalizationService.SetLanguage("zh-CN", persist: false);
            Assert.AreEqual("退出", LocalizationService.Get("Quit"));
            Assert.AreEqual("电池充电限制", LocalizationService.Get("Battery_Charge_Limit"));
            Assert.AreEqual("Optimus", LocalizationService.Get("Optimus"));
            Assert.AreEqual("关闭", LocalizationService.Get("Off"));
            Assert.AreEqual("无", LocalizationService.Get("None"));
            Assert.AreEqual("PreySense • 灯光", LocalizationService.WindowTitle("Lighting"));
            Assert.AreEqual(" • 硬件显示切换", LocalizationService.WindowSubtitle("Hardware_Display_MUX"));
            Assert.AreEqual("正在读取节能…", LocalizationService.Format("Reading_0", LocalizationService.Get("Eco")));
            Assert.AreEqual(1, LocalizationService.LanguageIndex);

            LocalizationService.SetLanguage("zh-TW", persist: false);
            Assert.AreEqual("結束", LocalizationService.Get("Quit"));
            Assert.AreEqual("電池充電上限", LocalizationService.Get("Battery_Charge_Limit"));
            Assert.AreEqual("PreySense • 燈效", LocalizationService.WindowTitle("Lighting"));
            Assert.AreEqual("要將「平衡」重設為原廠電源設定並立即套用嗎？",
                LocalizationService.Format("Reset_0_to_factory_power_settings_and_apply_them_now", LocalizationService.Get("Balanced")));
            Assert.AreEqual(2, LocalizationService.LanguageIndex);

            LocalizationService.SetLanguage("hi-IN", persist: false);
            Assert.AreEqual("बाहर निकलें", LocalizationService.Get("Quit"));
            Assert.AreNotEqual("Battery Charge Limit", LocalizationService.Get("Battery_Charge_Limit"));
            Assert.AreEqual(3, LocalizationService.LanguageIndex);

            LocalizationService.SetLanguage("es-ES", persist: false);
            Assert.AreEqual("Salir", LocalizationService.Get("Quit"));
            Assert.AreEqual("Límite de carga de batería", LocalizationService.Get("Battery_Charge_Limit"));
            Assert.AreEqual("¿Restablecer Equilibrado a los ajustes de fábrica y aplicarlos ahora?",
                LocalizationService.Format("Reset_0_to_factory_power_settings_and_apply_them_now", LocalizationService.Get("Balanced")));
            Assert.AreEqual(4, LocalizationService.LanguageIndex);

            LocalizationService.SetLanguage("fr-FR", persist: false);
            Assert.AreEqual("Quitter", LocalizationService.Get("Quit"));
            Assert.AreEqual("Limite de charge de batterie", LocalizationService.Get("Battery_Charge_Limit"));
            Assert.AreEqual("PreySense • Éclairage", LocalizationService.WindowTitle("Lighting"));
            Assert.AreEqual(5, LocalizationService.LanguageIndex);

            LocalizationService.SetLanguage("tr-TR", persist: false);
            Assert.AreEqual("Çıkış", LocalizationService.Get("Quit"));
            Assert.AreEqual("Pil Şarj Sınırı", LocalizationService.Get("Battery_Charge_Limit"));
            Assert.AreEqual("PreySense • Aydınlatma", LocalizationService.WindowTitle("Lighting"));
            Assert.AreEqual(6, LocalizationService.LanguageIndex);

            // Missing key falls back to the key name (and English file value when culture lacks a satellite entry).
            Assert.AreEqual("Missing_Key_That_Does_Not_Exist", LocalizationService.Get("Missing_Key_That_Does_Not_Exist"));

            Assert.AreEqual("en-US", LocalizationService.Normalize("en-GB"));
            Assert.AreEqual("zh-CN", LocalizationService.Normalize("zh-CN"));
            Assert.AreEqual("zh-CN", LocalizationService.Normalize("zh-Hans"));
            Assert.AreEqual("zh-TW", LocalizationService.Normalize("ZH-tw"));
            Assert.AreEqual("zh-TW", LocalizationService.Normalize("zh-Hant"));
            Assert.AreEqual("zh-TW", LocalizationService.Normalize("zh-Hant-TW"));
            Assert.AreEqual("hi-IN", LocalizationService.Normalize("hi"));
            Assert.AreEqual("es-ES", LocalizationService.Normalize("es-MX"));
            Assert.AreEqual("fr-FR", LocalizationService.Normalize("fr-CA"));
            Assert.AreEqual("tr-TR", LocalizationService.Normalize("tr-TR"));
            Assert.AreEqual("tr-TR", LocalizationService.Normalize("tr"));
        }
        finally
        {
            LocalizationService.SetLanguage(previous, persist: false);
        }
    }

    [TestMethod]
    public void StronglyTyped_Strings_Match_ResourceManager()
    {
        string previous = LocalizationService.CurrentLanguage;
        try
        {
            LocalizationService.SetLanguage("en-US", persist: false);
            Assert.AreEqual(Strings.Get("Fans"), Strings.Fans);
            LocalizationService.SetLanguage("zh-CN", persist: false);
            Assert.AreEqual(Strings.Get("Fans"), Strings.Fans);
            Assert.AreNotEqual("Fans", Strings.Fans);
        }
        finally
        {
            LocalizationService.SetLanguage(previous, persist: false);
        }
    }

    [TestMethod]
    public void Xaml_Loc_Bindings_Reference_Known_Keys()
    {
        var english = ReadResx(Path.Combine(LocalizationDir, "Strings.resx"));
        string frontend = Path.GetFullPath(Path.Combine(LocalizationDir, ".."));
        var unknown = new SortedSet<string>(StringComparer.Ordinal);
        foreach (string file in Directory.EnumerateFiles(frontend, "*.xaml", SearchOption.AllDirectories))
        {
            if (file.Contains($"{Path.DirectorySeparatorChar}obj{Path.DirectorySeparatorChar}") ||
                file.Contains($"{Path.DirectorySeparatorChar}bin{Path.DirectorySeparatorChar}"))
                continue;
            foreach (Match m in Regex.Matches(File.ReadAllText(file), @"\{loc:Translate\s+([A-Za-z_][A-Za-z0-9_]*)\}"))
            {
                string key = m.Groups[1].Value;
                if (!english.ContainsKey(key))
                    unknown.Add($"{Path.GetFileName(file)}: {key}");
            }
        }
        Assert.IsEmpty(unknown, "Unknown loc keys:\n" + string.Join("\n", unknown));
    }

    [TestMethod]
    public void Hardcoded_UserFacing_Xaml_Strings_Are_Explicitly_Allowed_Or_Localized()
    {
        // Detect leftover English literals in common UI attributes. Technical tokens and brand stay allowed.
        var allowExact = new HashSet<string>(StringComparer.Ordinal)
        {
            "PreySense", "CPU", "GPU", "FPS", "RPM", "MHz", "GB", "W", "V", "MT/s", "PL1", "PL2",
            "Dark", "Light", "Glass", "Grey", "White", "Auto", "Max", "Manual", "Off", "On",
            "Horizontal", "Vertical", "Custom", "None", "Optimus", "▲", "▼", "—", "•", "%",
            "0%", "50%", "80%", "100%", "True", "False", "NaN",
            // Physical key legends are intentionally invariant across languages.
            "Predator", "Predator +", "Predator + G", "Predator + R", "Predator + 1–5",
        };
        var allowContains = new[]
        {
            "{", "x:", "Binding", "StaticResource", "DynamicResource", "loc:Translate",
            "Lucide.", "PreySense", "http", "pack:", "clr-namespace",
        };

        string frontend = Path.GetFullPath(Path.Combine(LocalizationDir, ".."));
        var offenders = new SortedSet<string>(StringComparer.Ordinal);
        string[] attrs = ["Title", "Text", "Content", "Header", "ToolTip", "ActionText", "Subtitle", "HeaderSubtitle", "LeftText", "RightText"];

        foreach (string file in Directory.EnumerateFiles(frontend, "*.xaml", SearchOption.AllDirectories))
        {
            if (file.Contains($"{Path.DirectorySeparatorChar}obj{Path.DirectorySeparatorChar}") ||
                file.Contains($"{Path.DirectorySeparatorChar}bin{Path.DirectorySeparatorChar}"))
                continue;

            var doc = XDocument.Load(file);
            foreach (var attr in doc.Descendants().Attributes())
            {
                if (!attrs.Contains(attr.Name.LocalName)) continue;
                string value = attr.Value.Trim();
                if (string.IsNullOrEmpty(value)) continue;
                if (allowExact.Contains(value)) continue;
                if (allowContains.Any(p => value.Contains(p, StringComparison.Ordinal))) continue;
                if (!Regex.IsMatch(value, "[A-Za-z]{3}")) continue; // skip pure symbols/numbers
                if (value.Length <= 2) continue;
                offenders.Add($"{Path.GetRelativePath(frontend, file)}: {attr.Name.LocalName}=\"{value}\"");
            }
        }

        Assert.IsEmpty(offenders, "Hardcoded user-facing XAML strings (add loc:Translate or allowlist):\n" +
            string.Join("\n", offenders));
    }

    [TestMethod]
    public void Traditional_Chinese_Preference_Persists_And_Live_Switch_Raises_Event()
    {
        var configuration = ConfigurationService.Instance;
        string previousPreference = configuration.GetCurrent().General.Language;
        string previous = LocalizationService.CurrentLanguage;
        var previousNumberCulture = CultureInfo.CurrentCulture;
        bool raised = false;
        void Handler(object? _, EventArgs __) => raised = true;
        LocalizationService.Instance.LanguageChanged += Handler;
        try
        {
            LocalizationService.SetLanguage("en-US", persist: false);

            raised = false;
            LocalizationService.SetLanguage("zh-tw");
            Assert.IsTrue(raised);
            Assert.AreEqual("zh-TW", CultureInfo.CurrentUICulture.Name);
            Assert.AreEqual(previousNumberCulture, CultureInfo.CurrentCulture);
            Assert.AreEqual("PreySense • 設定", LocalizationService.Get("AppTitle_Settings"));
            var result = configuration.Flush();
            Assert.IsTrue(result.Succeeded, result.Error?.Message);
            using var reopened = new ConfigurationService(configuration.ConfigPath);
            Assert.AreEqual("zh-TW", reopened.GetCurrent().General.Language);

            LocalizationService.SetLanguage("zh-CN", persist: false);
            LocalizationService.Initialize();
            Assert.AreEqual("zh-TW", LocalizationService.CurrentLanguage);
            Assert.AreEqual("結束", LocalizationService.Get("Quit"));
        }
        finally
        {
            LocalizationService.Instance.LanguageChanged -= Handler;
            LocalizationService.SetLanguage(previous, persist: false);
            configuration.Update(config => config.General.Language = previousPreference);
        }
    }

    [TestMethod]
    public void Traditional_Chinese_Satellite_Matches_Resx()
    {
        string previous = LocalizationService.CurrentLanguage;
        try
        {
            LocalizationService.SetLanguage("zh-TW", persist: false);
            foreach (var (key, value) in ReadResx(Path.Combine(LocalizationDir, "Strings.zh-TW.resx")))
                Assert.AreEqual(value.Replace("\r\n", "\n"), LocalizationService.Get(key).Replace("\r\n", "\n"), key);
        }
        finally
        {
            LocalizationService.SetLanguage(previous, persist: false);
        }
    }

    [TestMethod]
    public void Native_Transition_Delay_Keys_Are_Localized_In_All_Cultures()
    {
        string previous = LocalizationService.CurrentLanguage;
        try
        {
            LocalizationService.SetLanguage("en-US", persist: false);
            Assert.AreEqual("Transition Delay", LocalizationService.Get("Native_Transition_Counter"));
            Assert.AreEqual(
                "Time a temperature threshold must remain satisfied before switching fan stages.",
                LocalizationService.Get("Native_Transition_Delay_Tooltip"));

            foreach (string culture in Cultures)
            {
                LocalizationService.SetLanguage(culture, persist: false);
                string label = LocalizationService.Get("Native_Transition_Counter");
                string tooltip = LocalizationService.Get("Native_Transition_Delay_Tooltip");
                Assert.IsFalse(string.IsNullOrWhiteSpace(label), $"{culture}: empty Native_Transition_Counter");
                Assert.IsFalse(string.IsNullOrWhiteSpace(tooltip), $"{culture}: empty Native_Transition_Delay_Tooltip");
                Assert.AreNotEqual("Transition Delay", label, $"{culture}: untranslated Native_Transition_Counter");
                Assert.AreNotEqual("Native_Transition_Delay_Tooltip", tooltip, $"{culture}: missing Native_Transition_Delay_Tooltip");
            }
        }
        finally
        {
            LocalizationService.SetLanguage(previous, persist: false);
        }
    }

    [TestMethod]
    public void Lighting_Effects_And_Secondary_Modes_Localize_And_Search_In_English_And_Target_Culture()
    {
        string previous = LocalizationService.CurrentLanguage;
        var host = new PreySense.Frontend.Controls.Lighting.LocalLightingEditorHost(Path.GetTempPath());
        try
        {
            LocalizationService.SetLanguage("en-US", persist: false);
            var perKey = host.GetEffects(PreySense.Frontend.Controls.Lighting.LightingKeyboardTopology.PerKey);
            var fourZone = host.GetEffects(PreySense.Frontend.Controls.Lighting.LightingKeyboardTopology.FourZone);
            Assert.IsNotEmpty(perKey);
            Assert.IsNotEmpty(fourZone);

            foreach (var fx in perKey.Concat(fourZone))
            {
                Assert.AreEqual(fx.DefaultName, fx.LocalizedName, $"English label drifted for {fx.Id}");
            }

            Assert.AreEqual("Mode", PreySense.Frontend.ViewModels.MainViewModel.LocalizeSecondaryModeName("MODE"));
            Assert.AreEqual("Static", PreySense.Frontend.ViewModels.MainViewModel.LocalizeSecondaryModeName("static"));
            Assert.AreEqual("Wave", PreySense.Frontend.ViewModels.MainViewModel.LocalizeSecondaryModeName("WAVE"));
            Assert.AreEqual("Shifting", PreySense.Frontend.ViewModels.MainViewModel.LocalizeSecondaryModeName("SHIFTING"));

            LocalizationService.SetLanguage("zh-CN", persist: false);
            var aurora = fourZone.Single(e => e.Id == "nitro-aurora");
            Assert.AreEqual("Northern Lights", aurora.DefaultName);
            Assert.AreEqual("北极光", aurora.LocalizedName);
            Assert.IsTrue(aurora.MatchesSearch("北极光"));
            Assert.IsTrue(aurora.MatchesSearch("Northern Lights"));
            Assert.IsTrue(aurora.MatchesSearch("nitro-aurora"));

            var kbWave = fourZone.Single(e => e.Id == "kb-wave");
            Assert.AreEqual("Color Wave (Hardware)", kbWave.DefaultName);
            Assert.AreEqual("彩虹波（硬件）", kbWave.LocalizedName);

            Assert.AreEqual("模式", PreySense.Frontend.ViewModels.MainViewModel.LocalizeSecondaryModeName("mode"));
            Assert.AreEqual("波浪", PreySense.Frontend.ViewModels.MainViewModel.LocalizeSecondaryModeName("WAVE"));
            Assert.AreEqual("流星", PreySense.Frontend.ViewModels.MainViewModel.LocalizeSecondaryModeName("METEOR"));
        }
        finally
        {
            LocalizationService.SetLanguage(previous, persist: false);
        }
    }
}
