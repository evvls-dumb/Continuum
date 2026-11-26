#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(super) use unix::Platform;
#[cfg(windows)]
pub(super) use windows::Platform;

use std::io::{Read, Write};

pub(super) type Io = (Box<dyn Read + Send>, Box<dyn Write + Send>);
