//! Compile-time localization tables generated from `PreySense.Frontend/Localization/Strings*.resx`
//! across all 7 locales (`en-US`, `zh-CN`, `zh-TW`, `hi-IN`, `es-ES`, `fr-FR`, `tr-TR`).
//!
//! Zero runtime XML parsing: all strings live in static `&str` arrays indexed by `StringKey`,
//! with deterministic fallback to `en-US` when a localized entry is empty.

include!(concat!(env!("OUT_DIR"), "/generated_i18n.rs"));

/// Canonical em dash (`—`) used for unavailable / missing readings (never fabricated zero).
pub const EM_DASH: &str = "\u{2014}";

/// Canonical Unicode minus sign (`−`) used for negative signed power readings.
pub const MINUS_SIGN: &str = "\u{2212}";

/// Supported UI locale tags in canonical selector order.
pub const SUPPORTED_LOCALES: &[&str] = &[
    "en-US", "zh-CN", "zh-TW", "hi-IN", "es-ES", "fr-FR", "tr-TR",
];

/// Strongly typed identifier for the 7 supported UI locales.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Locale {
    #[default]
    EnUs = 0,
    ZhCn = 1,
    ZhTw = 2,
    HiIn = 3,
    EsEs = 4,
    FrFr = 5,
    TrTr = 6,
}

impl Locale {
    /// All supported locales in canonical UI order.
    pub const ALL: [Self; 7] = [
        Self::EnUs,
        Self::ZhCn,
        Self::ZhTw,
        Self::HiIn,
        Self::EsEs,
        Self::FrFr,
        Self::TrTr,
    ];

    /// BCP-47 tag matching `General.Language` in `preysense.json`.
    pub const fn code(self) -> &'static str {
        match self {
            Self::EnUs => "en-US",
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::HiIn => "hi-IN",
            Self::EsEs => "es-ES",
            Self::FrFr => "fr-FR",
            Self::TrTr => "tr-TR",
        }
    }

    /// Zero-based index matching `LocalizationService.LanguageIndex`.
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Converts a zero-based selector index back into a `Locale`.
    pub const fn from_index(index: usize) -> Option<Self> {
        match index {
            0 => Some(Self::EnUs),
            1 => Some(Self::ZhCn),
            2 => Some(Self::ZhTw),
            3 => Some(Self::HiIn),
            4 => Some(Self::EsEs),
            5 => Some(Self::FrFr),
            6 => Some(Self::TrTr),
            _ => None,
        }
    }

    /// Native display name (autonym) shown in language pickers.
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::EnUs => "English",
            Self::ZhCn => "简体中文",
            Self::ZhTw => "繁體中文（台灣）",
            Self::HiIn => "हिन्दी",
            Self::EsEs => "Español",
            Self::FrFr => "Français",
            Self::TrTr => "Türkçe",
        }
    }

    /// English name of the locale for diagnostics and accessibility metadata.
    pub const fn english_name(self) -> &'static str {
        match self {
            Self::EnUs => "English (United States)",
            Self::ZhCn => "Chinese (Simplified)",
            Self::ZhTw => "Chinese (Traditional, Taiwan)",
            Self::HiIn => "Hindi (India)",
            Self::EsEs => "Spanish (Spain)",
            Self::FrFr => "French (France)",
            Self::TrTr => "Turkish (Turkey)",
        }
    }

    /// Whether the locale uses right-to-left text flow (all 7 current locales are LTR).
    pub const fn is_rtl(self) -> bool {
        false
    }

    /// Decimal separator used for locale-aware telemetry number formatting (`0.0 W` vs `0,0 W`).
    pub const fn decimal_separator(self) -> char {
        match self {
            Self::EsEs | Self::FrFr | Self::TrTr => ',',
            Self::EnUs | Self::ZhCn | Self::ZhTw | Self::HiIn => '.',
        }
    }

    /// Normalizes an arbitrary BCP-47 tag into one of the 7 supported locales,
    /// matching C# `LocalizationService.Normalize`.
    pub fn normalize(tag: &str) -> Self {
        let trimmed = tag.trim();
        if trimmed.is_empty() {
            return Self::EnUs;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower == "zh-tw" || lower == "zh-hant" || lower.starts_with("zh-hant-") {
            return Self::ZhTw;
        }
        if lower.starts_with("zh") {
            return Self::ZhCn;
        }
        if lower.starts_with("hi") {
            return Self::HiIn;
        }
        if lower.starts_with("es") {
            return Self::EsEs;
        }
        if lower.starts_with("fr") {
            return Self::FrFr;
        }
        if lower.starts_with("tr") {
            return Self::TrTr;
        }
        Self::EnUs
    }

    const fn table(self) -> &'static [&'static str; KEY_COUNT] {
        match self {
            Self::EnUs => &STRINGS_EN_US,
            Self::ZhCn => &STRINGS_ZH_CN,
            Self::ZhTw => &STRINGS_ZH_TW,
            Self::HiIn => &STRINGS_HI_IN,
            Self::EsEs => &STRINGS_ES_ES,
            Self::FrFr => &STRINGS_FR_FR,
            Self::TrTr => &STRINGS_TR_TR,
        }
    }
}

