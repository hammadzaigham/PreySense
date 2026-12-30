//! Redacts PII, personal paths, credentials, API keys, serial numbers, and
//! machine identifiers from diagnostic text matching
//! `PreySense.Core/Diagnostics/DiagnosticReportSanitizer.cs`.

pub const REDACTED: &str = "<redacted>";

/// Sanitizes diagnostic text using explicitly supplied identity/path overrides
/// (falling back to process environment variables when an override is `None`).
pub fn sanitize_diagnostic_text(
    input: &str,
    user_name: Option<&str>,
    machine_name: Option<&str>,
    user_profile_path: Option<&str>,
    local_app_data_path: Option<&str>,
    app_data_path: Option<&str>,
) -> String {
    if input.is_empty() {
        return String::new();
    }

    let env_local = local_app_data_path
        .map(str::to_string)
        .or_else(|| env_non_empty("LOCALAPPDATA"));
    let env_app_data = app_data_path
        .map(str::to_string)
        .or_else(|| env_non_empty("APPDATA"));
    let env_profile = user_profile_path
        .map(str::to_string)
        .or_else(|| env_non_empty("USERPROFILE"));
    let env_user = user_name
        .map(str::to_string)
        .or_else(|| env_non_empty("USERNAME"))
        .or_else(|| env_non_empty("USER"));
    let env_machine = machine_name
        .map(str::to_string)
        .or_else(|| env_non_empty("COMPUTERNAME"))
        .or_else(|| env_non_empty("HOSTNAME"));

    sanitize_with_resolved(
        input,
        env_user.as_deref(),
        env_machine.as_deref(),
        env_profile.as_deref(),
        env_local.as_deref(),
        env_app_data.as_deref(),
    )
}

/// Sanitizes diagnostic text using only the explicitly supplied values (does
/// not read process environment variables), ideal for deterministic unit tests.
pub fn sanitize_with_explicit(
    input: &str,
    user_name: Option<&str>,
    machine_name: Option<&str>,
    user_profile_path: Option<&str>,
    local_app_data_path: Option<&str>,
    app_data_path: Option<&str>,
) -> String {
    if input.is_empty() {
        return String::new();
    }
    sanitize_with_resolved(
        input,
        user_name,
        machine_name,
        user_profile_path,
        local_app_data_path,
        app_data_path,
    )
}

/// Pre-resolved environment identity and path overrides so batch sanitizers
/// (e.g., recursive JSON export) read process environment variables only once.
#[derive(Debug, Clone, Default)]
pub struct ResolvedSanitizer {
    user_name: Option<String>,
    machine_name: Option<String>,
    user_profile_path: Option<String>,
    local_app_data_path: Option<String>,
    app_data_path: Option<String>,
}

impl ResolvedSanitizer {
    /// Captures overrides from process environment variables once.
    pub fn from_env() -> Self {
        Self {
            user_name: env_non_empty("USERNAME").or_else(|| env_non_empty("USER")),
            machine_name: env_non_empty("COMPUTERNAME").or_else(|| env_non_empty("HOSTNAME")),
            user_profile_path: env_non_empty("USERPROFILE"),
            local_app_data_path: env_non_empty("LOCALAPPDATA"),
            app_data_path: env_non_empty("APPDATA"),
        }
    }

    pub fn sanitize(&self, input: &str) -> String {
        if input.is_empty() {
            return String::new();
        }
        sanitize_with_resolved(
            input,
            self.user_name.as_deref(),
            self.machine_name.as_deref(),
            self.user_profile_path.as_deref(),
            self.local_app_data_path.as_deref(),
            self.app_data_path.as_deref(),
        )
    }
}

/// Sanitizes diagnostic text using the current process environment defaults.
pub fn sanitize_default(input: &str) -> String {
    ResolvedSanitizer::from_env().sanitize(input)
}

