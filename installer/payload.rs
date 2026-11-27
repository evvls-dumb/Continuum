use std::{
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
};

use sha2::{Digest as _, Sha256};

pub(super) const EXECUTABLE: &str = if cfg!(windows) {
    "continuum.exe"
} else {
    "continuum"
};

pub(super) fn bundled_binary() -> Result<PathBuf, String> {
    let installer = std::env::current_exe()
        .map_err(|error| format!("could not locate the installer: {error}"))?;
    Ok(installer.with_file_name(EXECUTABLE))
}

pub(super) fn default_bin_dir() -> Result<PathBuf, String> {
    #[cfg(windows)]
    let directory =
        std::env::var_os("LOCALAPPDATA").map(|path| PathBuf::from(path).join("Continuum/bin"));
    #[cfg(not(windows))]
    #[allow(deprecated)] // Matches the user home used for client registration.
    let directory = std::env::home_dir().map(|path| path.join(".local/bin"));

    directory
        .filter(|path| path.is_absolute())
        .ok_or_else(|| "could not locate the user install directory; pass --bin-dir".into())
}

pub(super) fn install(
    source: &Path,
    destination: &Path,
    replace: bool,
) -> Result<&'static str, String> {
    let metadata = fs::symlink_metadata(source).map_err(|error| {
        format!("could not locate the bundled binary at {source:?}: {error}. Extract the whole archive or pass --source")
    })?;
    if !unlinked_file(&metadata) || metadata.len() == 0 {
        return Err(format!("expected a nonempty executable file at {source:?}"));
    }
    let parent = destination
        .parent()
        .ok_or("invalid installation directory")?;
    fs::create_dir_all(parent).map_err(|error| format!("could not create {parent:?}: {error}"))?;
    copy_to(source, destination, parent, replace)
        .map_err(|error| format!("could not install to {destination:?}: {error}"))
}

fn copy_to(
    source: &Path,
    destination: &Path,
    parent: &Path,
    replace: bool,
) -> io::Result<&'static str> {
    let existing = match fs::symlink_metadata(destination) {
        Ok(metadata) if unlinked_file(&metadata) => Some(metadata),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "destination must be an unlinked regular file",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    let mut stage = tempfile::Builder::new()
        .prefix(".continuum-install-")
        .tempfile_in(parent)?;
    io::copy(&mut File::open(source)?, &mut stage)?;
    if let Some(existing) = &existing {
        if existing.len() == stage.as_file().metadata()?.len()
            && executable(existing)
            && fingerprint(stage.path())? == fingerprint(destination)?
        {
            return Ok("Already installed at");
        }
        if !replace {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "a different file exists; use --replace to overwrite it",
            ));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        stage
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    stage.as_file().sync_all()?;
    if existing.is_some() {
        stage.persist(destination).map_err(|error| error.error)?;
        Ok("Updated")
    } else {
        stage
            .persist_noclobber(destination)
            .map_err(|error| error.error)?;
        Ok("Installed at")
    }
}

fn unlinked_file(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    metadata.is_file()
}

fn executable(_metadata: &fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        _metadata.permissions().mode() & 0o100 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn fingerprint(path: &Path) -> io::Result<[u8; 32]> {
    let mut file = File::open(path)?;
    let mut buffer = [0; 8192];
    let mut digest = Sha256::new();
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(digest.finalize().into());
        }
        digest.update(&buffer[..count]);
    }
}
