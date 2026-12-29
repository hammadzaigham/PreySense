//! Safe untrusted release-note Markdown parser producing native UI blocks
//! without HTML/script execution (matching `MarkdownNotesRenderer.cs`).

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownInline {
    Text(String),
    Bold(String),
    Italic(String),
    Code(String),
    Link { label: String, url: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownBlock {
    Heading {
        level: u8,
        inlines: Vec<MarkdownInline>,
    },
    Paragraph {
        secondary: bool,
        inlines: Vec<MarkdownInline>,
    },
    BulletList(Vec<Vec<MarkdownInline>>),
    NumberedList(Vec<Vec<MarkdownInline>>),
    Table {
        headers: Vec<Vec<MarkdownInline>>,
        rows: Vec<Vec<Vec<MarkdownInline>>>,
    },
}

pub fn parse_release_notes(markdown: Option<&str>) -> Vec<MarkdownBlock> {
    let Some(raw) = markdown else {
        return vec![empty_notes_block()];
    };
    if raw.trim().is_empty() {
        return vec![empty_notes_block()];
    }

    let sanitized = sanitize_markup(raw);
    let lines: Vec<&str> = sanitized.lines().collect();
    let mut blocks: Vec<MarkdownBlock> = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i].trim();
        if line.is_empty() {
            i += 1;
            continue;
        }

        if is_table_row(line) && i + 1 < lines.len() && is_table_separator(lines[i + 1].trim()) {
            let headers = split_table_cells(line)
                .into_iter()
                .map(|c| parse_inlines(&c))
                .collect();
            let mut rows = Vec::new();
            i += 2;
            while i < lines.len() && is_table_row(lines[i].trim()) {
                let row = split_table_cells(lines[i].trim())
                    .into_iter()
                    .map(|c| parse_inlines(&c))
                    .collect();
                rows.push(row);
                i += 1;
            }
            blocks.push(MarkdownBlock::Table { headers, rows });
            continue;
        }

        if let Some(rest) = line.strip_prefix("### ") {
            blocks.push(MarkdownBlock::Heading {
                level: 3,
                inlines: parse_inlines(rest.trim()),
            });
            i += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix("## ") {
            blocks.push(MarkdownBlock::Heading {
                level: 2,
                inlines: parse_inlines(rest.trim()),
            });
            i += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix("# ") {
            blocks.push(MarkdownBlock::Heading {
                level: 1,
                inlines: parse_inlines(rest.trim()),
            });
            i += 1;
            continue;
        }

        if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            let mut items = vec![parse_inlines(rest.trim())];
            i += 1;
            while i < lines.len() {
                let next = lines[i].trim();
                if let Some(r) = next.strip_prefix("- ").or_else(|| next.strip_prefix("* ")) {
                    items.push(parse_inlines(r.trim()));
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(MarkdownBlock::BulletList(items));
            continue;
        }

        if let Some(rest) = strip_numbered_prefix(line) {
            let mut items = vec![parse_inlines(rest.trim())];
            i += 1;
            while i < lines.len() {
                let next = lines[i].trim();
                if let Some(r) = strip_numbered_prefix(next) {
                    items.push(parse_inlines(r.trim()));
                    i += 1;
                } else {
                    break;
                }
            }
            blocks.push(MarkdownBlock::NumberedList(items));
            continue;
        }

        blocks.push(MarkdownBlock::Paragraph {
            secondary: false,
            inlines: parse_inlines(line),
        });
        i += 1;
    }

    if blocks.is_empty() {
        vec![empty_notes_block()]
    } else {
        blocks
    }
}

fn empty_notes_block() -> MarkdownBlock {
    MarkdownBlock::Paragraph {
        secondary: true,
        inlines: vec![MarkdownInline::Text(
            "No release notes were provided for this release.".to_string(),
        )],
    }
}

fn strip_numbered_prefix(line: &str) -> Option<&str> {
    let digit_end = line.find(|c: char| !c.is_ascii_digit())?;
    if digit_end == 0 {
        return None;
    }
    line[digit_end..].strip_prefix(". ")
}

fn is_table_row(line: &str) -> bool {
    line.starts_with('|') && line.ends_with('|') && line[1..].contains('|')
}

fn is_table_separator(line: &str) -> bool {
    is_table_row(line)
        && line
            .bytes()
            .all(|b| matches!(b, b'|' | b'-' | b':' | b' ' | b'\t'))
}

fn split_table_cells(line: &str) -> Vec<String> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(|s| s.trim().to_string())
        .collect()
}

fn is_safe_https_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return false;
    }
    let Some(prefix) = trimmed.get(..8) else {
        return false;
    };
    if trimmed.len() <= 8 || !prefix.eq_ignore_ascii_case("https://") {
        return false;
    }
    let rest = &trimmed[8..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    !rest[..authority_end].is_empty()
}

fn find_closing_tag_end(lower: &str, from: usize, tag: &str) -> Option<usize> {
    let close_prefix = format!("</{tag}");
    let mut search = from;
    while let Some(rel) = lower[search..].find(&close_prefix) {
        let start = search + rel;
        let mut cur = start + close_prefix.len();
        let bytes = lower.as_bytes();
        while cur < bytes.len() && bytes[cur].is_ascii_whitespace() {
            cur += 1;
        }
        if cur < bytes.len() && bytes[cur] == b'>' {
            return Some(cur + 1);
        }
        search = start + close_prefix.len();
    }
    None
}

fn strip_tag_blocks(input: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;

    while let Some(rel_start) = lower[cursor..].find(&open) {
        let start = cursor + rel_start;
        out.push_str(&input[cursor..start]);
        let after_open = start + open.len();
        // Ensure boundary after tag name.
        if let Some(next_ch) = lower[after_open..].chars().next()
            && !matches!(next_ch, '>' | ' ' | '\t' | '\n' | '\r' | '/')
        {
            out.push_str(&input[start..after_open]);
            cursor = after_open;
            continue;
        }
        if let Some(end) = find_closing_tag_end(&lower, after_open, tag) {
            cursor = end;
        } else {
            cursor = input.len();
        }
    }
    out.push_str(&input[cursor..]);
    out
}

fn strip_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(rel) = input[cursor..].find("<!--") {
        let start = cursor + rel;
        out.push_str(&input[cursor..start]);
        if let Some(end) = input[start + 4..].find("-->") {
            cursor = start + 4 + end + 3;
        } else {
            cursor = input.len();
        }
    }
    out.push_str(&input[cursor..]);
    out
}