fn sanitize_with_resolved(
    input: &str,
    user_name: Option<&str>,
    machine_name: Option<&str>,
    user_profile_path: Option<&str>,
    local_app_data_path: Option<&str>,
    app_data_path: Option<&str>,
) -> String {
    let mut text = input.to_string();
    text = replace_literal_ci(&text, local_app_data_path, "%LOCALAPPDATA%");
    text = replace_literal_ci(&text, app_data_path, "%APPDATA%");
    text = replace_literal_ci(&text, user_profile_path, "%USERPROFILE%");

    text = redact_windows_user_paths(&text);
    text = redact_kv_secrets(&text);
    text = redact_cli_secrets(&text);
    text = redact_bearer_tokens(&text);
    text = redact_serial_identifiers(&text);
    text = redact_guids(&text);

    if let Some(u) = user_name {
        let trimmed = u.trim();
        if trimmed.len() >= 3 {
            text = redact_word_ci(&text, trimmed);
        }
    }
    if let Some(m) = machine_name {
        let trimmed = m.trim();
        if trimmed.len() >= 3 {
            text = redact_word_ci(&text, trimmed);
        }
    }

    text
}

fn env_non_empty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

/// Case-insensitive ASCII replacement safe on arbitrary UTF-8 strings.
/// Non-ASCII characters are lowercased as a byte identity, preserving indices.
fn ascii_lower_same_len(input: &str) -> Vec<u8> {
    input.bytes().map(|b| b.to_ascii_lowercase()).collect()
}

fn find_bytes(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || from + needle.len() > haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|rel| from + rel)
}

fn replace_literal_ci(input: &str, target: Option<&str>, replacement: &str) -> String {
    let Some(t) = target else {
        return input.to_string();
    };
    if t.trim().len() < 4 {
        return input.to_string();
    }
    let hay = ascii_lower_same_len(input);
    let needle = ascii_lower_same_len(t);
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(start) = find_bytes(&hay, &needle, cursor) {
        out.push_str(&input[cursor..start]);
        out.push_str(replacement);
        cursor = start + needle.len();
    }
    out.push_str(&input[cursor..]);
    out
}

fn is_word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn redact_word_ci(input: &str, word: &str) -> String {
    let hay = ascii_lower_same_len(input);
    let needle = ascii_lower_same_len(word);
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(start) = find_bytes(&hay, &needle, cursor) {
        let end = start + needle.len();
        let left_ok = start == 0 || !is_word_char(bytes[start - 1]);
        let right_ok = end == bytes.len() || !is_word_char(bytes[end]);
        if left_ok && right_ok {
            out.push_str(&input[cursor..start]);
            out.push_str(REDACTED);
            cursor = end;
        } else {
            let step = input[start..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&input[cursor..start + step]);
            cursor = start + step;
        }
    }
    out.push_str(&input[cursor..]);
    out
}

