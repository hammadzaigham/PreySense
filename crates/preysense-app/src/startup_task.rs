//! Startup Task Scheduler policy builder and allowlist validator matching
//! `PreySense.Frontend/Services/StartupTaskService.cs`.

use std::path::Path;

pub const TASK_NAME: &str = "PreySense";
pub const EXPECTED_EXECUTABLE_NAME: &str = "PreySense.exe";
pub const TASK_NAMESPACE: &str = "http://schemas.microsoft.com/windows/2004/02/mit/task";

pub fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\u{00}'..='\u{08}' | '\u{0B}' | '\u{0C}' | '\u{0E}'..='\u{1F}' => {}
            _ => out.push(ch),
        }
    }
    out
}

pub fn is_allowed_startup_executable_path(
    exe_path: &str,
    exists_fn: impl Fn(&Path) -> bool,
) -> bool {
    if exe_path.chars().any(|c| c.is_control() || c == '"') {
        return false;
    }
    let trimmed = exe_path.trim();
    if trimmed.is_empty() {
        return false;
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return false;
    }
    let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !file_name.eq_ignore_ascii_case(EXPECTED_EXECUTABLE_NAME) {
        return false;
    }
    exists_fn(path)
}

#[derive(Debug, Clone)]
struct XmlNode {
    local_name: String,
    namespace: String,
    attrs: Vec<(String, String)>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn child(&self, name: &str, ns: &str) -> Option<&XmlNode> {
        self.children
            .iter()
            .find(|c| c.local_name == name && c.namespace == ns)
    }

    fn children_named<'a>(&'a self, name: &'a str, ns: &'a str) -> impl Iterator<Item = &'a XmlNode> {
        self.children
            .iter()
            .filter(move |c| c.local_name == name && c.namespace == ns)
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }
}

fn unescape_xml(input: &str) -> Option<String> {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let semi = after.find(';')?;
        let entity = &after[..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                let code = u32::from_str_radix(&entity[2..], 16).ok()?;
                out.push(char::from_u32(code)?);
            }
            _ if entity.starts_with('#') => {
                let code = entity[1..].parse::<u32>().ok()?;
                out.push(char::from_u32(code)?);
            }
            _ => return None,
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    Some(out)
}

/// Minimal XML parser for Windows Task Scheduler `/Query /XML` output.
/// Handles BOM, XML declaration, comments, CDATA, default/prefixed namespaces,
/// self-closing tags, attributes, and character/entity references.
fn parse_xml_root(raw: &str) -> Option<XmlNode> {
    let mut s = raw.trim_start_matches('\u{FEFF}').trim();
    loop {
        if let Some(rest) = s.strip_prefix("<?") {
            let end = rest.find("?>")?;
            s = rest[end + 2..].trim_start();
        } else if let Some(rest) = s.strip_prefix("<!--") {
            let end = rest.find("-->")?;
            s = rest[end + 3..].trim_start();
        } else {
            break;
        }
    }
    let (node, rest) = parse_xml_element(s, "")?;
    let mut tail = rest.trim_start();
    while let Some(after) = tail.strip_prefix("<!--") {
        let end = after.find("-->")?;
        tail = after[end + 3..].trim_start();
    }
    tail.is_empty().then_some(node)
}

