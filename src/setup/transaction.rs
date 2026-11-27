use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

use uuid::Uuid;

use super::fs_guard::Directory;

const MAX_FILE: u64 = 16 * 1024 * 1024;

struct Target {
    directory: Directory,
    name: OsString,
}

impl Target {
    fn open(path: &Path, create: bool) -> io::Result<Self> {
        let path = std::path::absolute(path)?;
        let malformed = || io::Error::new(io::ErrorKind::InvalidInput, "expected a file path");
        if path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err(malformed());
        }
        let parent = path.parent().ok_or_else(malformed)?;
        let name = path.file_name().ok_or_else(malformed)?.to_owned();
        Ok(Self {
            directory: Directory::open(parent, create)?,
            name,
        })
    }

    fn read(&self) -> io::Result<Option<Vec<u8>>> {
        let file = match self.directory.open_file(&self.name) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let too_large = || io::Error::new(io::ErrorKind::InvalidData, "file exceeds 16 MiB");
        if file.metadata()?.len() > MAX_FILE {
            return Err(too_large());
        }
        let mut bytes = Vec::new();
        file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE {
            return Err(too_large());
        }
        Ok(Some(bytes))
    }

    fn verify(&self, path: &Path, expected: &Option<Vec<u8>>) -> Result<(), String> {
        if &self
            .read()
            .map_err(|error| format!("could not read {path:?}: {error}"))?
            != expected
        {
            return Err(format!(
                "{path:?} changed during setup; close the client and retry"
            ));
        }
        Ok(())
    }
}

pub(super) fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match Target::open(path, false) {
        Ok(target) => target.read(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => Err(error),
    }
    .map_err(|error| format!("could not read {path:?}: {error}"))
}

pub(super) struct Lock {
    _file: File,
    _target: Target,
}

pub(super) fn lock(path: &Path) -> Result<Lock, String> {
    let target = Target::open(path, true)
        .map_err(|error| format!("could not open installation lock {path:?}: {error}"))?;
    let file = target
        .directory
        .open_lock(&target.name)
        .map_err(|error| format!("could not open installation lock {path:?}: {error}"))?;
    file.try_lock().map_err(|_| {
        format!("installation is busy at {path:?}; retry after the other setup process exits")
    })?;
    Ok(Lock {
        _file: file,
        _target: target,
    })
}

pub(super) struct Edit {
    pub path: PathBuf,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
    pub backup: bool,
}

fn replace(
    target: &Target,
    path: &Path,
    expected: &Option<Vec<u8>>,
    new: &Option<Vec<u8>>,
) -> Result<(), String> {
    target.verify(path, expected)?;
    match new {
        Some(data) => target
            .directory
            .write(&target.name, data, expected.is_some())
            .map_err(|error| format!("could not write {path:?}: {error}")),
        None => target
            .directory
            .remove(&target.name)
            .map_err(|error| format!("could not remove {path:?}: {error}")),
    }
}

pub(super) fn commit(edits: &[Edit]) -> Result<Vec<PathBuf>, String> {
    let edits: Vec<_> = edits
        .iter()
        .filter(|e| e.before != e.after)
        .map(|edit| {
            Target::open(&edit.path, edit.after.is_some())
                .map(|target| (edit, target))
                .map_err(|error| format!("could not open parent of {:?}: {error}", edit.path))
        })
        .collect::<Result<_, _>>()?;
    let mut backups = Vec::new();
    for (edit, target) in &edits {
        if edit.backup
            && let Some(original) = &edit.before
        {
            target.verify(&edit.path, &edit.before)?;
            let name = format!(".continuum-backup-{}", Uuid::new_v4());
            target
                .directory
                .write(OsStr::new(&name), original, false)
                .map_err(|error| format!("could not back up {:?}: {error}", edit.path))?;
            backups.push(edit.path.with_file_name(name));
        }
    }
    for (index, (edit, target)) in edits.iter().enumerate() {
        if let Err(error) = replace(target, &edit.path, &edit.before, &edit.after) {
            let rollback_errors: Vec<_> = edits[..index]
                .iter()
                .rev()
                .filter_map(|(edit, target)| {
                    replace(target, &edit.path, &edit.after, &edit.before).err()
                })
                .collect();
            let backup_paths: Vec<_> = backups.iter().map(|path| format!("{path:?}")).collect();
            return Err(format!(
                "{error}{}{}",
                if rollback_errors.is_empty() {
                    String::new()
                } else {
                    format!("\nRollback needs attention: {}", rollback_errors.join("\n"))
                },
                if backup_paths.is_empty() {
                    String::new()
                } else {
                    format!("\nBackups: {}", backup_paths.join(", "))
                }
            ));
        }
    }
    Ok(backups)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn rolls_back_if_a_subsequent_file_changed() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let first = root.join("config");
        let second = root.join("skill");
        fs::write(&first, "original secret").unwrap();
        fs::write(&second, "user change").unwrap();
        let error = commit(&[
            Edit {
                path: first.clone(),
                before: Some(b"original secret".to_vec()),
                after: Some(b"new".to_vec()),
                backup: true,
            },
            Edit {
                path: second.clone(),
                before: None,
                after: Some(b"new".to_vec()),
                backup: false,
            },
        ])
        .unwrap_err();
        assert!(!error.contains("original secret"));
        assert_eq!(fs::read_to_string(first).unwrap(), "original secret");
        assert_eq!(fs::read_to_string(second).unwrap(), "user change");
        assert!(
            fs::read_dir(&root).unwrap().any(|e| {
                e.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".continuum-backup-")
            }),
            "{error}"
        );
    }
}
