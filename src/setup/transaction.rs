use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const MAX_FILE: u64 = 16 * 1024 * 1024;

fn parent(path: &Path) -> Result<&Path, String> {
    let parent = path.parent().ok_or("configuration path has no parent")?;
    for ancestor in parent.ancestors() {
        match fs::symlink_metadata(ancestor) {
            Ok(info) if info.file_type().is_symlink() || !info.is_dir() => {
                return Err(format!(
                    "configuration directory is linked or invalid: {}",
                    ancestor.display()
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("could not inspect {}: {error}", ancestor.display())),
        }
    }
    Ok(parent)
}

pub(super) fn read(path: &Path) -> Result<Option<Vec<u8>>, String> {
    parent(path)?;
    match fs::symlink_metadata(path) {
        Ok(info) if !info.file_type().is_file() || info.len() > MAX_FILE => {
            return Err(format!(
                "expected a regular file up to 16 MiB at {}",
                path.display()
            ));
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("could not inspect {}: {error}", path.display())),
    }
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(MAX_FILE + 1).read_to_end(&mut bytes))
        .map_err(|error| format!("could not read {}: {error}", path.display()))?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(format!("{} exceeds 16 MiB", path.display()));
    }
    Ok(Some(bytes))
}

pub(super) fn lock(path: &Path) -> Result<File, String> {
    let parent = parent(path)?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    let _ = read(path)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|error| {
            format!(
                "could not open installation lock {}: {error}",
                path.display()
            )
        })?;
    file.try_lock().map_err(|_| {
        format!(
            "installation is busy at {}; retry after the other setup process exits",
            path.display()
        )
    })?;
    Ok(file)
}

pub(super) struct Edit {
    pub path: PathBuf,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
    pub backup: bool,
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    let parent = parent(path)?;
    let result = (|| -> io::Result<()> {
        fs::create_dir_all(parent)?;
        let mut temp = tempfile::NamedTempFile::new_in(parent)?;
        if let Ok(meta) = fs::symlink_metadata(path) {
            temp.as_file().set_permissions(meta.permissions())?;
        }
        temp.write_all(data)?;
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|err| err.error)?;
        Ok(())
    })();
    result.map_err(|error| format!("could not replace {}: {error}", path.display()))
}

fn replace(path: &Path, expected: &Option<Vec<u8>>, new: &Option<Vec<u8>>) -> Result<(), String> {
    if &read(path)? != expected {
        return Err(format!(
            "{} changed during setup; close the client and retry",
            path.display()
        ));
    }
    match new {
        Some(data) => atomic_write(path, data),
        None => fs::remove_file(path)
            .map_err(|error| format!("could not remove {}: {error}", path.display())),
    }
}

pub(super) fn commit(edits: &[Edit]) -> Result<Vec<PathBuf>, String> {
    let edits: Vec<_> = edits.iter().filter(|e| e.before != e.after).collect();
    let mut backups = Vec::new();
    for edit in &edits {
        if edit.backup
            && let Some(original) = &edit.before
        {
            let parent = parent(&edit.path)?;
            let backup = tempfile::Builder::new()
                .prefix(".continuum-backup-")
                .tempfile_in(parent)
                .and_then(|mut file| {
                    file.write_all(original)?;
                    file.as_file().sync_all()?;
                    file.keep()
                        .map(|(_, path)| path)
                        .map_err(|error| error.error)
                })
                .map_err(|error| format!("could not back up {}: {error}", edit.path.display()))?;
            backups.push(backup);
        }
    }
    for (index, edit) in edits.iter().enumerate() {
        if let Err(error) = replace(&edit.path, &edit.before, &edit.after) {
            let rollback_errors: Vec<_> = edits[..index]
                .iter()
                .rev()
                .filter_map(|edit| replace(&edit.path, &edit.after, &edit.before).err())
                .collect();
            let backup_paths: Vec<_> = backups
                .iter()
                .map(|path| path.display().to_string())
                .collect();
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
    use super::*;

    #[test]
    fn rolls_back_if_a_subsequent_file_changed() {
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("config");
        let second = temp.path().join("skill");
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
        assert!(fs::read_dir(temp.path()).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".continuum-backup-")
        }));
    }
}