fn parse_xml_element<'a>(input: &'a str, inherited_ns: &str) -> Option<(XmlNode, &'a str)> {
    let after_lt = input.strip_prefix('<')?;
    if after_lt.starts_with(['/', '!', '?']) {
        return None;
    }
    let name_end = after_lt
        .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
        .unwrap_or(after_lt.len());
    let full_name = &after_lt[..name_end];
    if full_name.is_empty() {
        return None;
    }
    let mut rest = &after_lt[name_end..];
    let mut attrs = Vec::new();
    let mut default_ns = inherited_ns.to_owned();
    let self_closing = loop {
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix("/>") {
            rest = after;
            break true;
        }
        if let Some(after) = rest.strip_prefix('>') {
            rest = after;
            break false;
        }
        let eq = rest.find('=')?;
        let attr_name = rest[..eq].trim();
        if attr_name.is_empty() {
            return None;
        }
        let after_eq = rest[eq + 1..].trim_start();
        let quote = after_eq.chars().next()?;
        if !matches!(quote, '"' | '\'') {
            return None;
        }
        let after_open = &after_eq[1..];
        let close = after_open.find(quote)?;
        let attr_val = unescape_xml(&after_open[..close])?;
        if attr_name == "xmlns" {
            default_ns = attr_val;
        } else {
            attrs.push((attr_name.to_owned(), attr_val));
        }
        rest = &after_open[close + 1..];
    };

    let (prefix, local_name) = match full_name.split_once(':') {
        Some((p, l)) => (Some(p), l),
        None => (None, full_name),
    };
    let namespace = if prefix.is_some() {
        // Task Scheduler emits unprefixed elements in the default namespace;
        // if a prefix is used, accept matching xmlns:<prefix> when declared.
        let pkey = format!("xmlns:{}", prefix.unwrap_or_default());
        attrs
            .iter()
            .find(|(k, _)| k == &pkey)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| default_ns.clone())
    } else {
        default_ns.clone()
    };
    let mut node = XmlNode {
        local_name: local_name.to_owned(),
        namespace,
        attrs,
        text: String::new(),
        children: Vec::new(),
    };
    if self_closing {
        return Some((node, rest));
    }

    loop {
        if let Some(close_rest) = rest.strip_prefix("</") {
            let gt = close_rest.find('>')?;
            let close_name = close_rest[..gt].trim();
            if close_name != full_name {
                return None;
            }
            return Some((node, &close_rest[gt + 1..]));
        }
        if let Some(comment_rest) = rest.strip_prefix("<!--") {
            let end = comment_rest.find("-->")?;
            rest = &comment_rest[end + 3..];
        } else if let Some(cdata_rest) = rest.strip_prefix("<![CDATA[") {
            let end = cdata_rest.find("]]>")?;
            node.text.push_str(&cdata_rest[..end]);
            rest = &cdata_rest[end + 3..];
        } else if rest.starts_with('<') {
            let (child, after_child) = parse_xml_element(rest, &default_ns)?;
            node.children.push(child);
            rest = after_child;
        } else {
            let next_lt = rest.find('<')?;
            let text_piece = unescape_xml(&rest[..next_lt])?;
            node.text.push_str(&text_piece);
            rest = &rest[next_lt..];
        }
    }
}

fn xml_enabled(el: Option<&XmlNode>) -> bool {
    match el {
        None => true,
        Some(node) => matches!(node.text.trim(), "true" | "1"),
    }
}

fn xml_value_or_default<'a>(parent: Option<&'a XmlNode>, name: &str, default: &'a str) -> &'a str {
    parent
        .and_then(|p| p.child(name, TASK_NAMESPACE))
        .map(|n| n.text.trim())
        .unwrap_or(default)
}

/// Extracts `<Actions><Exec><Command>` from Task Scheduler XML, stripping outer quotes.
pub fn read_task_command(xml: &str) -> Option<String> {
    let root = parse_xml_root(xml)?;
    if root.local_name != "Task" || root.namespace != TASK_NAMESPACE {
        return None;
    }
    let command = root
        .child("Actions", TASK_NAMESPACE)?
        .child("Exec", TASK_NAMESPACE)?
        .child("Command", TASK_NAMESPACE)?
        .text
        .trim()
        .trim_matches('"')
        .to_owned();
    (!command.is_empty()).then_some(command)
}

/// Returns `true` when `xml` represents an enabled `\PreySense` logon task
/// owned by `user_sid` with at least one enabled matching `LogonTrigger`.
pub fn is_enabled_task_xml(
    xml: &str,
    user_sid: &str,
    user_matches: impl Fn(&str, &str) -> bool,
) -> bool {
    let user_sid = user_sid.trim();
    if user_sid.is_empty() {
        return false;
    }
    let Some(root) = parse_xml_root(xml) else {
        return false;
    };
    if root.local_name != "Task" || root.namespace != TASK_NAMESPACE {
        return false;
    }
    let Some(principal) = root
        .child("Principals", TASK_NAMESPACE)
        .and_then(|p| p.child("Principal", TASK_NAMESPACE))
    else {
        return false;
    };
    let Some(principal_user) = principal
        .child("UserId", TASK_NAMESPACE)
        .map(|n| n.text.trim())
        .filter(|s| !s.is_empty())
    else {
        return false;
    };
    if !user_matches(principal_user, user_sid) {
        return false;
    }
    let settings_enabled = root
        .child("Settings", TASK_NAMESPACE)
        .and_then(|s| s.child("Enabled", TASK_NAMESPACE));
    if !xml_enabled(settings_enabled) {
        return false;
    }
    let Some(triggers) = root.child("Triggers", TASK_NAMESPACE) else {
        return false;
    };
    triggers
        .children_named("LogonTrigger", TASK_NAMESPACE)
        .any(|trigger| {
            let trig_enabled = trigger.child("Enabled", TASK_NAMESPACE);
            let trig_user = trigger
                .child("UserId", TASK_NAMESPACE)
                .map(|n| n.text.trim())
                .filter(|s| !s.is_empty());
            xml_enabled(trig_enabled)
                && trig_user.is_none_or(|actual| user_matches(actual, user_sid))
        })
}

