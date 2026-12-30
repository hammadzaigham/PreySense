//! Windows Task Scheduler (`schtasks.exe`) execution layer around
//! `crate::startup_task`, matching `PreySense.Frontend/Services/StartupTaskService.cs`:
//! - serialized under a process-wide mutex so repairs cannot race deletes
//! - invokes `%SystemRoot%\System32\schtasks.exe` with a 15-second timeout
//! - queries `/XML` and validates owner SID, enabled state, trigger, and command
//! - reconciles existing enabled tasks without creating or re-enabling disabled ones
//! - verifies post-`/Create` readback against durable logon policy

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use preysense_platform::windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use preysense_platform::windows::Win32::System::SystemInformation::GetSystemDirectoryW;
use preysense_platform::windows_core::Error as WinError;

use crate::startup_task::{
    TASK_NAME, build_logon_task_xml, is_allowed_startup_executable_path, is_enabled_task_xml,
    matches_task_xml, read_task_command,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const SCHTASKS_TIMEOUT: Duration = Duration::from_secs(15);

fn task_gate() -> &'static Mutex<()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(()))
}

fn schtasks_path() -> Result<PathBuf, String> {
    let mut buf = vec![0u16; 260];
    loop {
        // SAFETY: `buf` is writable and its element count is passed to Win32.
        let len = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
        if len == 0 {
            return Err("Could not locate the Windows system directory.".to_owned());
        }
        if len < buf.len() {
            return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len]))
                .join("schtasks.exe"));
        }
        buf.resize(len + 1, 0);
    }
}

/// Abstraction over `schtasks.exe` execution so unit tests stay isolated.
pub trait TaskSchedulerRunner {
    fn run(&mut self, args: &[String]) -> Result<(i32, String), String>;
}

/// Real Windows `schtasks.exe` runner with absolute System32 path, `CREATE_NO_WINDOW`,
/// cooperative cancellation, and a 15-second timeout.
#[derive(Debug, Default)]
pub struct SystemSchtasksRunner {
    cancel: Option<super::latest_background_worker::CancellationToken>,
}

impl SystemSchtasksRunner {
    pub fn with_cancel(cancel: super::latest_background_worker::CancellationToken) -> Self {
        Self {
            cancel: Some(cancel),
        }
    }
}

impl TaskSchedulerRunner for SystemSchtasksRunner {
    fn run(&mut self, args: &[String]) -> Result<(i32, String), String> {
        if args
            .first()
            .is_some_and(|verb| {
                verb.eq_ignore_ascii_case("/Create")
                    || verb.eq_ignore_ascii_case("/Delete")
                    || verb.eq_ignore_ascii_case("/Change")
            })
        {
            let host_exe = std::env::current_exe()
                .map_err(|e| format!("Failed to resolve host executable path: {e}"))?;
            if !is_allowed_startup_executable_path(&host_exe.to_string_lossy(), Path::exists) {
                return Err(
                    "Refusing to modify live startup task from disallowed host process."
                        .to_owned(),
                );
            }
        }
        let exe = schtasks_path()?;
        let mut child = Command::new(exe)
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed to invoke schtasks.exe: {e}"))?;
        let mut stdout_pipe = child.stdout.take();
        let mut stderr_pipe = child.stderr.take();
        let out_thread = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = stdout_pipe.take() {
                let _ = r.read_to_end(&mut buf);
            }
            buf
        });
        let err_thread = thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(mut r) = stderr_pipe.take() {
                let _ = r.read_to_end(&mut buf);
            }
            buf
        });
        let deadline = Instant::now() + SCHTASKS_TIMEOUT;
        let status = loop {
            if self.cancel.as_ref().is_some_and(|c| c.is_cancelled()) {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_thread.join();
                let _ = err_thread.join();
                return Err("Startup task operation cancelled.".to_owned());
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    return Err("Startup task operation timed out.".to_owned());
                }
                Ok(None) => thread::sleep(Duration::from_millis(15)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    return Err(format!("Failed waiting for schtasks.exe: {e}"));
                }
            }
        };
        let stdout = out_thread.join().unwrap_or_default();
        let stderr = err_thread.join().unwrap_or_default();
        let out_text = String::from_utf8_lossy(&stdout).into_owned();
        let err_text = String::from_utf8_lossy(&stderr).into_owned();
        let combined = if out_text.trim().is_empty() {
            err_text
        } else if err_text.trim().is_empty() || status.success() {
            out_text
        } else {
            format!("{out_text}\n{err_text}")
        };
        Ok((status.code().unwrap_or(-1), combined))
    }
}

