//! Win32 Job Object wrapper: worker processes die with the tray process.
//!
//! `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` makes the OS terminate every process
//! assigned to the job as soon as the last handle to the job is closed, which
//! happens when the tray process exits for any reason (including crashes).

use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

pub struct JobObject(HANDLE);

impl JobObject {
    pub fn new() -> Option<Self> {
        // SAFETY: null attributes and name create an anonymous job object.
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return None;
        }
        let job = Self(handle);
        // SAFETY: the structure is plain C data; zero-initialization is valid.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: info lives for the call and the size matches its type.
        let ok = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                std::ptr::addr_of!(info).cast::<c_void>(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if ok == 0 {
            return None;
        }
        Some(job)
    }

    pub fn assign(&self, child: &Child) -> bool {
        // SAFETY: both handles are valid; Child's handle has the access rights
        // AssignProcessToJobObject needs.
        unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle() as HANDLE) != 0 }
    }
}

impl Drop for JobObject {
    fn drop(&mut self) {
        // Closing the last handle with KILL_ON_JOB_CLOSE terminates any worker
        // still attached to the job.
        // SAFETY: self.0 is a handle returned by CreateJobObjectW.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

/// Self-test for the hidden `--job-selftest` command: spawns a sleeping copy
/// of this executable, assigns it to a kill-on-close job, drops the job and
/// verifies that the child was terminated by the OS.
pub fn selftest() -> bool {
    let Some(job) = JobObject::new() else {
        return false;
    };
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut command = Command::new(exe);
    command
        .args(["--sleep", "30000"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    if !job.assign(&child) {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    }
    // Let the child settle, then make sure it is still running before the kill.
    std::thread::sleep(Duration::from_millis(80));
    match child.try_wait() {
        Ok(None) => {}
        _ => {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
    }
    drop(job);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return false,
        }
    }
}
