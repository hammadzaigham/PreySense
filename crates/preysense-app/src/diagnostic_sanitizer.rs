//! Redacts PII, personal paths, credentials, API keys, serial numbers, and
//! machine identifiers from diagnostic text (`DiagnosticReportSanitizer.cs`).

const REDACTED: &str = "<redacted>";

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

    if let Some(u) = user_name
        && u.trim().len() >= 3
    {
        text = redact_word_ci(&text, u.trim());
    }
    if let Some(m) = machine_name
        && m.trim().len() >= 3
    {
        text = redact_word_ci(&text, m.trim());
    }

    text
}

fn replace_literal_ci(input: &str, target: Option<&str>, replacement: &str) -> String {
    let Some(t) = target else {
        return input.to_string();
    };
    if t.trim().len() < 4 {
        return input.to_string();
    }
    let lower_in = input.to_ascii_lowercase();
    let lower_t = t.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(rel) = lower_in[cursor..].find(&lower_t) {
        let start = cursor + rel;
        out.push_str(&input[cursor..start]);
        out.push_str(replacement);
        cursor = start + lower_t.len();
    }
    out.push_str(&input[cursor..]);
    out
}

fn is_word_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn redact_word_ci(input: &str, word: &str) -> String {
    let lower_in = input.to_ascii_lowercase();
    let lower_w = word.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(rel) = lower_in[cursor..].find(&lower_w) {
        let start = cursor + rel;
        let end = start + lower_w.len();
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
    let lower = input.to_ascii_lowercase();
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
            if lower[j..].starts_with("users") {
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
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_after_keys(input: &str, keys: &[&str], seps: &[char], min_val_len: usize) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while cursor < input.len() {
        let mut best: Option<(usize, usize)> = None;
        for &k in keys {
            if let Some(rel) = lower[cursor..].find(k) {
                let pos = cursor + rel;
                let candidate = (pos, k.len());
                if best.is_none_or(|(bp, _)| pos < bp) {
                    best = Some(candidate);
                }
            }
        }
        let Some((pos, klen)) = best else {
            out.push_str(&input[cursor..]);
            break;
        };
        let mut v = pos + klen;
        let bytes = input.as_bytes();
        let is_kv_sep = seps.contains(&':') || seps.contains(&'=');
        if is_kv_sep && v < bytes.len() && matches!(bytes[v], b'"' | b'\'') {
            v += 1;
        }
        while v < bytes.len() && bytes[v].is_ascii_whitespace() {
            v += 1;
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
            "--api-key",
            "--api_key",
            "--password",
            "--passwd",
            "--secret",
            "--token",
        ],
        &[' ', '\t'],
        1,
    )
}

fn redact_bearer_tokens(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(rel) = lower[cursor..].find("bearer ") {
        let mut start = cursor + rel + 7;
        let bytes = input.as_bytes();
        while start < bytes.len() && matches!(bytes[start], b' ' | b'\t') {
            start += 1;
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
            "serial_number",
            "serial-number",
            "serialnumber",
            "machine guid",
            "machine_guid",
            "machineguid",
            "machine id",
            "machine_id",
            "machineid",
            "system uuid",
            "system_uuid",
            "systemuuid",
            "bios uuid",
            "bios_uuid",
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
        let ch = input[i..].chars().next().unwrap();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_paths_secrets_serials_guids_and_identifiers() {
        let raw = r#"User Alice on MY-LAPTOP at C:\Users\Alice\AppData\Local\PreySense
api_key="supersecret123" Authorization: Bearer abcdef1234567890
Serial Number: NX1234567890 GUID={12345678-1234-1234-1234-123456789abc}"#;
        let clean = sanitize_diagnostic_text(
            raw,
            Some("Alice"),
            Some("MY-LAPTOP"),
            Some(r"C:\Users\Alice"),
            Some(r"C:\Users\Alice\AppData\Local"),
            None,
        );
        assert!(!clean.contains("Alice"));
        assert!(!clean.contains("MY-LAPTOP"));
        assert!(!clean.contains("supersecret123"));
        assert!(!clean.contains("abcdef1234567890"));
        assert!(!clean.contains("NX1234567890"));
        assert!(!clean.contains("12345678-1234-1234-1234-123456789abc"));
        assert!(clean.contains("%LOCALAPPDATA%"));

        // Non-ASCII username non-boundary match must not panic, and extra spaces/JSON/snake_case redact.
        let edge =
            r#"Éricsson {"api_key": "jsonsecret99"} Bearer   tok12345678 serial_number=SN99887766"#;
        let clean_edge = sanitize_diagnostic_text(edge, Some("Éric"), None, None, None, None);
        assert!(clean_edge.contains("Éricsson"));
        assert!(!clean_edge.contains("jsonsecret99"));
        assert!(!clean_edge.contains("tok12345678"));
        assert!(!clean_edge.contains("SN99887766"));
    }
}