fn localized_win32_error_phrase(code: preysense_platform::windows::Win32::Foundation::WIN32_ERROR) -> String {
    WinError::from_hresult(code.to_hresult())
        .message()
        .trim()
        .trim_end_matches(['.', '。'])
        .to_lowercase()
}

fn contains_error_code_token(lower: &str, code: &str) -> bool {
    for prefix in ["error ", "error: ", "code ", "code: "] {
        let needle = format!("{prefix}{code}");
        let mut start = 0;
        while let Some(offset) = lower[start..].find(&needle) {
            let after = start + offset + needle.len();
            let next_is_digit = lower.as_bytes().get(after).is_some_and(u8::is_ascii_digit);
            if !next_is_digit {
                return true;
            }
            start = after;
        }
    }
    false
}

fn is_task_missing_output(output: &str) -> bool {
    let lower = output.to_lowercase();
    if lower.contains("cannot find")
        || lower.contains("does not exist")
        || lower.contains("0x80070002")
        || lower.contains("0x80070003")
        || lower.contains("error_file_not_found")
        || lower.contains("error_path_not_found")
        || contains_error_code_token(&lower, "2")
        || contains_error_code_token(&lower, "3")
    {
        return true;
    }
    static LOCALIZED_MISSING: OnceLock<Vec<String>> = OnceLock::new();
    let phrases = LOCALIZED_MISSING.get_or_init(|| {
        [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND]
            .into_iter()
            .map(localized_win32_error_phrase)
            .filter(|s| !s.is_empty())
            .collect()
    });
    phrases.iter().any(|phrase| lower.contains(phrase.as_str()))
}

/// Queries the `\PreySense` task XML, returning `Ok(None)` when absent.
pub fn query_startup_task_xml<R: TaskSchedulerRunner>(
    runner: &mut R,
) -> Result<Option<String>, String> {
    let args = vec![
        "/Query".to_owned(),
        "/TN".to_owned(),
        TASK_NAME.to_owned(),
        "/XML".to_owned(),
    ];
    let (code, output) = runner.run(&args)?;
    if code == 0 {
        return Ok(Some(output));
    }
    if is_task_missing_output(&output) {
        return Ok(None);
    }
    Err(format!("schtasks /Query failed (exit {code}): {output}"))
}

fn can_launch_xml(
    xml: &str,
    user_sid: &str,
    exists_fn: &impl Fn(&Path) -> bool,
    user_matches: &impl Fn(&str, &str) -> bool,
) -> bool {
    is_enabled_task_xml(xml, user_sid, user_matches)
        && read_task_command(xml).is_some_and(|cmd| exists_fn(Path::new(&cmd)))
}

/// Queries whether the `\PreySense` logon task exists, is enabled for `user_sid`,
/// has an enabled matching logon trigger, and points to an existing executable.
pub fn is_startup_task_registered_for_user<R: TaskSchedulerRunner>(
    runner: &mut R,
    user_sid: &str,
    exists_fn: impl Fn(&Path) -> bool,
    user_matches: impl Fn(&str, &str) -> bool,
) -> Result<bool, String> {
    let _guard = task_gate().lock().unwrap_or_else(|e| e.into_inner());
    let Some(xml) = query_startup_task_xml(runner)? else {
        return Ok(false);
    };
    Ok(can_launch_xml(&xml, user_sid, &exists_fn, &user_matches))
}

/// Reconciles an existing enabled `\PreySense` task without creating a missing
/// task or re-enabling a task/trigger disabled by its owner.
pub fn reconcile_startup_task<R: TaskSchedulerRunner>(
    runner: &mut R,
    exe_path: &str,
    user_sid: &str,
    exists_fn: impl Fn(&Path) -> bool,
    user_matches: impl Fn(&str, &str) -> bool,
) -> Result<bool, String> {
    let _guard = task_gate().lock().unwrap_or_else(|e| e.into_inner());
    let Some(xml) = query_startup_task_xml(runner)? else {
        return Ok(false);
    };
    if !is_enabled_task_xml(&xml, user_sid, &user_matches) {
        return Ok(false);
    }
    if !exe_path.trim().is_empty()
        && !user_sid.trim().is_empty()
        && !matches_task_xml(&xml, exe_path, user_sid, &user_matches)
    {
        if !is_allowed_startup_executable_path(exe_path, &exists_fn) {
            return Err(
                "Refusing to reconcile startup task to disallowed executable.".to_owned(),
            );
        }
        register_startup_task_locked(runner, exe_path, user_sid, &exists_fn, &user_matches)?;
        return Ok(true);
    }
    Ok(can_launch_xml(&xml, user_sid, &exists_fn, &user_matches))
}

