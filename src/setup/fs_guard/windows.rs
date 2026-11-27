#![allow(unsafe_code)] // The standard library has no handle-relative Windows file operations.

use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Write},
    mem::{offset_of, size_of},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::{AsRawHandle, FromRawHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr,
};

use uuid::Uuid;
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN, FILE_OPEN_IF,
            FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION, FILE_SYNCHRONOUS_IO_NONALERT,
            FileRenameInformation, NtCreateFile, NtSetInformationFile,
        },
    },
    Win32::{
        Foundation::{
            GENERIC_READ, GENERIC_WRITE, LocalFree, NTSTATUS, OBJ_CASE_INSENSITIVE,
            OBJ_DONT_REPARSE, RtlNtStatusToDosError, UNICODE_STRING,
        },
        Security::{
            Authorization::{
                ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
            },
            SECURITY_DESCRIPTOR,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_NORMAL,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FILE_TRAVERSE, FileDispositionInfo, GetFileInformationByHandle,
            GetVolumeInformationByHandleW, SYNCHRONIZE, SetFileInformationByHandle,
        },
        System::{IO::IO_STATUS_BLOCK, SystemServices::FILE_PERSISTENT_ACLS},
    },
};

const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;

pub(in crate::setup) struct Directory(File);

impl Directory {
    pub(in crate::setup) fn open(path: &Path, create: bool) -> io::Result<Self> {
        let bad_path = || {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected an absolute filesystem path",
            )
        };
        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Err(bad_path());
        };
        if !matches!(
            prefix.kind(),
            Prefix::Disk(_)
                | Prefix::VerbatimDisk(_)
                | Prefix::UNC(_, _)
                | Prefix::VerbatimUNC(_, _)
        ) || components.next() != Some(Component::RootDir)
        {
            return Err(bad_path());
        }
        let mut root = PathBuf::from(prefix.as_os_str());
        root.push(r"\");
        let mut dir = OpenOptions::new()
            .access_mode(FILE_TRAVERSE | FILE_READ_ATTRIBUTES)
            .share_mode(SHARE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(root)?;
        validate(&dir, true)?;
        for part in components {
            let Component::Normal(name) = part else {
                return Err(bad_path());
            };
            let open = |disposition| {
                open_at(
                    &dir,
                    name,
                    FILE_TRAVERSE,
                    disposition,
                    FILE_DIRECTORY_FILE,
                    SHARE,
                    ptr::null(),
                )
            };
            dir = match open(FILE_OPEN) {
                Err(error) if error.kind() == io::ErrorKind::NotFound && create => {
                    open(FILE_OPEN_IF)?
                }
                result => result?,
            };
            validate(&dir, true)?;
        }
        Ok(Self(dir))
    }

    pub(in crate::setup) fn same_as(&self, other: &Self) -> io::Result<bool> {
        let left = file_info(&self.0)?;
        let right = file_info(&other.0)?;
        Ok(left.dwVolumeSerialNumber == right.dwVolumeSerialNumber
            && left.nFileIndexHigh == right.nFileIndexHigh
            && left.nFileIndexLow == right.nFileIndexLow)
    }

    pub(in crate::setup) fn open_file(&self, name: &OsStr) -> io::Result<File> {
        self.leaf(name, GENERIC_READ, FILE_OPEN)
    }

    pub(in crate::setup) fn open_lock(&self, name: &OsStr) -> io::Result<File> {
        self.leaf(name, GENERIC_READ | GENERIC_WRITE, FILE_OPEN_IF)
    }

    fn leaf(&self, name: &OsStr, access: u32, disposition: u32) -> io::Result<File> {
        let file = open_at(
            &self.0,
            name,
            access,
            disposition,
            FILE_NON_DIRECTORY_FILE,
            SHARE,
            ptr::null(),
        )?;
        validate(&file, false)?;
        Ok(file)
    }

    pub(in crate::setup) fn write(
        &self,
        name: &OsStr,
        data: &[u8],
        replace: bool,
    ) -> io::Result<()> {
        require_acls(&self.0)?;
        let stage = format!(".continuum-stage-{}", Uuid::new_v4());
        let mut file = create_private(&self.0, OsStr::new(&stage))?;
        let result = (|| {
            file.write_all(data)?;
            file.sync_all()?;
            rename(&file, name, replace)
        })();
        if result.is_err() {
            let _ = delete(&file);
        }
        result
    }

    pub(in crate::setup) fn remove(&self, name: &OsStr) -> io::Result<()> {
        delete(&self.leaf(name, DELETE, FILE_OPEN)?)
    }
}

