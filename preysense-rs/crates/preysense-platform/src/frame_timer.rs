//! Per-loop, one-shot waits. No changes to the system timer resolution.
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::Instant;
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW, INFINITE,
    SetEvent, SetWaitableTimer, TIMER_ALL_ACCESS, WaitForMultipleObjects,
};

#[derive(Debug)]
pub struct FrameTimer(OwnedHandle);

impl FrameTimer {
    pub fn new() -> Option<Self> {
        // SAFETY: Unnamed, auto-reset timer with default security. The caller
        // retains the existing wait path on unsupported versions of Windows.
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                None,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .ok()?;
        // SAFETY: The successful call returns a newly owned kernel handle.
        Some(Self(unsafe { OwnedHandle::from_raw_handle(timer.0) }))
    }

    /// Borrowed handle for the owner's next wait only. Re-arming replaces any
    /// outstanding deadline, including a signal left by an interrupted wait.
    pub fn arm(&self, deadline: Instant) -> Option<HANDLE> {
        let delay = deadline.saturating_duration_since(Instant::now());
        let due = -(delay.as_nanos().div_ceil(100).clamp(1, i64::MAX as u128) as i64);
        let timer = HANDLE(self.0.as_raw_handle());
        // SAFETY: Relative, single fire, no callback and no machine wake from sleep.
        unsafe { SetWaitableTimer(timer, &due, 0, None, None, false) }.ok()?;
        Some(timer)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameWait {
    Due,
    Interrupted,
    Failed,
}

/// One consumer. An update sent between checking state and waiting stays latched.
#[derive(Debug)]
pub struct FrameWake(OwnedHandle);

impl FrameWake {
    pub fn new() -> Option<Self> {
        // SAFETY: Unnamed auto-reset event, initially unsignalled.
        let event = unsafe { CreateEventW(None, false, false, None) }.ok()?;
        // SAFETY: Take sole ownership of the returned handle.
        Some(Self(unsafe { OwnedHandle::from_raw_handle(event.0) }))
    }

    pub fn notify(&self) {
        // SAFETY: The owned event lives for the duration of this call.
        let _ = unsafe { SetEvent(HANDLE(self.0.as_raw_handle())) };
    }

    pub fn wait_until(&self, timer: &FrameTimer, deadline: Instant) -> FrameWait {
        let Some(handle) = timer.arm(deadline) else {
            return FrameWait::Failed;
        };
        let handles = [HANDLE(self.0.as_raw_handle()), handle];
        // SAFETY: Both owners outlive the wait. The event takes priority.
        let result = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if result == WAIT_OBJECT_0 {
            FrameWait::Interrupted
        } else if result.0 == WAIT_OBJECT_0.0 + 1 {
            FrameWait::Due
        } else {
            FrameWait::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn frame_wait_consumes_a_latched_interrupt_then_rearms() {
        let (Some(timer), Some(wake)) = (FrameTimer::new(), FrameWake::new()) else {
            return;
        };
        wake.notify();
        let far = Instant::now() + Duration::from_secs(2);
        assert_eq!(wake.wait_until(&timer, far), FrameWait::Interrupted);
        let due = Instant::now() + Duration::from_millis(5);
        assert_eq!(wake.wait_until(&timer, due), FrameWait::Due);
    }
}