/// Returns the localized string for a typed key, falling back to `en-US` if empty.
pub fn get(locale: Locale, key: StringKey) -> &'static str {
    let idx = key as usize;
    let localized = locale.table()[idx];
    if localized.is_empty() {
        STRINGS_EN_US[idx]
    } else {
        localized
    }
}

/// Looks up a localized string by RESX key name, falling back to `en-US` if empty,
/// or returning `None` if the key does not exist.
pub fn try_get_str(locale: Locale, key: &str) -> Option<&'static str> {
    StringKey::from_key(key).map(|typed| get(locale, typed))
}

/// Looks up a localized string by RESX key name, falling back to `en-US`,
/// and returning `key` itself when unknown (matching C# `LocalizationService.Get`).
pub fn get_str(locale: Locale, key: &str) -> &str {
    if key.is_empty() {
        return "";
    }
    try_get_str(locale, key).unwrap_or(key)
}

/// Replaces `{0}`, `{1}`, ... positional placeholders while unescaping `{{` and `}}`.
pub fn format_positional(template: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(template.len() + args.len() * 8);
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '{' => {
                if chars.peek() == Some(&'{') {
                    chars.next();
                    out.push('{');
                    continue;
                }
                let mut token = String::new();
                let mut closed = false;
                for inner in chars.by_ref() {
                    if inner == '}' {
                        closed = true;
                        break;
                    }
                    token.push(inner);
                }
                if closed {
                    let index_part = token.split([':', ',']).next().unwrap_or("");
                    if let Ok(idx) = index_part.parse::<usize>()
                        && let Some(arg) = args.get(idx)
                    {
                        out.push_str(arg);
                        continue;
                    }
                    out.push('{');
                    out.push_str(&token);
                    out.push('}');
                } else {
                    out.push('{');
                    out.push_str(&token);
                }
            }
            '}' => {
                if chars.peek() == Some(&'}') {
                    chars.next();
                }
                out.push('}');
            }
            other => out.push(other),
        }
    }
    out
}

/// Formats a typed localized template with positional arguments.
pub fn format_key(locale: Locale, key: StringKey, args: &[&str]) -> String {
    format_positional(get(locale, key), args)
}

/// Builds a localized window title matching `LocalizationService.WindowTitle` (`"PreySense • {page}"`).
pub fn window_title(locale: Locale, page_key: StringKey) -> String {
    format_key(
        locale,
        StringKey::WindowTitle_Format,
        &[get(locale, page_key)],
    )
}

/// Builds a localized window subtitle suffix matching `LocalizationService.WindowSubtitle` (`" • {page}"`).
pub fn window_subtitle(locale: Locale, page_key: StringKey) -> String {
    format_key(
        locale,
        StringKey::WindowSubtitle_Format,
        &[get(locale, page_key)],
    )
}

/// Formats a live power reading in watts with exactly one fractional digit (`0.0 W`),
/// using the locale's decimal separator. Returns `—` for `None`, `NaN`, or infinity.
pub fn format_watts(locale: Locale, watts: Option<f64>) -> String {
    let Some(w) = watts.filter(|v| v.is_finite()) else {
        return EM_DASH.to_owned();
    };
    let normalized = if w.abs() < 0.05 { 0.0 } else { w };
    let mut text = format!("{normalized:.1} W");
    let sep = locale.decimal_separator();
    if sep != '.'
        && let Some(dot) = text.find('.')
    {
        let mut buf = [0u8; 4];
        text.replace_range(dot..=dot, sep.encode_utf8(&mut buf));
    }
    text
}