fn redact_windows_user_paths(input: &str) -> String {
    let hay = ascii_lower_same_len(input);
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if i + 9 <= bytes.len()
            && bytes[i].is_ascii_alphabetic()
            && bytes[i + 1] == b':'
            && matches!(bytes[i + 2], b'\\' | b'/')
        {
            let mut j = i + 3;
            while j < bytes.len() && matches!(bytes[j], b'\\' | b'/') {
                j += 1;
            }
            if hay[j..].starts_with(b"users") {
                let mut k = j + 5;
                if k < bytes.len() && matches!(bytes[k], b'\\' | b'/') {
                    while k < bytes.len() && matches!(bytes[k], b'\\' | b'/') {
                        k += 1;
                    }
                    let mut end = k;
                    while end < bytes.len()
                        && !matches!(
                            bytes[end],
                            b'\\' | b'/' | b'"' | b'\'' | b' ' | b'\t' | b'\r' | b'\n'
                        )
                    {
                        end += 1;
                    }
                    if end > k {
                        out.push_str(&input[i..k]);
                        out.push_str(REDACTED);
                        i = end;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_after_keys(input: &str, keys: &[&str], seps: &[char], min_val_len: usize) -> String {
    let hay = ascii_lower_same_len(input);
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while cursor < bytes.len() {
        let mut best: Option<(usize, usize)> = None;
        for &k in keys {
            if let Some(pos) = find_bytes(&hay, k.as_bytes(), cursor)
                && best.is_none_or(|(bp, blen)| pos < bp || (pos == bp && k.len() > blen))
            {
                best = Some((pos, k.len()));
            }
        }
        let Some((pos, klen)) = best else {
            out.push_str(&input[cursor..]);
            break;
        };
        let mut v = pos + klen;
        if !seps.iter().any(|c| c.is_ascii_whitespace()) {
            while v < bytes.len() && bytes[v].is_ascii_whitespace() {
                v += 1;
            }
        }
        if v < bytes.len() && seps.contains(&(bytes[v] as char)) {
            v += 1;
            while v < bytes.len() && bytes[v].is_ascii_whitespace() {
                v += 1;
            }
            if v < bytes.len() && matches!(bytes[v], b'"' | b'\'') {
                v += 1;
            }
            let mut end = v;
            while end < bytes.len()
                && !matches!(
                    bytes[end],
                    b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b',' | b';'
                )
            {
                end += 1;
            }
            if end - v >= min_val_len {
                out.push_str(&input[cursor..v]);
                out.push_str(REDACTED);
                cursor = end;
                continue;
            }
        }
        out.push_str(&input[cursor..pos + klen]);
        cursor = pos + klen;
    }
    out
}

fn redact_kv_secrets(input: &str) -> String {
    redact_after_keys(
        input,
        &[
            "steamgriddb_api_key",
            "steamgriddbapikey",
            "steamgriddb_key",
            "steamgriddb key",
            "x-api-key",
            "api_key",
            "api-key",
            "apikey",
            "credential",
            "password",
            "passwd",
            "secret",
            "token",
        ],
        &[':', '='],
        1,
    )
}

fn redact_cli_secrets(input: &str) -> String {
    redact_after_keys(
        input,
        &[
            "--steamgriddb-key",
            "--steamgriddb_key",
            "-steamgriddb-key",
            "-steamgriddb_key",
            "--api-key",
            "--api_key",
            "-api-key",
            "-api_key",
            "--password",
            "-password",
            "--passwd",
            "-passwd",
            "--secret",
            "-secret",
            "--token",
            "-token",
        ],
        &[' ', '\t'],
        1,
    )
}

fn redact_bearer_tokens(input: &str) -> String {
    let hay = ascii_lower_same_len(input);
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(rel) = find_bytes(&hay, b"bearer", cursor) {
        let mut start = rel + 6;
        let ws_start = start;
        while start < bytes.len() && bytes[start].is_ascii_whitespace() {
            start += 1;
        }
        if start == ws_start {
            out.push_str(&input[cursor..start]);
            cursor = start;
            continue;
        }
        let mut end = start;
        while end < bytes.len()
            && (bytes[end].is_ascii_alphanumeric()
                || matches!(bytes[end], b'-' | b'.' | b'_' | b'~' | b'+' | b'/' | b'='))
        {
            end += 1;
        }
        if end - start >= 6 {
            out.push_str(&input[cursor..start]);
            out.push_str(REDACTED);
            cursor = end;
        } else {
            out.push_str(&input[cursor..start]);
            cursor = start;
        }
    }
    out.push_str(&input[cursor..]);
    out
}

fn redact_serial_identifiers(input: &str) -> String {
    redact_after_keys(
        input,
        &[
            "serial number",
            "serialnumber",
            "machine guid",
            "machineguid",
            "machine id",
            "machineid",
            "system uuid",
            "systemuuid",
            "bios uuid",
            "biosuuid",
            "serial",
            "s/n",
            "sn",
        ],
        &[':', '='],
        4,
    )
}

fn redact_guids(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        let has_brace = bytes[i] == b'{';
        let g = if has_brace { i + 1 } else { i };
        if g + 36 <= bytes.len() && is_guid_body(&bytes[g..g + 36]) {
            let end = if has_brace && g + 36 < bytes.len() && bytes[g + 36] == b'}' {
                g + 37
            } else {
                g + 36
            };
            out.push_str(REDACTED);
            i = end;
            continue;
        }
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_guid_body(s: &[u8]) -> bool {
    if s.len() != 36 {
        return false;
    }
    for (idx, &b) in s.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}