fn require_acls(dir: &File) -> io::Result<()> {
    let mut flags = 0;
    // SAFETY: The directory handle and output flag are live. All other outputs are optional.
    let success = unsafe {
        GetVolumeInformationByHandleW(
            dir.as_raw_handle(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut flags,
            ptr::null_mut(),
            0,
        )
    };
    if success == 0 {
        return Err(io::Error::last_os_error());
    }
    if flags & FILE_PERSISTENT_ACLS == 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "the filesystem cannot store private access rules",
        ));
    }
    Ok(())
}

fn file_info(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: The handle is live and the output structure is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info)
}

fn validate(file: &File, directory: bool) -> io::Result<()> {
    let meta = file.metadata()?;
    let correct_type = if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    };
    if !correct_type || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected an unlinked file or directory",
        ));
    }
    Ok(())
}

fn basename(name: &OsStr) -> io::Result<Vec<u16>> {
    let name: Vec<_> = name.encode_wide().collect();
    if name.is_empty()
        || [0, b'/', b':', b'\\']
            .into_iter()
            .any(|byte| name.contains(&u16::from(byte)))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a single filesystem name",
        ));
    }
    Ok(name)
}

fn open_at(
    parent: &File,
    name: &OsStr,
    access: u32,
    disposition: u32,
    kind: u32,
    share: u32,
    security: *const SECURITY_DESCRIPTOR,
) -> io::Result<File> {
    let mut name = basename(name)?;
    let length =
        u16::try_from(name.len() * size_of::<u16>()).map_err(|_| io::ErrorKind::InvalidInput)?;
    let name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: name.as_mut_ptr(),
    };
    let attrs = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        SecurityDescriptor: security,
        SecurityQualityOfService: ptr::null(),
    };
    let mut handle = ptr::null_mut();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: The buffers, optional security descriptor and directory handle stay live.
    // Synchronous I/O lets the returned handle be used by std::fs::File.
    nt_result(unsafe {
        NtCreateFile(
            &mut handle,
            access | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            &attrs,
            &mut status,
            ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            share,
            disposition,
            kind | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT,
            ptr::null(),
            0,
        )
    })?;
    // SAFETY: NtCreateFile succeeded and transferred ownership of this new handle.
    Ok(unsafe { File::from_raw_handle(handle) })
}

fn create_private(parent: &File, name: &OsStr) -> io::Result<File> {
    // A protected DACL grants access to the file owner and the local system account.
    let sddl: Vec<u16> = "D:P(A;;FA;;;OW)(A;;FA;;;SY)\0".encode_utf16().collect();
    let mut descriptor = ptr::null_mut();
    // SAFETY: The string is nul-terminated and the output pointer is writable.
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    let result = open_at(
        parent,
        name,
        GENERIC_WRITE | DELETE,
        FILE_CREATE,
        FILE_NON_DIRECTORY_FILE,
        0,
        descriptor.cast(),
    );
    // SAFETY: The conversion succeeded and allocated this descriptor using LocalAlloc.
    unsafe { LocalFree(descriptor) };
    result
}

fn rename(file: &File, name: &OsStr, replace: bool) -> io::Result<()> {
    let name = basename(name)?;
    let name_bytes = name.len() * size_of::<u16>();
    let offset = offset_of!(FILE_RENAME_INFORMATION, FileName);
    let size = size_of::<FILE_RENAME_INFORMATION>() + name_bytes;
    let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
    let info = storage.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: Storage has the native pointer alignment and enough room for the header and name.
    // A simple name and null RootDirectory keep the rename in the file's existing directory.
    nt_result(unsafe {
        (*info).Anonymous.ReplaceIfExists = replace;
        (*info).FileNameLength = name_bytes as u32;
        ptr::copy_nonoverlapping(
            name.as_ptr(),
            storage.as_mut_ptr().cast::<u8>().add(offset).cast(),
            name.len(),
        );
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut status,
            info.cast(),
            size as u32,
            FileRenameInformation,
        )
    })
}

fn delete(file: &File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: The structure and the file handle, which has DELETE access, are live.
    let success = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            ptr::from_ref(&info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn nt_result(status: NTSTATUS) -> io::Result<()> {
    if status < 0 {
        // SAFETY: This function only translates a status value.
        Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ))
    } else {
        Ok(())
    }
}
