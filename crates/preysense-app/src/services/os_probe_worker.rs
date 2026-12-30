//! Per-surface OS work. Each new request replaces the response channel, so an
//! older completion cannot paint a reopened window or undo a later edit.
use super::latest_background_worker::{CancellationToken, LatestBackgroundWorker};
use super::startup_service::{
    SystemSchtasksRunner, is_startup_task_registered_for_user, reconcile_startup_task,
    register_startup_task_verified, unregister_startup_task,
};
use preysense_driver::epo::{
    IntelDttServiceController, IntelEpoOverrideService, IntelEpoOverrideStatus,
    WindowsIntelDttServiceController,
};
use preysense_platform::windows::Win32::Foundation::{CloseHandle, HANDLE};
use preysense_platform::windows::Win32::Security::{
    GetSidIdentifierAuthority, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
    LookupAccountNameW, PSID, SID_NAME_USE, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use preysense_platform::windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use preysense_platform::windows_core::{HSTRING, PCWSTR};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

type Request = Box<dyn FnOnce(&CancellationToken) + Send>;

#[derive(Debug)]
pub struct OsQuery<T> {
    worker: LatestBackgroundWorker<Request>,
    reply: Option<Receiver<T>>,
}
impl<T: Send + 'static> Default for OsQuery<T> {
    fn default() -> Self {
        Self {
            worker: LatestBackgroundWorker::with_cancel(
                |run: Request, cancel| run(cancel),
                |_, next| next,
            ),
            reply: None,
        }
    }
}
impl<T: Send + 'static> OsQuery<T> {
    pub fn pending(&self) -> bool {
        self.reply.is_some()
    }

    pub fn request(&mut self, hwnd: isize, f: impl FnOnce() -> T + Send + 'static) {
        self.request_cancellable(hwnd, move |_cancel| f());
    }

    pub fn request_cancellable(
        &mut self,
        hwnd: isize,
        f: impl FnOnce(&CancellationToken) -> T + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        self.reply = Some(rx);
        self.worker.submit(Box::new(move |cancel| {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(cancel)));
            if let Ok(value) = result {
                let _ = tx.send(value);
            }
            drop(tx);
            crate::tray_host::post_tray_wake(hwnd);
        }));
    }

    pub fn take(&mut self) -> Option<T> {
        let result = self.reply.as_ref()?.try_recv();
        if matches!(result, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        self.reply = None;
        result.ok()
    }

    pub fn invalidate(&mut self) {
        self.reply = None;
    }

    pub fn finish(&self) {
        self.worker.stop_and_join(true);
    }

    pub fn finish_no_drain(&self) {
        self.worker.stop_and_join(false);
    }
}

fn format_sid(psid: PSID) -> Option<String> {
    if psid.is_invalid() {
        return None;
    }
    // SAFETY: Caller passes a valid Win32 SID buffer that outlives this call.
    unsafe {
        let auth = GetSidIdentifierAuthority(psid).as_ref()?;
        let count = *GetSidSubAuthorityCount(psid).as_ref()? as u32;
        let auth_val = u64::from(auth.Value[0]) << 40
            | u64::from(auth.Value[1]) << 32
            | u64::from(auth.Value[2]) << 24
            | u64::from(auth.Value[3]) << 16
            | u64::from(auth.Value[4]) << 8
            | u64::from(auth.Value[5]);
        let mut s = format!("S-1-{auth_val}");
        for i in 0..count {
            let sub = *GetSidSubAuthority(psid, i).as_ref()?;
            s.push('-');
            s.push_str(&sub.to_string());
        }
        Some(s)
    }
}

fn current_user_sid() -> Result<String, String> {
    let mut raw_token = HANDLE::default();
    // SAFETY: Queries the current process token with read-only `TOKEN_QUERY`.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) }
        .map_err(|e| format!("OpenProcessToken failed: {e}"))?;
    let mut needed = 0u32;
    // SAFETY: Probes required buffer size for `TokenUser`.
    let _ = unsafe { GetTokenInformation(raw_token, TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        // SAFETY: Always close the opened process token.
        let _ = unsafe { CloseHandle(raw_token) };
        return Err("GetTokenInformation(TokenUser) returned zero length.".to_owned());
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `buf` is 8-byte aligned and sized to hold at least `needed` bytes.
    let ok = unsafe {
        GetTokenInformation(
            raw_token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            (buf.len() * 8) as u32,
            &mut needed,
        )
    };
    // SAFETY: Always close the opened process token.
    let _ = unsafe { CloseHandle(raw_token) };
    ok.map_err(|e| format!("GetTokenInformation(TokenUser) failed: {e}"))?;
    // SAFETY: `buf` is 8-byte aligned and holds the initialized `TOKEN_USER` struct.
    let token_user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
    format_sid(token_user.User.Sid)
        .ok_or_else(|| "Failed to format current user SID.".to_owned())
}

fn account_name_to_sid(name: &str) -> Option<String> {
    let wide = HSTRING::from(name);
    let mut sid_len = 0u32;
    let mut dom_len = 0u32;
    let mut use_kind = SID_NAME_USE::default();
    // SAFETY: Size probe for `LookupAccountNameW`.
    let _ = unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            &wide,
            None,
            &mut sid_len,
            None,
            &mut dom_len,
            &mut use_kind,
        )
    };
    if sid_len == 0 {
        return None;
    }
    let mut sid_buf = vec![0u64; (sid_len as usize).div_ceil(8)];
    let mut dom_buf = vec![0u16; dom_len.max(1) as usize];
    // SAFETY: Both buffers match the probed lengths for `LookupAccountNameW`.
    unsafe {
        LookupAccountNameW(
            PCWSTR::null(),
            &wide,
            Some(PSID(sid_buf.as_mut_ptr().cast())),
            &mut sid_len,
            Some(preysense_platform::windows_core::PWSTR(dom_buf.as_mut_ptr())),
            &mut dom_len,
            &mut use_kind,
        )
    }
    .ok()?;
    format_sid(PSID(sid_buf.as_mut_ptr().cast()))
}

