#![allow(unsafe_code)]

use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    thread::JoinHandle,
};

use portable_pty::{Child, ExitStatus, MasterPty};
use windows_sys::Win32::{
    Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
            QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
        },
        LibraryLoader::{
            GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32,
            SetDefaultDllDirectories,
        },
        Threading::WaitForSingleObject,
    },
};

use super::Io;

pub(crate) struct Platform(OwnedHandle);

impl Platform {
    pub(crate) fn configure() -> io::Result<()> {
        // SAFETY: no pointers are involved. Limit portable-pty's runtime DLL
        // lookup to System32, including when invoked in an untrusted project.
        if unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let kernel: Vec<_> = "kernel32.dll".encode_utf16().chain([0]).collect();
        // SAFETY: kernel and procedure name are NUL-terminated. GetModuleHandleW
        // borrows a process-lifetime system module. No returned pointer is called.
        let available = unsafe {
            let module = GetModuleHandleW(kernel.as_ptr());
            !module.is_null()
                && GetProcAddress(module, c"CreatePseudoConsole".as_ptr().cast()).is_some()
        };
        if !available {
            return Err(io::Error::other(
                "ConPTY requires Windows 10 version 1809 or later",
            ));
        }
        Ok(())
    }

    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: null arguments request an unnamed non-inheritable job.
        let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: CreateJobObjectW returned a fresh owned kernel handle.
        let job = unsafe { OwnedHandle::from_raw_handle(raw) };
        let mut limit = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limit.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: limit is initialized, sized for the selected class, and lives
        // through the call. job owns the handle.
        if unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const limit).cast(),
                size_of_val(&limit) as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(job))
    }

    pub(crate) fn streams(&self, master: &dyn MasterPty) -> io::Result<Io> {
        let reader = master.try_clone_reader().map_err(io::Error::other)?;
        let writer = master.take_writer().map_err(io::Error::other)?;
        Ok((reader, writer))
    }

    pub(crate) fn attach(&self, child: &dyn Child) -> io::Result<()> {
        let process = child
            .as_raw_handle()
            .ok_or_else(|| io::Error::other("PTY shell has no process handle"))?;
        // SAFETY: both handles are borrowed from live owners for this call.
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), process) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn try_wait(&self, child: &mut dyn Child) -> io::Result<Option<ExitStatus>> {
        let process = child
            .as_raw_handle()
            .ok_or_else(|| io::Error::other("PTY shell has no process handle"))?;
        // SAFETY: the process handle lives through the nonblocking wait.
        match unsafe { WaitForSingleObject(process, 0) } {
            WAIT_OBJECT_0 => child.wait().map(Some),
            WAIT_TIMEOUT => Ok(None),
            _ => Err(io::Error::last_os_error()),
        }
    }

    pub(crate) fn signal(
        &self,
        _master: &dyn MasterPty,
        _child: &mut dyn Child,
        force: bool,
    ) -> io::Result<()> {
        if force {
            // SAFETY: the handle refers to the per-session job owned here.
            if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub(crate) fn verify_tree(&self) -> &'static str {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(250);
        // SAFETY: the handle is a privately owned per-session job.
        let _ = unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) };
        loop {
            let mut accounting = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
            // SAFETY: accounting is a writable buffer of the correct size for
            // this information class and the job handle remains live.
            let success = unsafe {
                QueryInformationJobObject(
                    self.0.as_raw_handle(),
                    JobObjectBasicAccountingInformation,
                    (&raw mut accounting).cast(),
                    size_of_val(&accounting) as u32,
                    std::ptr::null_mut(),
                )
            };
            if success == 0 {
                break;
            }
            if accounting.ActiveProcesses == 0 {
                return "job_empty";
            }
            if std::time::Instant::now() >= until {
                break;
            }
            std::thread::park_timeout(std::time::Duration::from_millis(10));
        }
        "unverified"
    }

    pub(crate) fn drain_and_release(
        self,
        master: Box<dyn MasterPty + Send>,
        _reader: &JoinHandle<()>,
    ) {
        drop(self);
        // Older ConPTY implementations can block in ClosePseudoConsole until
        // the output pipe is drained. The reader stays alive through this drop.
        drop(master);
    }
}