fn register_startup_task_locked<R: TaskSchedulerRunner>(
    runner: &mut R,
    exe_path: &str,
    user_sid: &str,
    exists_fn: &impl Fn(&Path) -> bool,
    user_matches: &impl Fn(&str, &str) -> bool,
) -> Result<(), String> {
    if !is_allowed_startup_executable_path(exe_path, exists_fn) {
        return Err(
            "Startup task registration refused: executable must be an existing PreySense.exe."
                .to_owned(),
        );
    }
    if user_sid.trim().is_empty() {
        return Err("Startup task registration refused: missing user SID.".to_owned());
    }
    let xml = build_logon_task_xml(exe_path, user_sid);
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
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_xml)
            .map_err(|e| format!("Failed to create temporary task XML: {e}"))?;
        file.write_all(&utf16_bytes)
            .and_then(|()| file.flush())
            .map_err(|e| {
                let _ = std::fs::remove_file(&temp_xml);
                format!("Failed to write temporary task XML: {e}")
            })?;
    }

    let args = vec![
        "/Create".to_owned(),
        "/F".to_owned(),
        "/TN".to_owned(),
        TASK_NAME.to_owned(),
        "/XML".to_owned(),
        temp_xml.to_string_lossy().into_owned(),
    ];
    let result = runner.run(&args);
    let _ = std::fs::remove_file(&temp_xml);

    let (code, output) = result?;
    if code != 0 {
        return Err(format!("schtasks /Create failed (exit {code}): {output}"));
    }
    let Some(saved) = query_startup_task_xml(runner)? else {
        return Err("Startup task was created but could not be queried back.".to_owned());
    };
    if !matches_task_xml(&saved, exe_path, user_sid, user_matches) {
        return Err(
            "Startup task was created but readback did not match the required logon policy."
                .to_owned(),
        );
    }
    Ok(())
}

/// Creates or replaces the `\PreySense` logon task after verifying `exe_path`
/// and confirming post-creation readback matches durable policy.
pub fn register_startup_task_verified<R: TaskSchedulerRunner>(
    runner: &mut R,
    exe_path: &str,
    user_sid: &str,
    exists_fn: impl Fn(&Path) -> bool,
    user_matches: impl Fn(&str, &str) -> bool,
) -> Result<(), String> {
    let _guard = task_gate().lock().unwrap_or_else(|e| e.into_inner());
    register_startup_task_locked(runner, exe_path, user_sid, &exists_fn, &user_matches)
}

