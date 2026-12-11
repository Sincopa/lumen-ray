//! The SYSTEM service accepts persisted guard input only from protected files.
use std::{
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::PathBuf,
};
use windows_sys::Win32::{
    Foundation::{GetLastError, LocalFree, ERROR_ALREADY_EXISTS},
    Security::{
        Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW, SECURITY_ATTRIBUTES,
    },
    Storage::FileSystem::{
        CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
    },
};

const MAX_BYTES: u64 = 1024 * 1024;

pub struct Store {
    path: PathBuf,
    // Denying delete sharing keeps the checked directory in place until exit.
    _directory: File,
}

fn invalid() -> std::io::Error {
    std::io::Error::other("Guard state is not protected from unprivileged writes")
}

fn regular(file: &File, directory: bool) -> std::io::Result<()> {
    let metadata = file.metadata()?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (if directory {
            !metadata.is_dir()
        } else {
            !metadata.is_file()
        })
        || !super::guard_acl::privileged(file)
    {
        return Err(invalid());
    }
    Ok(())
}

impl Store {
    pub fn open(path: PathBuf) -> std::io::Result<Self> {
        let parent = path.parent().ok_or_else(invalid)?;
        let name: Vec<u16> = parent.as_os_str().encode_wide().chain(Some(0)).collect();
        let sddl: Vec<u16> = "O:BAG:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;RC;;;OW)"
            .encode_utf16()
            .chain(Some(0))
            .collect();
        unsafe {
            let mut descriptor = std::ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(invalid());
            }
            let attributes = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let created = CreateDirectoryW(name.as_ptr(), &attributes);
            let error = if created == 0 { GetLastError() } else { 0 };
            LocalFree(descriptor);
            if error != 0 && error != ERROR_ALREADY_EXISTS {
                return Err(std::io::Error::from_raw_os_error(error as i32));
            }
        }
        let directory = OpenOptions::new()
            .access_mode(READ_CONTROL)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(parent)?;
        regular(&directory, true)?;
        Ok(Self {
            path,
            _directory: directory,
        })
    }

    fn read_file(&self) -> std::io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&self.path)?;
        regular(&file, false)?;
        Ok(file)
    }

    pub fn load(&self) -> std::io::Result<Vec<u8>> {
        let file = match self.read_file() {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid());
        }
        Ok(bytes)
    }

    pub fn save(&self, bytes: &[u8]) -> std::io::Result<()> {
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid());
        }
        match self.read_file() {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let temp = self
            .path
            .with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        let result = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            regular(&file, false)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&temp, &self.path)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temp);
        }
        result
    }
}
