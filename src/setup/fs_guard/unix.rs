use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path},
};

use rustix::fs::{self, AtFlags, Mode, OFlags};
use uuid::Uuid;

const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const LEAF: OFlags = OFlags::NOFOLLOW
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);
const PRIVATE_FILE: Mode = Mode::RUSR.union(Mode::WUSR);
const PRIVATE_DIR: Mode = PRIVATE_FILE.union(Mode::XUSR);

pub(in crate::setup) struct Directory(File);

impl Directory {
    pub(in crate::setup) fn open(path: &Path, create: bool) -> io::Result<Self> {
        if !path.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected an absolute directory path",
            ));
        }
        let mut dir = fs::open("/", DIRECTORY, Mode::empty())?;
        for component in path.components() {
            match component {
                Component::RootDir => {}
                Component::Normal(name) => {
                    dir = match fs::openat(&dir, name, DIRECTORY, Mode::empty()) {
                        Err(error) if error == rustix::io::Errno::NOENT && create => {
                            match fs::mkdirat(&dir, name, PRIVATE_DIR) {
                                Ok(()) | Err(rustix::io::Errno::EXIST) => {}
                                Err(error) => return Err(error.into()),
                            }
                            fs::openat(&dir, name, DIRECTORY, Mode::empty())?
                        }
                        result => result?,
                    };
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "ambiguous directory path",
                    ));
                }
            }
        }
        Ok(Self(dir.into()))
    }

    pub(in crate::setup) fn same_as(&self, other: &Self) -> io::Result<bool> {
        let left = self.0.metadata()?;
        let right = other.0.metadata()?;
        Ok(left.dev() == right.dev() && left.ino() == right.ino())
    }

    pub(in crate::setup) fn open_file(&self, name: &OsStr) -> io::Result<File> {
        let file: File = fs::openat(&self.0, name, LEAF | OFlags::RDONLY, Mode::empty())?.into();
        regular(file)
    }

    pub(in crate::setup) fn open_lock(&self, name: &OsStr) -> io::Result<File> {
        let file: File = fs::openat(
            &self.0,
            name,
            LEAF | OFlags::RDWR | OFlags::CREATE,
            PRIVATE_FILE,
        )?
        .into();
        regular(file)
    }

    pub(in crate::setup) fn write(
        &self,
        name: &OsStr,
        data: &[u8],
        replace: bool,
    ) -> io::Result<()> {
        let stage = format!(".continuum-stage-{}", Uuid::new_v4());
        fs::mkdirat(&self.0, stage.as_str(), PRIVATE_DIR)?;
        let result = (|| {
            let dir = fs::openat(&self.0, stage.as_str(), DIRECTORY, Mode::empty())?;
            let stat = fs::fstat(&dir)?;
            if stat.st_uid != rustix::process::geteuid().as_raw() || stat.st_mode & 0o077 != 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "staging directory must be private",
                ));
            }
            let file = fs::openat(
                &dir,
                "file",
                LEAF | OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL,
                PRIVATE_FILE,
            )?;
            let mut file = File::from(file);
            let write_result = (|| {
                // Clear group access explicitly, including permissions from a default ACL.
                fs::fchmod(&file, PRIVATE_FILE)?;
                if file.metadata()?.mode() & 0o077 != 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "filesystem did not apply private file permissions",
                    ));
                }
                file.write_all(data)?;
                file.sync_all()?;
                if replace {
                    fs::renameat(&dir, "file", &self.0, name)?;
                } else {
                    fs::linkat(&dir, "file", &self.0, name, AtFlags::empty())?;
                }
                Ok(())
            })();
            let _ = fs::unlinkat(&dir, "file", AtFlags::empty());
            write_result
        })();
        let _ = fs::unlinkat(&self.0, stage.as_str(), AtFlags::REMOVEDIR);
        result
    }

    pub(in crate::setup) fn remove(&self, name: &OsStr) -> io::Result<()> {
        fs::unlinkat(&self.0, name, AtFlags::empty()).map_err(Into::into)
    }
}

fn regular(file: File) -> io::Result<File> {
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        ));
    }
    Ok(file)
}