/// Verifies durable logon policy against `StartupTaskService.MatchesTaskXml`.
pub fn matches_task_xml(
    xml: &str,
    exe_path: &str,
    user_sid: &str,
    user_matches: impl Fn(&str, &str) -> bool,
) -> bool {
    if !is_enabled_task_xml(xml, user_sid, user_matches) {
        return false;
    }
    let Some(command) = read_task_command(xml) else {
        return false;
    };
    if !command.eq_ignore_ascii_case(exe_path.trim()) {
        return false;
    }
    let Some(root) = parse_xml_root(xml) else {
        return false;
    };
    let settings = root.child("Settings", TASK_NAMESPACE);
    let principal = root
        .child("Principals", TASK_NAMESPACE)
        .and_then(|p| p.child("Principal", TASK_NAMESPACE));
    let triggers = root.child("Triggers", TASK_NAMESPACE);
    let trigger = triggers.and_then(|t| t.child("LogonTrigger", TASK_NAMESPACE));
    let actions = root.child("Actions", TASK_NAMESPACE);
    let exec = actions.and_then(|a| a.child("Exec", TASK_NAMESPACE));
    let idle = settings.and_then(|s| s.child("IdleSettings", TASK_NAMESPACE));
    let working_dir = Path::new(exe_path.trim())
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();

    principal
        .and_then(|p| p.child("LogonType", TASK_NAMESPACE))
        .is_some_and(|n| n.text.trim() == "InteractiveToken")
        && principal
            .and_then(|p| p.child("RunLevel", TASK_NAMESPACE))
            .is_some_and(|n| n.text.trim() == "HighestAvailable")
        && xml_value_or_default(settings, "DisallowStartIfOnBatteries", "false") == "false"
        && xml_value_or_default(settings, "StopIfGoingOnBatteries", "false") == "false"
        && xml_value_or_default(settings, "StartWhenAvailable", "true") == "true"
        && xml_value_or_default(settings, "ExecutionTimeLimit", "PT0S") == "PT0S"
        && xml_value_or_default(settings, "MultipleInstancesPolicy", "IgnoreNew") == "IgnoreNew"
        && xml_value_or_default(settings, "RunOnlyIfIdle", "false") == "false"
        && xml_value_or_default(settings, "RunOnlyIfNetworkAvailable", "false") == "false"
        && xml_value_or_default(idle, "StopOnIdleEnd", "false") == "false"
        && xml_value_or_default(idle, "RestartOnIdle", "false") == "false"
        && triggers.is_some_and(|t| t.children.len() == 1)
        && actions.is_some_and(|a| a.children.len() == 1)
        && trigger
            .and_then(|t| t.child("EndBoundary", TASK_NAMESPACE))
            .is_none()
        && trigger
            .and_then(|t| t.child("StartBoundary", TASK_NAMESPACE))
            .is_none()
        && trigger
            .and_then(|t| t.child("Delay", TASK_NAMESPACE))
            .is_none()
        && exec
            .and_then(|e| e.child("Arguments", TASK_NAMESPACE))
            .is_some_and(|n| n.text.trim() == "--minimized")
        && exec
            .and_then(|e| e.child("WorkingDirectory", TASK_NAMESPACE))
            .is_some_and(|n| n.text.trim().eq_ignore_ascii_case(&working_dir))
        && actions.and_then(|a| a.attr("Context")) == principal.and_then(|p| p.attr("id"))
}