fn user_id_matches_sid(actual: &str, expected_sid: &str) -> bool {
    let actual = actual.trim();
    let expected_sid = expected_sid.trim();
    if actual.eq_ignore_ascii_case(expected_sid) {
        return true;
    }
    if actual.starts_with("S-") || actual.starts_with("s-") {
        return false;
    }
    account_name_to_sid(actual).is_some_and(|sid| sid.eq_ignore_ascii_case(expected_sid))
}

/// Queries, reconciles, or toggles the `\PreySense` logon task using the
/// process token's Windows SID (never `%USERNAME%`), aborting promptly if `cancel` fires.
pub fn startup_task_cancellable(
    change: Option<bool>,
    cancel: &CancellationToken,
) -> Result<bool, String> {
    let mut runner = SystemSchtasksRunner::with_cancel(cancel.clone());
    startup_task_with_runner(&mut runner, change)
}

#[cfg(test)]
pub fn startup_task(change: Option<bool>) -> Result<bool, String> {
    let mut runner = SystemSchtasksRunner::default();
    startup_task_with_runner(&mut runner, change)
}

fn startup_task_with_runner(
    runner: &mut SystemSchtasksRunner,
    change: Option<bool>,
) -> Result<bool, String> {
    let user_sid = current_user_sid()?;
    match change {
        Some(true) => {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            register_startup_task_verified(
                runner,
                &exe.to_string_lossy(),
                &user_sid,
                Path::exists,
                user_id_matches_sid,
            )?;
            Ok(true)
        }
        Some(false) => {
            unregister_startup_task(runner)?;
            Ok(false)
        }
        None => {
            let exe = std::env::current_exe()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !exe.is_empty() {
                reconcile_startup_task(
                    runner,
                    &exe,
                    &user_sid,
                    Path::exists,
                    user_id_matches_sid,
                )
            } else {
                is_startup_task_registered_for_user(
                    runner,
                    &user_sid,
                    Path::exists,
                    user_id_matches_sid,
                )
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct EpoProbe {
    pub status: IntelEpoOverrideStatus,
    pub installed: bool,
    pub running: bool,
    pub header_ok: bool,
    pub header_invalid: bool,
}
impl EpoProbe {
    pub fn read(service: IntelEpoOverrideService, path: Option<PathBuf>) -> Self {
        let exists = path.as_ref().is_some_and(|p| p.is_file());
        let dtt = WindowsIntelDttServiceController;
        let header_ok = path.as_deref().is_some_and(|path| {
            preysense_core::hardware_runtime::ProductionHardwareBackend::verify_epo_file(path)
                == Ok(true)
        });
        Self {
            installed: exists || dtt.is_any_service_installed(),
            running: service.is_epo_stack_running(),
            header_ok,
            header_invalid: exists && !header_ok,
            status: service.get_status(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_results_are_discarded_and_latest_request_wins() {
        let mut query = OsQuery::default();
        query.request(0, || 1);
        query.request(0, || 2);
        query.finish();
        assert_eq!(query.take(), Some(2));
        assert!(!query.pending());
        assert_eq!(query.take(), None);
    }

    #[test]
    fn invalidation_drops_the_capture() {
        let mut query = OsQuery::default();
        query.request(0, || 1);
        query.invalidate();
        query.finish();
        assert_eq!(query.take(), None);
    }

    #[test]
    fn finish_no_drain_signals_cancellation_token() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let saw_cancel = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&saw_cancel);
        let mut query = OsQuery::default();
        query.request_cancellable(0, move |cancel| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while !cancel.is_cancelled() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            flag.store(cancel.is_cancelled(), Ordering::Release);
        });
        std::thread::sleep(std::time::Duration::from_millis(15));
        query.finish_no_drain();
        assert!(saw_cancel.load(Ordering::Acquire));
    }
}