fn strip_markdown_images(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    while let Some(rel) = input[cursor..].find("![") {
        let start = cursor + rel;
        out.push_str(&input[cursor..start]);
        if let Some(mid) = input[start + 2..].find("](")
            && let Some(end) = input[start + 2 + mid + 2..].find(')')
        {
            cursor = start + 2 + mid + 2 + end + 1;
        } else {
            out.push_str("![");
            cursor = start + 2;
        }
    }
    out.push_str(&input[cursor..]);
    out
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while let Some(rel) = input[i..].find('&') {
        let amp = i + rel;
        out.push_str(&input[i..amp]);
        let rest = &input[amp..];
        let matched = [
            ("&amp;", "&"),
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&quot;", "\""),
            ("&#39;", "'"),
            ("&apos;", "'"),
            ("&nbsp;", " "),
        ]
        .into_iter()
        .find(|(entity, _)| rest.starts_with(entity));
        if let Some((entity, decoded)) = matched {
            out.push_str(decoded);
            i = amp + entity.len();
        } else {
            out.push('&');
            i = amp + 1;
        }
    }
    out.push_str(&input[i..]);
    out
}

fn sanitize_markup(raw: &str) -> String {
    let mut text = raw.replace("\r\n", "\n");
    text = strip_tag_blocks(&text, "script");
    text = strip_tag_blocks(&text, "style");
    text = strip_comments(&text);
    text = strip_markdown_images(&text);

    // Replace HTML tags, preserving block breaks and safe https anchors as Markdown links.
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let bytes = text.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(rel_gt) = text[i..].find('>')
        {
            let tag_inner = text[i + 1..i + rel_gt].trim();
            let lower = tag_inner.to_ascii_lowercase();
            let is_br = lower
                .strip_prefix("br")
                .is_some_and(|r| r.is_empty() || r.starts_with([' ', '\t', '\n', '\r', '/']));
            let is_anchor = lower
                .strip_prefix('a')
                .is_some_and(|r| r.starts_with([' ', '\t', '\n', '\r']));
            if is_br
                || matches!(
                    lower.as_str(),
                    "/p" | "/div" | "/li" | "/tr" | "/h1" | "/h2" | "/h3" | "/h4" | "/h5" | "/h6"
                )
            {
                out.push('\n');
            } else if is_anchor
                && let Some(rel_close) = text[i + rel_gt + 1..].to_ascii_lowercase().find("</a>")
            {
                let inner_raw = &text[i + rel_gt + 1..i + rel_gt + 1 + rel_close];
                let inner = strip_any_tags(inner_raw).trim().to_string();
                if let Some(href) = extract_href(tag_inner)
                    && is_safe_https_url(&href)
                    && !inner.is_empty()
                    && !inner.contains("](")
                    && !href.contains(')')
                {
                    out.push_str(&format!("[{inner}]({href})"));
                } else {
                    out.push_str(&inner);
                }
                i = i + rel_gt + 1 + rel_close + 4;
                continue;
            }
            i += rel_gt + 1;
            continue;
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    decode_html_entities(&out)
}

fn strip_any_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn extract_href(tag_inner: &str) -> Option<String> {
    let lower = tag_inner.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut search = 0;
    while let Some(rel) = lower[search..].find("href") {
        let idx = search + rel;
        let boundary_ok = idx > 0 && bytes[idx - 1].is_ascii_whitespace();
        if boundary_ok {
            let after = tag_inner[idx + 4..].trim_start();
            if let Some(after_eq) = after.strip_prefix('=') {
                let after_eq = after_eq.trim_start();
                let quote = after_eq.chars().next()?;
                if quote != '"' && quote != '\'' {
                    return None;
                }
                let rest = &after_eq[quote.len_utf8()..];
                let end = rest.find(quote)?;
                return Some(rest[..end].trim().to_string());
            }
        }
        search = idx + 4;
    }
    None
}

fn parse_inlines(text: &str) -> Vec<MarkdownInline> {
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut i = 0;

    let flush = |b: &mut String, o: &mut Vec<MarkdownInline>| {
        if !b.is_empty() {
            o.push(MarkdownInline::Text(std::mem::take(b)));
        }
    };

    while i < text.len() {
        let rest = &text[i..];
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
            && end > 0
        {
            flush(&mut buf, &mut out);
            out.push(MarkdownInline::Bold(after[..end].to_string()));
            i += 2 + end + 2;
            continue;
        }
        if let Some(after) = rest.strip_prefix('*')
            && let Some(end) = after.find('*')
            && end > 0
            && !after[..end].contains('\n')
        {
            flush(&mut buf, &mut out);
            out.push(MarkdownInline::Italic(after[..end].to_string()));
            i += 1 + end + 1;
            continue;
        }
        if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`')
            && end > 0
        {
            flush(&mut buf, &mut out);
            out.push(MarkdownInline::Code(after[..end].to_string()));
            i += 1 + end + 1;
            continue;
        }
        if let Some(after) = rest.strip_prefix('[')
            && let Some(mid) = after.find("](")
            && mid > 0
            && let Some(end) = after[mid + 2..].find(')')
        {
            let label = &after[..mid];
            let url = &after[mid + 2..mid + 2 + end];
            flush(&mut buf, &mut out);
            if is_safe_https_url(url) {
                out.push(MarkdownInline::Link {
                    label: label.to_string(),
                    url: url.to_string(),
                });
            } else {
                out.push(MarkdownInline::Text(label.to_string()));
            }
            i += 1 + mid + 2 + end + 1;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        buf.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut buf, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_scripts_images_and_unsafe_links() {
        let md = r#"## Release Notes
<script>alert('xss')</script>
![banner](https://evil.example/x.png)
- **Fixed** `fan curve` and [docs](https://example.com/docs)
- [blocked](javascript:alert(1))
<a href="https://github.com/org/repo">Repo</a>"#;

        let blocks = parse_release_notes(Some(md));
        assert!(matches!(blocks[0], MarkdownBlock::Heading { level: 2, .. }));
        let serialized = format!("{blocks:?}");
        assert!(!serialized.contains("alert"));
        assert!(!serialized.contains("evil.example"));
        assert!(!serialized.contains("javascript:"));
        assert!(serialized.contains("https://example.com/docs"));
        assert!(serialized.contains("https://github.com/org/repo"));
    }

    #[test]
    fn parses_markdown_tables() {
        let md = "| Key | Value |\n| --- | --- |\n| PL1 | `45 W` |";
        let blocks = parse_release_notes(Some(md));
        assert!(
            matches!(blocks.as_slice(), [MarkdownBlock::Table { rows, .. }] if rows.len() == 1)
        );
    }

    #[test]
    fn guards_utf8_urls_tag_boundaries_and_single_pass_entities() {
        assert!(!is_safe_https_url("ééééé"));
        assert!(!is_safe_https_url(r"https://evil.example\.github.com/x"));
        assert!(!is_safe_https_url("https:///empty-host"));

        let md = "<script>alert(1)</script >\n<a\thref=\"https://github.com/org/repo\">OK</a>\n<a data-href=\"https://evil.example\">NoLink</a>\n<a href=\"https://github.com/org/repo\">spoof](https://evil.example)</a>\n&amp;lt;literal&amp;gt;\n<brcode>kept</brcode>";
        let blocks = parse_release_notes(Some(md));
        let rendered = format!("{blocks:?}");
        assert!(!rendered.contains("alert(1)"));
        assert!(rendered.contains("https://github.com/org/repo"));
        assert!(!rendered.contains("url: \"https://evil.example\""));
        assert!(rendered.contains("&lt;literal&gt;"));
        assert!(rendered.contains("kept"));
        assert!(!rendered.contains("Link { label: \"spoof\""));
    }
}