pub fn build_logon_task_xml(exe_path: &str, user_id: &str) -> String {
    let command = escape_xml(exe_path);
    let working_dir = Path::new(exe_path)
        .parent()
        .map(|p| escape_xml(&p.to_string_lossy()))
        .unwrap_or_default();
    let user = escape_xml(user_id);
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="{TASK_NAMESPACE}">
  <RegistrationInfo>
    <URI>\{TASK_NAME}</URI>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
    </LogonTrigger>
  </Triggers>
  <Actions Context="Author">
    <Exec>
      <Command>{command}</Command>
      <Arguments>--minimized</Arguments>
      <WorkingDirectory>{working_dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_only_absolute_preysense_exe() {
        assert!(is_allowed_startup_executable_path(
            r"D:\Applications\PreySense\PreySense.exe",
            |_| true
        ));
        assert!(!is_allowed_startup_executable_path(
            r"D:\Applications\PreySense\Other.exe",
            |_| true
        ));
        assert!(!is_allowed_startup_executable_path(
            r"PreySense.exe",
            |_| true
        ));
        assert!(!is_allowed_startup_executable_path(
            r"D:\Applications\PreySense\PreySense.exe",
            |_| false
        ));
        assert!(!is_allowed_startup_executable_path(
            "D:\\Applications\\PreySense\\PreySense.exe\r\n",
            |_| true
        ));
        assert!(!is_allowed_startup_executable_path(
            r#""D:\Applications\PreySense\PreySense.exe""#,
            |_| true
        ));
        assert_eq!(escape_xml("ok\x00bad\x07&<"), "okbad&amp;&lt;");
    }

    #[test]
    fn escapes_xml_and_sets_minimized_logon_policy() {
        let xml = build_logon_task_xml(r"D:\Games & Apps\PreySense\PreySense.exe", "S-1-5-21-1");
        assert!(xml.contains(TASK_NAMESPACE));
        assert!(xml.contains("<Command>D:\\Games &amp; Apps\\PreySense\\PreySense.exe</Command>"));
        assert!(
            xml.contains("<WorkingDirectory>D:\\Games &amp; Apps\\PreySense</WorkingDirectory>")
        );
        assert!(xml.contains("<Arguments>--minimized</Arguments>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
    }

    #[test]
    fn validates_enabled_and_durable_task_xml_policy() {
        let exact = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        let sid = "S-1-5-21-1000-2000-3000-1001";
        let exe = r"D:\Games & Apps\PreySense\PreySense.exe";
        let xml = build_logon_task_xml(exe, sid);

        assert!(is_enabled_task_xml(&xml, sid, exact));
        assert!(matches_task_xml(&xml, exe, sid, exact));
        assert_eq!(read_task_command(&xml).as_deref(), Some(exe));

        // Different owner SID fails.
        assert!(!is_enabled_task_xml(&xml, "S-1-5-21-9999", exact));
        // Moved executable fails policy match.
        assert!(!matches_task_xml(&xml, r"D:\Other\PreySense.exe", sid, exact));

        // Disabled task or disabled trigger fails enabled check.
        let disabled = xml.replace("<Enabled>true</Enabled>", "<Enabled>false</Enabled>");
        assert!(!is_enabled_task_xml(&disabled, sid, exact));

        // Modified ExecutionTimeLimit fails policy match.
        let bad_limit = xml.replace(
            "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>",
            "<ExecutionTimeLimit>PT72H</ExecutionTimeLimit>",
        );
        assert!(is_enabled_task_xml(&bad_limit, sid, exact));
        assert!(!matches_task_xml(&bad_limit, exe, sid, exact));

        // Task Scheduler dropping default leaves still matches durable policy.
        let sparse = xml
            .replace("    <StartWhenAvailable>true</StartWhenAvailable>\n", "")
            .replace("    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\n", "")
            .replace("    <RunOnlyIfIdle>false</RunOnlyIfIdle>\n", "")
            .replace(
                "    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>\n",
                "",
            );
        assert!(matches_task_xml(&sparse, exe, sid, exact));

        // Older build with trigger UserId rewritten to DOMAIN\user still matches via callback.
        let legacy_trig = xml.replace(
            "<LogonTrigger>\n      <Enabled>true</Enabled>",
            "<LogonTrigger>\n      <Enabled>true</Enabled>\n      <UserId>PC\\User</UserId>",
        );
        assert!(matches_task_xml(&legacy_trig, exe, sid, |a, e| {
            a.eq_ignore_ascii_case(e) || (a == r"PC\User" && e == sid)
        }));
    }
}
