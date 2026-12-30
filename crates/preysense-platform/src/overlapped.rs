//! Single-flight overlapped I/O. Cancellation is only a request: the kernel
//! may continue touching OVERLAPPED and both buffers after the caller times out.

use std::ffi::c_void;
use std::ptr::NonNull;

use windows::Win32::Foundation::{ERROR_IO_PENDING, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Storage::FileSystem::{ReadFile, WriteFile};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CloseThreadpoolWait, CreateEventW, CreateThreadpoolWait, PTP_CALLBACK_INSTANCE, PTP_WAIT,
    ResetEvent, SetThreadpoolWait, WaitForSingleObject,
};

use crate::win32::{OwnedHandle, PlatformError, win32_error_code};

const IO_TIMEOUT_MS: u32 = 5_000;

struct Request {
    overlapped: OVERLAPPED,
    input: Vec<u8>,
    output: Vec<u8>,
    _event: OwnedHandle,
    #[cfg(test)]
    lifetime: Option<std::sync::mpsc::Sender<()>>,
}

/// Owns one reusable request. While pending only the kernel accesses its storage.
#[derive(Debug)]
pub struct OverlappedDevice {
    file: OwnedHandle,
    event: HANDLE,
    request: NonNull<Request>,
    cleanup: PTP_WAIT,
    pending: bool,
}

// SAFETY: Unique ownership transfers with the device. Only &mut self can
// submit I/O, and the cleanup callback is armed exclusively during Drop.
unsafe impl Send for OverlappedDevice {}

impl OverlappedDevice {
    /// The file must have been opened with FILE_FLAG_OVERLAPPED.
    pub fn new(file: OwnedHandle) -> Result<Self, PlatformError> {
        // SAFETY: Unnamed, initially unsignaled manual-reset event.
        let event = unsafe { CreateEventW(None, true, false, None) }
            .map_err(|_| PlatformError::last_os("CreateEventW"))?;
        let owner = OwnedHandle::new(event)
            .ok_or_else(|| PlatformError::Unavailable("Invalid I/O event".into()))?;
        let request = NonNull::from(Box::leak(Box::new(Request {
            overlapped: OVERLAPPED::default(),
            input: Vec::new(),
            output: Vec::new(),
            _event: owner,
            #[cfg(test)]
            lifetime: None,
        })));
        // SAFETY: Preallocate an unarmed wait so even a failed allocation cannot
        // strand a pending request. The context is stable until reclaimed below.
        let cleanup =
            unsafe { CreateThreadpoolWait(Some(reclaim), Some(request.as_ptr().cast()), None) }
                .map_err(|_| {
                    let error = PlatformError::last_os("CreateThreadpoolWait");
                    // SAFETY: No wait was registered or I/O submitted.
                    unsafe { drop(Box::from_raw(request.as_ptr())) };
                    error
                })?;
        Ok(Self {
            file,
            event,
            request,
            cleanup,
            pending: false,
        })
    }

    pub(crate) fn read(&mut self, output: &mut [u8]) -> Result<u32, PlatformError> {
        self.transfer(None, &[], output)
    }

    pub(crate) fn write(&mut self, input: &[u8]) -> Result<u32, PlatformError> {
        self.transfer(None, input, &mut [])
    }

    pub fn ioctl(
        &mut self,
        code: u32,
        input: &[u8],
        output: &mut [u8],
    ) -> Result<u32, PlatformError> {
        self.transfer(Some(code), input, output)
    }