/// Formats a signed live battery power reading (`+12.3 W`, `−12.3 W`, `0.0 W`),
/// treating tiny rounding noise (`|w| < 0.05`) as exact `0.0 W` and using Unicode minus (`−`).
/// Returns `—` for `None`, `NaN`, or infinity.
pub fn format_signed_watts(locale: Locale, watts: Option<f64>) -> String {
    let Some(w) = watts.filter(|v| v.is_finite()) else {
        return EM_DASH.to_owned();
    };
    if w.abs() < 0.05 {
        return format_watts(locale, Some(0.0));
    }
    let mag = format_watts(locale, Some(w.abs()));
    if w > 0.0 {
        format!("+{mag}")
    } else {
        format!("{MINUS_SIGN}{mag}")
    }
}

/// Formats a static configured wattage limit as an integer (`65 W`) or `—` when absent.
pub fn format_static_watts(watts: Option<u32>) -> String {
    match watts {
        Some(w) => format!("{w} W"),
        None => EM_DASH.to_owned(),
    }
}

/// Formats a temperature reading in Celsius or Fahrenheit with whole-degree display or `—`.
pub fn format_temperature(celsius: Option<f64>, fahrenheit: bool) -> String {
    let Some(c) = celsius.filter(|v| v.is_finite()) else {
        return EM_DASH.to_owned();
    };
    if fahrenheit {
        let f = c * 9.0 / 5.0 + 32.0;
        format!("{f:.0} °F")
    } else {
        format!("{c:.0} °C")
    }
}

/// Formats a temperature with one fractional digit using the locale decimal separator.
pub fn format_temperature_precise(
    locale: Locale,
    celsius: Option<f64>,
    fahrenheit: bool,
) -> String {
    let Some(c) = celsius.filter(|v| v.is_finite()) else {
        return EM_DASH.to_owned();
    };
    let (val, unit) = if fahrenheit {
        (c * 9.0 / 5.0 + 32.0, " °F")
    } else {
        (c, " °C")
    };
    let mut text = format!("{val:.1}{unit}");
    let sep = locale.decimal_separator();
    if sep != '.'
        && let Some(dot) = text.find('.')
    {
        let mut buf = [0u8; 4];
        text.replace_range(dot..=dot, sep.encode_utf8(&mut buf));
    }
    text
}

/// Formats an integer percentage (`80%`) or `—` when unavailable.
pub fn format_percent(percent: Option<u32>) -> String {
    match percent {
        Some(p) => format!("{p}%"),
        None => EM_DASH.to_owned(),
    }
}

/// Formats a fan speed in RPM (`3200 RPM`) or `—` when unavailable.
pub fn format_rpm(rpm: Option<u32>) -> String {
    match rpm {
        Some(r) => format!("{r} RPM"),
        None => EM_DASH.to_owned(),
    }
}

