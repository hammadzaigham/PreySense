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
}
