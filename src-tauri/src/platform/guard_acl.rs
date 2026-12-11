//! Handle-based ACL edits for the application guard. Preserve existing grants
//! and every deny permission except the execute bit added by the guard.
use std::{
    fs::{File, OpenOptions},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{
        Authorization::{
            ConvertStringSidToSidW, GetSecurityInfo, SetEntriesInAclW, SetSecurityInfo,
            DENY_ACCESS, EXPLICIT_ACCESS_W, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, TRUSTEE_IS_SID,
            TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
        },
        DeleteAce, EqualSid, GetAce, ACCESS_DENIED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION,
        INHERITED_ACE, NO_INHERITANCE, OWNER_SECURITY_INFORMATION, PSID,
    },
    Storage::FileSystem::{
        GetFinalPathNameByHandleW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_EXECUTE,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL, WRITE_DAC,
    },
};

const DENIED_ACE: u8 = 1;

struct Allocation(*mut core::ffi::c_void);
impl Drop for Allocation {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn sid(value: &str) -> Option<Allocation> {
    let value: Vec<u16> = value.encode_utf16().chain(Some(0)).collect();
    let mut result = std::ptr::null_mut();
    (unsafe { ConvertStringSidToSidW(value.as_ptr(), &mut result) } != 0)
        .then_some(Allocation(result))
}

struct Security {
    _descriptor: Allocation,
    acl: *mut ACL,
    owner: PSID,
}

impl Security {
    fn read(file: &File) -> Option<Self> {
        let mut descriptor = std::ptr::null_mut();
        let mut acl = std::ptr::null_mut();
        let mut owner = std::ptr::null_mut();
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | OWNER_SECURITY_INFORMATION,
                &mut owner,
                std::ptr::null_mut(),
                &mut acl,
                std::ptr::null_mut(),
                &mut descriptor,
            )
        };
        let descriptor = Allocation(descriptor);
        (status == 0).then_some(Self {
            _descriptor: descriptor,
            acl,
            owner,
        })
    }
}

fn open(path: &str) -> std::io::Result<File> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(std::io::Error::other("Guard target is not a regular file"));
    }
    // Validate the opened object too: a junction in a parent directory must
    // not turn a harmless-looking path into a Windows or service executable.
    let mut buffer = vec![0u16; 32768];
    let length = unsafe {
        GetFinalPathNameByHandleW(
            file.as_raw_handle(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            0,
        )
    } as usize;
    if length == 0 || length >= buffer.len() {
        return Err(std::io::Error::other("Could not resolve guard target"));
    }
    let resolved = String::from_utf16_lossy(&buffer[..length]);
    let resolved = if let Some(unc) = resolved.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else {
        resolved
            .strip_prefix(r"\\?\")
            .unwrap_or(&resolved)
            .to_owned()
    };
    let protected: Vec<_> = std::env::current_exe().into_iter().collect();
    super::kill_switch::validate(
        &[resolved],
        super::kill_switch::windows_directory().as_deref(),
        &protected,
    )
    .map_err(|_| std::io::Error::other("Protected guard target"))?;
    Ok(file)
}

unsafe fn execute_denial(
    ace: *mut core::ffi::c_void,
    world: PSID,
) -> Option<*mut ACCESS_DENIED_ACE> {
    let header = &*ace.cast::<ACE_HEADER>();
    if header.AceType != DENIED_ACE || u32::from(header.AceFlags) & INHERITED_ACE != 0 {
        return None;
    }
    let denied = ace.cast::<ACCESS_DENIED_ACE>();
    (EqualSid(std::ptr::addr_of_mut!((*denied).SidStart).cast(), world) != 0
        && (*denied).Mask & FILE_EXECUTE != 0)
        .then_some(denied)
}

/// A pre-existing execute deny is not ours to remove during recovery.
pub fn can_lock(path: &str) -> bool {
    let Some((security, world)) = open(path)
        .ok()
        .and_then(|file| Some((Security::read(&file)?, sid("S-1-1-0")?)))
    else {
        return false;
    };
    if security.acl.is_null() {
        return false;
    }
    unsafe {
        for index in 0..u32::from((*security.acl).AceCount) {
            let mut ace = std::ptr::null_mut();
            if GetAce(security.acl, index, &mut ace) == 0 || execute_denial(ace, world.0).is_some()
            {
                return false;
            }
        }
    }
    true
}

pub fn deny_execute(path: &str) -> bool {
    let Some((file, security, world)) = open(path).ok().and_then(|file| {
        let security = Security::read(&file)?;
        let world = sid("S-1-1-0")?;
        Some((file, security, world))
    }) else {
        return false;
    };
    if security.acl.is_null() {
        return false;
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_EXECUTE,
        grfAccessMode: DENY_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstrName: world.0.cast(),
        },
    };
    let mut updated = std::ptr::null_mut();
    unsafe {
        if SetEntriesInAclW(1, &entry, security.acl, &mut updated) != 0 {
            return false;
        }
        let _updated = Allocation(updated.cast());
        SetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            updated,
            std::ptr::null(),
        ) == 0
    }
}

