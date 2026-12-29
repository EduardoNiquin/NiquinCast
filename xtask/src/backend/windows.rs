//! Windows: a tree of programs is a job object.

use std::ffi::c_void;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::{Child, Command};
use std::ptr;

use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};

/// A program and everything it starts, which ends when this is dropped.
#[derive(Debug)]
pub(crate) struct Tree {
    root: Child,
    /// Everything in the job ends when its last handle is closed, which the
    /// system does too if this program is ended itself.
    _job: OwnedHandle,
}

impl Tree {
    /// Starts `command`.
    pub(crate) fn start(command: &mut Command) -> io::Result<Self> {
        let job = job()?;
        let mut root = command.spawn()?;
        // What the program started before this line would not be in the job.
        // Cargo has its manifests to read first.
        if let Err(error) = assign(&job, &root) {
            let _ = root.kill();
            return Err(error);
        }
        Ok(Self { root, _job: job })
    }

    /// The program that was started.
    pub(crate) fn root(&mut self) -> &mut Child {
        &mut self.root
    }
}

/// A job whose programs end when it is closed.
#[allow(unsafe_code, reason = "jobs are made by calls into the system")]
fn job() -> io::Result<OwnedHandle> {
    // SAFETY: both pointers may be null: default security, and no name.
    let job = unsafe { CreateJobObjectW(ptr::null(), ptr::null()) };
    if job.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the handle was just made, is valid, and has no other owner.
    let job = unsafe { OwnedHandle::from_raw_handle(job) };

    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    let size = u32::try_from(size_of_val(&limits)).expect("the structure is small");
    // SAFETY: the handle is that of a job, and the pointer leads to a
    // structure of the class and the size that are named, which outlives
    // the call.
    let set = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            ptr::from_ref(&limits).cast::<c_void>(),
            size,
        )
    };
    if set == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(job)
}

/// Puts `program`, and what it starts from now on, into `job`.
#[allow(
    unsafe_code,
    reason = "a job is given its programs by a call into the system"
)]
fn assign(job: &OwnedHandle, program: &Child) -> io::Result<()> {
    // SAFETY: both handles are valid for as long as they are borrowed.
    let assigned =
        unsafe { AssignProcessToJobObject(job.as_raw_handle(), program.as_raw_handle()) };
    if assigned == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
