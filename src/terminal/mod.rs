mod command;
mod compact;
mod output;
mod platform;
mod session;
mod shell;

pub(crate) use output::{Format, ReadMode};
pub(crate) use session::{
    Closed, Create, Created, Executed, Id, Manager, Metadata, Query, SendInput, Settings, Snapshot,
};
pub(crate) use shell::Shell;

use serde::Serialize;
use thiserror::Error;

pub(crate) fn configure_platform() -> std::io::Result<()> {
    platform::Platform::configure()
}

#[derive(Debug, Error, Serialize)]
#[serde(tag = "code", content = "message", rename_all = "snake_case")]
pub(crate) enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("terminal ID was not found")]
    NotFound,
    #[error("terminal is not active")]
    Inactive,
    #[error("session or aggregate memory limit reached")]
    Capacity,
    #[error("the terminal is busy; use input or control for the foreground application")]
    Busy,
    #[error(
        "shell readiness is unknown; confirm the shell is idle before using assume_shell_ready"
    )]
    Unknown,
    #[error("write outcome is uncertain; inspect the terminal before sending anything again")]
    Uncertain,
    #[error("{0}")]
    Backend(String),
}