    fn transfer(
        &mut self,
        code: Option<u32>,
        input: &[u8],
        output: &mut [u8],
    ) -> Result<u32, PlatformError> {
        let size = |bytes: &[u8]| {
            u32::try_from(bytes.len())
                .map_err(|_| PlatformError::InvalidArgument("I/O buffer too large".into()))
        };
        let in_len = size(input)?;
        let out_len = size(output)?;
        if self.pending {
            // SAFETY: Event remains owned until the request is reclaimed. A late
            // completion can release the slot but cannot satisfy a new caller.
            if unsafe { WaitForSingleObject(self.event, 0) } != WAIT_OBJECT_0 {
                return Err(PlatformError::Unavailable(
                    "Previous I/O cancellation still pending".into(),
                ));
            }
            self.pending = false;
        }
        // SAFETY: No operation is pending, so the request and its event are exclusively ours.
        unsafe { ResetEvent(self.event) }.map_err(|_| PlatformError::last_os("ResetEvent"))?;
        // SAFETY: Stable allocation, unarmed cleanup, no kernel access until dispatch.
        let request = unsafe { self.request.as_mut() };
        request.input.clear();
        request.input.extend_from_slice(input);
        request.output.clear();
        // HID GET_FEATURE supplies the report ID in the first output byte.
        request.output.extend_from_slice(output);
        request.overlapped = OVERLAPPED {
            hEvent: self.event,
            ..Default::default()
        };
        let overlapped = &raw mut request.overlapped;
        let file = self.file.as_raw();
        // SAFETY: All submitted pointers reference request-owned storage that
        // cannot be moved, freed or reused until synchronous or event completion.
        let result = unsafe {
            match code {
                Some(code) => DeviceIoControl(
                    file,
                    code,
                    (in_len != 0).then(|| request.input.as_ptr().cast()),
                    in_len,
                    (out_len != 0).then(|| request.output.as_mut_ptr().cast()),
                    out_len,
                    None,
                    Some(overlapped),
                ),
                None if out_len != 0 => {
                    ReadFile(file, Some(&mut request.output), None, Some(overlapped))
                }
                None => WriteFile(file, Some(&request.input), None, Some(overlapped)),
            }
        };
        if let Err(error) = result {
            if error.code() != ERROR_IO_PENDING.to_hresult() {
                return Err(PlatformError::Win32 {
                    context: "I/O submission",
                    code: win32_error_code(&error),
                });
            }
            self.pending = true;
            // SAFETY: This event belongs to exactly one submitted operation.
            let wait = unsafe { WaitForSingleObject(self.event, IO_TIMEOUT_MS) };
            if wait != WAIT_OBJECT_0 {
                let error = if wait == WAIT_TIMEOUT {
                    PlatformError::Unavailable(
                        "Device I/O timed out; cancellation requested".into(),
                    )
                } else {
                    PlatformError::last_os("WaitForSingleObject(I/O)")
                };
                // SAFETY: Cancel only this request. Keep all storage even on ERROR_NOT_FOUND.
                let _ = unsafe { CancelIoEx(file, Some(overlapped)) };
                return Err(error);
            }
            self.pending = false;
        }
        let mut count = 0;
        // SAFETY: Completed inline or signaled. Never block again on result retrieval.
        unsafe { GetOverlappedResult(file, overlapped, &mut count, false) }.map_err(|e| {
            PlatformError::Win32 {
                context: "GetOverlappedResult",
                code: win32_error_code(&e),
            }
        })?;
        if count
            > if code.is_none() && out_len == 0 {
                in_len
            } else {
                out_len
            }
        {
            return Err(PlatformError::Unavailable(
                "Invalid I/O completion length".into(),
            ));
        }
        if out_len != 0 {
            output.copy_from_slice(&request.output);
        }
        Ok(count)
    }
}

impl Drop for OverlappedDevice {
    fn drop(&mut self) {
        // SAFETY: The wait is armed at most once. Transfer sole ownership to the
        // callback if the kernel could still be accessing the request. The file
        // handle closes normally, before any service teardown.
        unsafe {
            if self.pending {
                SetThreadpoolWait(self.cleanup, Some(self.event), None);
            } else {
                CloseThreadpoolWait(self.cleanup);
                drop(Box::from_raw(self.request.as_ptr()));
            }
        }
    }
}

unsafe extern "system" fn reclaim(
    _: PTP_CALLBACK_INSTANCE,
    context: *mut c_void,
    wait: PTP_WAIT,
    _: u32,
) {
    // SAFETY: One-shot wait, armed only in Drop. Completion releases the kernel's
    // references. CloseThreadpoolWait defers freeing the wait until callback exit.
    unsafe {
        CloseThreadpoolWait(wait);
        drop(Box::from_raw(context.cast::<Request>()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::IntoRawHandle;
    use std::sync::mpsc;
    use std::time::Duration;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED;
    use windows::Win32::System::Threading::SetEvent;

    fn test_device() -> OverlappedDevice {
        // A read-only ordinary file exercises the actual Win32 overlapped path.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OVERLAPPED.0)
            .open(std::env::current_exe().unwrap())
            .unwrap();
        OverlappedDevice::new(OwnedHandle::new(HANDLE(file.into_raw_handle())).unwrap()).unwrap()
    }

    #[test]
    fn cancelled_request_cannot_be_reused_until_late_completion() {
        let mut device = test_device();
        device.pending = true;
        let mut output = [0x55; 2];
        let error = device.read(&mut output).unwrap_err();
        assert!(error.to_string().contains("cancellation still pending"));
        assert_eq!(output, [0x55; 2]);
        // SAFETY: Simulate a late completion on our unsignaled manual-reset event.
        unsafe { SetEvent(device.event) }.unwrap();
        assert_eq!(device.read(&mut output).unwrap(), 2);
        assert_eq!(&output, b"MZ");
        assert!(!device.pending);
    }

    #[test]
    fn dropping_pending_device_defers_reclamation_until_completion() {
        let mut device = test_device();
        let (sender, receiver) = mpsc::channel();
        // SAFETY: No request has been submitted and the cleanup wait is unarmed.
        unsafe { device.request.as_mut() }.lifetime = Some(sender);
        let event = device.event;
        device.pending = true;
        drop(device);
        assert_eq!(receiver.try_recv(), Err(mpsc::TryRecvError::Empty));
        // SAFETY: The unsignaled event remains owned by the deferred request.
        unsafe { SetEvent(event) }.unwrap();
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(2)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
}