unsafe fn strip_execute(acl: *mut ACL, world: PSID) -> bool {
    if acl.is_null() {
        return true;
    }
    for index in (0..u32::from((*acl).AceCount)).rev() {
        let mut ace = std::ptr::null_mut();
        if GetAce(acl, index, &mut ace) == 0 {
            return false;
        }
        if let Some(denied) = execute_denial(ace, world) {
            (*denied).Mask &= !FILE_EXECUTE;
            if (*denied).Mask == 0 && DeleteAce(acl, index) == 0 {
                return false;
            }
        }
    }
    true
}

pub fn remove_execute_deny(path: &str) -> bool {
    let file = match open(path) {
        Ok(file) => file,
        Err(error) => return error.kind() == std::io::ErrorKind::NotFound,
    };
    let Some(security) = Security::read(&file) else {
        return false;
    };
    let Some(world) = sid("S-1-1-0") else {
        return false;
    };
    if security.acl.is_null() {
        return true;
    }
    unsafe {
        strip_execute(security.acl, world.0)
            && SetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                security.acl,
                std::ptr::null(),
            ) == 0
    }
}

/// Persistent privileged input must be owned by SYSTEM/Administrators and have
/// no effective write grant to another principal. The caller holds the handle.
pub fn privileged(file: &File) -> bool {
    let Some(security) = Security::read(file) else {
        return false;
    };
    let Some(system) = sid("S-1-5-18") else {
        return false;
    };
    let Some(admins) = sid("S-1-5-32-544") else {
        return false;
    };
    let trusted =
        |value| unsafe { EqualSid(value, system.0) != 0 || EqualSid(value, admins.0) != 0 };
    if security.owner.is_null() || !trusted(security.owner) || security.acl.is_null() {
        return false;
    }
    // Generic all/write, WRITE_DAC/OWNER, DELETE, and every file/directory write bit.
    const WRITABLE: u32 = 0x500d_0156;
    unsafe {
        for index in 0..u32::from((*security.acl).AceCount) {
            let mut ace = std::ptr::null_mut();
            if GetAce(security.acl, index, &mut ace) == 0 {
                return false;
            }
            let header = &*ace.cast::<ACE_HEADER>();
            if header.AceFlags & 8 != 0 {
                continue;
            } // INHERIT_ONLY_ACE
            match header.AceType {
                0 => {
                    // ACCESS_ALLOWED_ACE and ACCESS_DENIED_ACE share this layout.
                    let allowed = &*ace.cast::<ACCESS_DENIED_ACE>();
                    if allowed.Mask & WRITABLE != 0
                        && !trusted(std::ptr::addr_of!(allowed.SidStart).cast_mut().cast())
                    {
                        return false;
                    }
                }
                DENIED_ACE => {}
                _ => return false,
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::{AddAccessDeniedAce, InitializeAcl, ACL_REVISION};

    #[test]
    fn unlock_preserves_read_denials_and_other_trustees() {
        let world = sid("S-1-1-0").unwrap();
        let admins = sid("S-1-5-32-544").unwrap();
        let mut buffer = [0u32; 128];
        let acl = buffer.as_mut_ptr().cast::<ACL>();
        unsafe {
            assert_ne!(
                InitializeAcl(acl, std::mem::size_of_val(&buffer) as u32, ACL_REVISION),
                0
            );
            assert_ne!(
                AddAccessDeniedAce(acl, ACL_REVISION, 1 | FILE_EXECUTE, world.0),
                0
            );
            assert_ne!(
                AddAccessDeniedAce(acl, ACL_REVISION, FILE_EXECUTE, admins.0),
                0
            );
            assert!(strip_execute(acl, world.0));
            assert_eq!((*acl).AceCount, 2);
            let mut ace = std::ptr::null_mut();
            assert_ne!(GetAce(acl, 0, &mut ace), 0);
            assert_eq!((*ace.cast::<ACCESS_DENIED_ACE>()).Mask, 1);
            assert_ne!(GetAce(acl, 1, &mut ace), 0);
            assert_eq!((*ace.cast::<ACCESS_DENIED_ACE>()).Mask, FILE_EXECUTE);
        }
    }
}
