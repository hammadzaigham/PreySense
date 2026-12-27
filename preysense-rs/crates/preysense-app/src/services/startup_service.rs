//! Windows Task Scheduler (`schtasks.exe`) execution layer around
//! `crate::startup_task`, validating the absolute `PreySense.exe` allowlist
//! before creating/querying/deleting the `\PreySense` logon task.

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::startup_task::{TASK_NAME, build_logon_task_xml, is_allowed_startup_executable_path};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Abstraction over `schtasks.exe` execution so unit tests stay isolated.
pub trait TaskSchedulerRunner {
    fn run(&mut self, args: &[String]) -> Result<(i32, String), String>;
}

/// Real Windows `schtasks.exe` runner with `CREATE_NO_WINDOW`.
#[derive(Debug, Default)]
pub struct SystemSchtasksRunner;

impl TaskSchedulerRunner for SystemSchtasksRunner {
    fn run(&mut self, args: &[String]) -> Result<(i32, String), String> {
        let output = Command::new("schtasks.exe")
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("Failed to invoke schtasks.exe: {e}"))?;
        let code = output.status.code().unwrap_or(-1);
        let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
        if !output.stderr.is_empty() {
            if !combined.is_empty() {
                combined.push('\n');
            }
            combined.push_str(&String::from_utf8_lossy(&output.stderr));
        }
        Ok((code, combined))
    }
}

/// Queries whether the `\PreySense` logon task exists.
pub fn is_startup_task_registered<R: TaskSchedulerRunner>(runner: &mut R) -> Result<bool, String> {
    let args = vec!["/Query".to_owned(), "/TN".to_owned(), TASK_NAME.to_owned()];
    let (code, output) = runner.run(&args)?;
    if code == 0 {
        return Ok(true);
    }
    let lower = output.to_ascii_lowercase();
    if lower.contains("cannot find") || lower.contains("does not exist") || code == 1 {
        return Ok(false);
    }
    Err(format!("schtasks /Query failed (exit {code}): {output}"))
}

/// Creates or replaces the `\PreySense` logon task after verifying `exe_path`.
pub fn register_startup_task<R: TaskSchedulerRunner>(
    runner: &mut R,
    exe_path: &str,
    user_id: &str,
) -> Result<(), String> {
    if !is_allowed_startup_executable_path(exe_path, Path::exists) {
        return Err(
            "Startup task registration refused: executable must be an existing PreySense.exe."
                .to_owned(),
        );
    }
    let xml = build_logon_task_xml(exe_path, user_id);
    // Encode UTF-16LE with BOM to match `encoding="UTF-16"` expected by `schtasks /XML`.
    let mut utf16_bytes = Vec::with_capacity(2 + xml.len() * 2);
    utf16_bytes.extend_from_slice(&[0xFF, 0xFE]);
    for unit in xml.encode_utf16() {
        utf16_bytes.extend_from_slice(&unit.to_le_bytes());
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let temp_xml = std::env::temp_dir().join(format!(
        "preysense_startup_{}_{nanos}.xml",
        std::process::id()
    ));
    fs::write(&temp_xml, &utf16_bytes)
        .map_err(|e| format!("Failed to write temporary task XML: {e}"))?;

    let args = vec![
        "/Create".to_owned(),
        "/TN".to_owned(),
        TASK_NAME.to_owned(),
        "/XML".to_owned(),
        temp_xml.to_string_lossy().into_owned(),
        "/F".to_owned(),
    ];
    let result = runner.run(&args);
    let _ = fs::remove_file(&temp_xml);

    let (code, output) = result?;
    if code == 0 {
        Ok(())
    } else {
        Err(format!("schtasks /Create failed (exit {code}): {output}"))
    }
}

/// Deletes the `\PreySense` logon task cleanly (idempotent if already absent).
pub fn unregister_startup_task<R: TaskSchedulerRunner>(runner: &mut R) -> Result<(), String> {
    let args = vec![
        "/Delete".to_owned(),
        "/TN".to_owned(),
        TASK_NAME.to_owned(),
        "/F".to_owned(),
    ];
    let (code, output) = runner.run(&args)?;
    if code == 0 {
        return Ok(());
    }
    let lower = output.to_ascii_lowercase();
    if lower.contains("cannot find") || lower.contains("does not exist") {
        return Ok(());
    }
    Err(format!("schtasks /Delete failed (exit {code}): {output}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockRunner {
        commands: Vec<Vec<String>>,
        next_exit: i32,
        next_output: String,
    }

    impl TaskSchedulerRunner for MockRunner {
        fn run(&mut self, args: &[String]) -> Result<(i32, String), String> {
            self.commands.push(args.to_vec());
            Ok((self.next_exit, self.next_output.clone()))
        }
    }

    #[test]
    fn refuses_disallowed_exe_before_invoking_schtasks() {
        let mut runner = MockRunner {
            commands: Vec::new(),
            next_exit: 0,
            next_output: String::new(),
        };
        let err = register_startup_task(&mut runner, r"C:\Windows\System32\cmd.exe", "S-1-5-21-1")
            .unwrap_err();
        assert!(err.contains("refused"));
        assert!(runner.commands.is_empty());
    }

    #[test]
    fn queries_and_deletes_idempotently() {
        let mut runner = MockRunner {
            commands: Vec::new(),
            next_exit: 1,
            next_output: "ERROR: The system cannot find the file specified.".to_owned(),
        };
        assert!(!is_startup_task_registered(&mut runner).expect("query missing"));
        unregister_startup_task(&mut runner).expect("delete missing is ok");
        assert_eq!(runner.commands.len(), 2);
        assert_eq!(runner.commands[0][0], "/Query");
        assert_eq!(runner.commands[1][0], "/Delete");
    }
}