/// Deletes the `\PreySense` logon task cleanly (idempotent if already absent).
pub fn unregister_startup_task<R: TaskSchedulerRunner>(runner: &mut R) -> Result<(), String> {
    let _guard = task_gate().lock().unwrap_or_else(|e| e.into_inner());
    let args = vec![
        "/Delete".to_owned(),
        "/F".to_owned(),
        "/TN".to_owned(),
        TASK_NAME.to_owned(),
    ];
    let (code, output) = runner.run(&args)?;
    if code == 0 || is_task_missing_output(&output) {
        return Ok(());
    }
    Err(format!("schtasks /Delete failed (exit {code}): {output}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct MockRunner {
        commands: Vec<Vec<String>>,
        responses: VecDeque<(i32, String)>,
    }

    impl TaskSchedulerRunner for MockRunner {
        fn run(&mut self, args: &[String]) -> Result<(i32, String), String> {
            self.commands.push(args.to_vec());
            Ok(self.responses.pop_front().unwrap_or((0, String::new())))
        }
    }

    fn exact_user(actual: &str, expected: &str) -> bool {
        actual.eq_ignore_ascii_case(expected)
    }

    #[test]
    fn refuses_disallowed_exe_before_invoking_schtasks() {
        let mut runner = MockRunner {
            commands: Vec::new(),
            responses: VecDeque::new(),
        };
        let err = register_startup_task_verified(
            &mut runner,
            r"C:\Windows\System32\cmd.exe",
            "S-1-5-21-1",
            |_| true,
            exact_user,
        )
        .unwrap_err();
        assert!(err.contains("refused"));
        assert!(runner.commands.is_empty());
    }

    #[test]
    fn queries_missing_and_deletes_idempotently() {
        let missing = "ERROR: The system cannot find the file specified.".to_owned();
        let mut runner = MockRunner {
            commands: Vec::new(),
            responses: VecDeque::from([(1, missing.clone()), (1, missing)]),
        };
        assert!(
            !is_startup_task_registered_for_user(&mut runner, "S-1-5-21-1", |_| true, exact_user)
                .expect("query missing")
        );
        unregister_startup_task(&mut runner).expect("delete missing is ok");
        assert_eq!(runner.commands.len(), 2);
        assert_eq!(runner.commands[0][0], "/Query");
        assert!(runner.commands[0].iter().any(|a| a == "/XML"));
        assert_eq!(runner.commands[1][0], "/Delete");
    }

    #[test]
    fn query_distinguishes_access_denied_from_missing() {
        let mut runner = MockRunner {
            commands: Vec::new(),
            responses: VecDeque::from([(1, "ERROR: Access is denied.".to_owned())]),
        };
        assert!(
            is_startup_task_registered_for_user(&mut runner, "S-1-5-21-1", |_| true, exact_user)
                .is_err()
        );
    }

    #[test]
    fn reconcile_never_creates_missing_or_reenables_disabled_and_repairs_moved_exe() {
        let sid = "S-1-5-21-1000";
        let old_exe = r"D:\Old\PreySense.exe";
        let new_exe = r"D:\New\PreySense.exe";
        let disabled_xml = build_logon_task_xml(old_exe, sid)
            .replace("<Enabled>true</Enabled>", "<Enabled>false</Enabled>");
        let mut runner = MockRunner {
            commands: Vec::new(),
            responses: VecDeque::from([(0, disabled_xml)]),
        };
        assert!(
            !reconcile_startup_task(&mut runner, new_exe, sid, |_| true, exact_user)
                .expect("disabled stays disabled")
        );
        assert_eq!(runner.commands.len(), 1);

        let old_xml = build_logon_task_xml(old_exe, sid);
        let new_xml = build_logon_task_xml(new_exe, sid);
        let mut runner = MockRunner {
            commands: Vec::new(),
            responses: VecDeque::from([(0, old_xml), (0, String::new()), (0, new_xml)]),
        };
        assert!(
            reconcile_startup_task(&mut runner, new_exe, sid, |_| true, exact_user)
                .expect("moved exe repairs")
        );
        assert_eq!(
            runner.commands.iter().map(|c| c[0].as_str()).collect::<Vec<_>>(),
            vec!["/Query", "/Create", "/Query"]
        );
    }

    #[test]
    fn register_rejects_mismatched_readback_policy() {
        let sid = "S-1-5-21-1000";
        let exe = r"D:\Apps\PreySense.exe";
        let bad_xml = build_logon_task_xml(exe, sid)
            .replace("<RunLevel>HighestAvailable</RunLevel>", "<RunLevel>LeastPrivilege</RunLevel>");
        let mut runner = MockRunner {
            commands: Vec::new(),
            responses: VecDeque::from([(0, String::new()), (0, bad_xml)]),
        };
        let err = register_startup_task_verified(&mut runner, exe, sid, |_| true, exact_user)
            .unwrap_err();
        assert!(err.contains("readback"));
    }

    #[test]
    fn disabled_trigger_or_missing_command_reports_disabled() {
        let sid = "S-1-5-21-1000";
        let exe = r"D:\Apps\PreySense.exe";
        let trig_disabled = build_logon_task_xml(exe, sid).replace(
            "<LogonTrigger>\n      <Enabled>true</Enabled>",
            "<LogonTrigger>\n      <Enabled>false</Enabled>",
        );
        let mut runner = MockRunner {
            commands: Vec::new(),
            responses: VecDeque::from([(0, trig_disabled)]),
        };
        assert!(
            !is_startup_task_registered_for_user(&mut runner, sid, |_| true, exact_user)
                .expect("disabled trigger")
        );
        let valid_xml = build_logon_task_xml(exe, sid);
        let mut runner = MockRunner {
            commands: Vec::new(),
            responses: VecDeque::from([(0, valid_xml)]),
        };
        assert!(
            !is_startup_task_registered_for_user(&mut runner, sid, |_| false, exact_user)
                .expect("missing exe")
        );
    }

    #[test]
    fn task_missing_detection_handles_codes_and_localized_os_messages() {
        assert!(is_task_missing_output("ERROR: 0x80070002"));
        assert!(is_task_missing_output("ERROR: 0x80070003"));
        assert!(is_task_missing_output("ERROR: 2 - localized text"));
        assert!(is_task_missing_output("ERROR: ERROR_FILE_NOT_FOUND"));
        let localized = localized_win32_error_phrase(ERROR_FILE_NOT_FOUND);
        if !localized.is_empty() {
            assert!(is_task_missing_output(&format!("ERROR: {localized}.")));
        }
        assert!(!is_task_missing_output("ERROR: Access is denied."));
        assert!(!is_task_missing_output("ERROR: 0x80070005"));
        assert!(!is_task_missing_output("ERROR: 20"));
        assert!(!is_task_missing_output("ERROR: 2147942405"));
    }
}