/// Helper used for testing fallback resolution against a custom locale slot.
#[cfg(test)]
fn resolve_with_fallback<'a>(localized: &'a str, english: &'a str) -> &'a str {
    if localized.is_empty() {
        english
    } else {
        localized
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_seven_locales_have_1094_keys_and_parity() {
        assert_eq!(KEY_COUNT, 1094);
        assert_eq!(KEYS.len(), KEY_COUNT);
        assert_eq!(Locale::ALL.len(), SUPPORTED_LOCALES.len());

        for (locale, expected_code) in Locale::ALL.iter().zip(SUPPORTED_LOCALES.iter()) {
            assert_eq!(locale.code(), *expected_code);
            assert_eq!(Locale::from_index(locale.index()), Some(*locale));
            assert!(!locale.display_name().is_empty());
            assert!(!locale.is_rtl());
            for (idx, key_name) in KEYS.iter().enumerate() {
                let typed = StringKey::from_key(key_name).expect("key must resolve");
                assert_eq!(typed as usize, idx);
                assert_eq!(typed.as_str(), *key_name);
                let val = get(*locale, typed);
                assert!(
                    !val.trim().is_empty(),
                    "{}: empty value for {key_name}",
                    locale.code()
                );
            }
        }
    }

    #[test]
    fn placeholders_match_english_across_all_locales() {
        fn extract_placeholders(s: &str) -> Vec<String> {
            let mut found = Vec::new();
            let mut chars = s.chars().peekable();
            while let Some(ch) = chars.next() {
                if ch == '{' {
                    if chars.peek() == Some(&'{') {
                        chars.next();
                        continue;
                    }
                    let mut token = String::new();
                    let mut closed = false;
                    for inner in chars.by_ref() {
                        if inner == '}' {
                            closed = true;
                            break;
                        }
                        token.push(inner);
                    }
                    if closed && token.starts_with(|c: char| c.is_ascii_digit()) {
                        found.push(format!("{{{token}}}"));
                    }
                }
            }
            found.sort();
            found
        }

        for (idx, key_name) in KEYS.iter().enumerate() {
            let typed = StringKey::from_index(idx).unwrap();
            let expected = extract_placeholders(get(Locale::EnUs, typed));
            for locale in &Locale::ALL[1..] {
                let actual = extract_placeholders(get(*locale, typed));
                assert_eq!(
                    actual,
                    expected,
                    "{}: placeholder mismatch on {key_name}",
                    locale.code()
                );
            }
        }
    }

    #[test]
    fn cjk_devanagari_and_european_strings_intact() {
        assert_eq!(get(Locale::EnUs, StringKey::Quit), "Quit");
        assert_eq!(get(Locale::ZhCn, StringKey::Quit), "退出");
        assert_eq!(
            get(Locale::ZhCn, StringKey::Battery_Charge_Limit),
            "电池充电限制"
        );
        assert_eq!(get(Locale::ZhCn, StringKey::Optimus), "Optimus");
        assert_eq!(get(Locale::ZhTw, StringKey::Quit), "結束");
        assert_eq!(
            get(Locale::ZhTw, StringKey::Battery_Charge_Limit),
            "電池充電上限"
        );
        assert_eq!(get(Locale::HiIn, StringKey::Quit), "बाहर निकलें");
        assert_ne!(
            get(Locale::HiIn, StringKey::Battery_Charge_Limit),
            "Battery Charge Limit"
        );
        assert_eq!(get(Locale::EsEs, StringKey::Quit), "Salir");
        assert_eq!(get(Locale::FrFr, StringKey::Quit), "Quitter");
        assert_eq!(get(Locale::TrTr, StringKey::Quit), "Çıkış");

        // Verify window title and positional formatting across scripts.
        assert_eq!(
            window_title(Locale::ZhCn, StringKey::Lighting),
            "PreySense • 灯光"
        );
        assert_eq!(
            window_title(Locale::ZhTw, StringKey::Lighting),
            "PreySense • 燈效"
        );
        assert_eq!(
            window_title(Locale::FrFr, StringKey::Lighting),
            "PreySense • Éclairage"
        );
        assert_eq!(
            window_title(Locale::TrTr, StringKey::Lighting),
            "PreySense • Aydınlatma"
        );
        assert_eq!(
            format_key(
                Locale::ZhCn,
                StringKey::Reading_0,
                &[get(Locale::ZhCn, StringKey::Eco)]
            ),
            "正在读取节能…"
        );
        assert_eq!(
            format_key(
                Locale::ZhTw,
                StringKey::Reset_0_to_factory_power_settings_and_apply_them_now,
                &[get(Locale::ZhTw, StringKey::Balanced)]
            ),
            "要將「平衡」重設為原廠電源設定並立即套用嗎？"
        );
        assert_eq!(
            format_key(
                Locale::EsEs,
                StringKey::Reset_0_to_factory_power_settings_and_apply_them_now,
                &[get(Locale::EsEs, StringKey::Balanced)]
            ),
            "¿Restablecer Equilibrado a los ajustes de fábrica y aplicarlos ahora?"
        );
    }

    #[test]
    fn fallback_and_normalization_match_oracle() {
        assert_eq!(
            get_str(Locale::EnUs, "Missing_Key_That_Does_Not_Exist"),
            "Missing_Key_That_Does_Not_Exist"
        );
        assert_eq!(try_get_str(Locale::ZhCn, "Does_Not_Exist"), None);
        assert_eq!(get_str(Locale::ZhCn, ""), "");
        assert_eq!(resolve_with_fallback("", "Fallback EN"), "Fallback EN");
        assert_eq!(resolve_with_fallback("已本地化", "Fallback EN"), "已本地化");

        assert_eq!(Locale::normalize("en-GB"), Locale::EnUs);
        assert_eq!(Locale::normalize("zh-CN"), Locale::ZhCn);
        assert_eq!(Locale::normalize("zh-Hans"), Locale::ZhCn);
        assert_eq!(Locale::normalize("ZH-tw"), Locale::ZhTw);
        assert_eq!(Locale::normalize("zh-Hant"), Locale::ZhTw);
        assert_eq!(Locale::normalize("zh-Hant-TW"), Locale::ZhTw);
        assert_eq!(Locale::normalize("hi"), Locale::HiIn);
        assert_eq!(Locale::normalize("es-MX"), Locale::EsEs);
        assert_eq!(Locale::normalize("fr-CA"), Locale::FrFr);
        assert_eq!(Locale::normalize("tr-TR"), Locale::TrTr);
        assert_eq!(Locale::normalize("tr"), Locale::TrTr);
        assert_eq!(Locale::normalize("unknown"), Locale::EnUs);
    }

    #[test]
    fn watt_and_temperature_formatting() {
        assert_eq!(format_watts(Locale::EnUs, None), EM_DASH);
        assert_eq!(format_watts(Locale::EnUs, Some(f64::NAN)), EM_DASH);
        assert_eq!(format_watts(Locale::EnUs, Some(f64::INFINITY)), EM_DASH);
        assert_eq!(format_watts(Locale::EnUs, Some(0.0)), "0.0 W");
        assert_eq!(format_watts(Locale::EnUs, Some(-0.01)), "0.0 W");
        assert_eq!(format_watts(Locale::EnUs, Some(45.0)), "45.0 W");
        assert_eq!(format_watts(Locale::EnUs, Some(45.34)), "45.3 W");
        assert_eq!(format_watts(Locale::FrFr, Some(45.34)), "45,3 W");
        assert_eq!(format_watts(Locale::TrTr, Some(12.5)), "12,5 W");
        assert_eq!(format_watts(Locale::EsEs, Some(9.2)), "9,2 W");

        assert_eq!(format_signed_watts(Locale::EnUs, None), EM_DASH);
        assert_eq!(format_signed_watts(Locale::EnUs, Some(0.02)), "0.0 W");
        assert_eq!(format_signed_watts(Locale::EnUs, Some(-0.02)), "0.0 W");
        assert_eq!(format_signed_watts(Locale::EnUs, Some(28.4)), "+28.4 W");
        assert_eq!(
            format_signed_watts(Locale::EnUs, Some(-15.7)),
            format!("{MINUS_SIGN}15.7 W")
        );
        assert_eq!(
            format_signed_watts(Locale::FrFr, Some(-15.7)),
            format!("{MINUS_SIGN}15,7 W")
        );

        assert_eq!(format_static_watts(Some(65)), "65 W");
        assert_eq!(format_static_watts(None), EM_DASH);

        assert_eq!(format_temperature(None, false), EM_DASH);
        assert_eq!(format_temperature(Some(72.0), false), "72 °C");
        assert_eq!(format_temperature(Some(100.0), true), "212 °F");
        assert_eq!(
            format_temperature_precise(Locale::FrFr, Some(65.5), false),
            "65,5 °C"
        );
        assert_eq!(format_percent(Some(80)), "80%");
        assert_eq!(format_percent(None), EM_DASH);
        assert_eq!(format_rpm(Some(0)), "0 RPM");
        assert_eq!(format_rpm(None), EM_DASH);
    }

    #[test]
    fn positional_formatter_handles_escaped_braces_and_out_of_range() {
        assert_eq!(format_positional("{{0}} = {0}", &["42"]), "{0} = 42");
        assert_eq!(format_positional("missing {2}", &["a"]), "missing {2}");
        assert_eq!(format_positional("ok {0}", &["& < >"]), "ok & < >");
    }

    #[test]
    fn xml_entities_are_unescaped() {
        // Confirm no raw XML entity sequences leak into parsed values.
        for locale in Locale::ALL {
            for (idx, key_name) in KEYS.iter().enumerate() {
                let val = get(locale, StringKey::from_index(idx).unwrap());
                assert!(
                    !val.contains("&amp;")
                        && !val.contains("&lt;")
                        && !val.contains("&gt;")
                        && !val.contains("&quot;")
                        && !val.contains("&apos;"),
                    "{}: unescaped entity in {key_name}: {val}",
                    locale.code()
                );
            }
        }
    }
}
