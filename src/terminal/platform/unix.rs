#![allow(unsafe_code)]

use std::{
    fs::File,
    io::{self, Read, Write},
    net::Shutdown,
    os::{fd::BorrowedFd, unix::net::UnixStream},
};

use portable_pty::{Child, ExitStatus, MasterPty};
use rustix::{
    event::{PollFd, PollFlags, poll},
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    io::{Errno, fcntl_dupfd_cloexec},
    process::{Pid, Signal, getsid, kill_process_group},
};

use super::Io;

pub(crate) struct Platform {
    wake: UnixStream,
    cancel: UnixStream,
}

impl Platform {
    pub(crate) fn configure() -> io::Result<()> {
        Ok(())
    }

    pub(crate) fn verify_tree(&self) -> &'static str {
        "best_effort"
    }

    pub(crate) fn new() -> io::Result<Self> {
        let (wake, cancel) = UnixStream::pair()?;
        Ok(Self { wake, cancel })
    }

    pub(crate) fn streams(&self, master: &dyn MasterPty) -> io::Result<Io> {
        let raw = master
            .as_raw_fd()
            .ok_or_else(|| io::Error::other("PTY has no descriptor"))?;
        // SAFETY: the reference to the owning master outlives this borrowed
        // descriptor. The two close-on-exec duplicates own their own lifetimes.
        let fd = unsafe { BorrowedFd::borrow_raw(raw) };
        let flags = fcntl_getfl(fd)?;
        fcntl_setfl(fd, flags | OFlags::NONBLOCK)?;
        let make_stream = || -> io::Result<Box<_>> {
            Ok(Box::new(Stream {
                file: fcntl_dupfd_cloexec(fd, 3)?.into(),
                cancel: self.cancel.try_clone()?,
            }))
        };
        Ok((make_stream()?, make_stream()?))
    }

    pub(crate) fn attach(&self, _child: &dyn Child) -> io::Result<()> {
        Ok(())
    }

    pub(crate) fn try_wait(&self, child: &mut dyn Child) -> io::Result<Option<ExitStatus>> {
        child.try_wait()
    }

    pub(crate) fn signal(
        &self,
        master: &dyn MasterPty,
        child: &mut dyn Child,
        force: bool,
    ) -> io::Result<()> {
        let Some(leader) = child
            .process_id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw)
        else {
            return Err(io::Error::other("PTY shell has no session leader"));
        };
        let signal = if force { Signal::KILL } else { Signal::HUP };
        // Shell leaders are signalled before reaping. Only signal a distinct
        // foreground group if we can establish that it belongs to this session.
        if let Some(group) = master.process_group_leader().and_then(Pid::from_raw)
            && group != leader
            && getsid(Some(group)).ok() == Some(leader)
        {
            match kill_process_group(group, signal) {
                Ok(()) | Err(Errno::SRCH) => {}
                Err(error) => tracing::warn!(%error, "could not signal PTY foreground group"),
            }
        }
        match kill_process_group(leader, signal) {
            Ok(()) | Err(Errno::SRCH) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn drain_and_release(
        &self,
        master: Box<dyn MasterPty + Send>,
        reader: &std::thread::JoinHandle<()>,
    ) {
        drop(master);
        // Give the reader a bounded opportunity to consume final output. A
        // detached process can retain the slave even after the shell exits.
        let until = std::time::Instant::now() + std::time::Duration::from_millis(120);
        while !reader.is_finished() && std::time::Instant::now() < until {
            std::thread::park_timeout(std::time::Duration::from_millis(10));
        }
        let _ = self.wake.shutdown(Shutdown::Both);
    }
}

struct Stream {
    file: File,
    cancel: UnixStream,
}

impl Stream {
    fn ready(&self, events: PollFlags) -> io::Result<()> {
        loop {
            let mut fds = [
                PollFd::new(&self.file, events),
                PollFd::new(&self.cancel, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Ok(_) if !fds[1].revents().is_empty() => {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                Ok(_) => return Ok(()),
                Err(Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            self.ready(PollFlags::IN)?;
            match self.file.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) if e.raw_os_error() == Some(Errno::IO.raw_os_error()) => return Ok(0),
                result => return result,
            }
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            self.ready(PollFlags::OUT)?;
            match self.file.write(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                result => return result,
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
