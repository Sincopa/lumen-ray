//! Per-application kill switch.
//!
//! Programs on the list may reach the network only through Lumen: the LumenTun
//! adapter in TUN mode, Lumen's local proxy on loopback in system-proxy mode,
//! and the local network. Every other connection they open or accept is blocked
//! by persistent Windows Filtering Platform filters.
//!
//! The filters do not follow the connection. They stay while the kill switch is
//! on, so the listed programs stay offline when the VPN drops, when the user
//! disconnects, when Lumen crashes or is closed, and after a reboot. Turning
//! the switch off, or uninstalling Lumen, removes them.
//!
//! Windows names a program by its path, which needs the file to exist. A
//! listed program whose file is gone (its disk is not connected, it is being
//! reinstalled) keeps the identity it was already blocked by, so it is still
//! blocked when it comes back to the same path.
//!
//! Only the Lumen Tunnel service changes or reads the filters (`serve`); Lumen
//! sends it the list or asks for their state (`request`, `status`). Lumen runs
//! without administrator rights and may not read them itself.
use crate::domain::errors::{BackendError, Result};
use std::{
    net::{Ipv4Addr, Ipv6Addr},
    path::{Component, Path, PathBuf},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite};
use windows_sys::{
    core::GUID,
    Win32::{
        Foundation::{
            FWP_E_ALREADY_EXISTS, FWP_E_FILTER_NOT_FOUND, FWP_E_PROVIDER_NOT_FOUND,
            FWP_E_SUBLAYER_NOT_FOUND, HANDLE,
        },
        NetworkManagement::WindowsFilteringPlatform::*,
        System::Rpc::RPC_C_AUTHN_WINNT,
    },
};

/// More programs than anyone lists by hand.
pub const MAX_LISTED: usize = 64;
/// Files the service filters: the listed programs and their other installed
/// versions (see kill_switch_scope). It bounds the filter size.
pub const MAX_APPS: usize = 256;
const MAX_PATH_LENGTH: usize = 1024;

const PROVIDER: GUID = GUID::from_u128(0x3d6f8b42_9c1e_4f7a_b5d3_7e2a91c40001);
const SUBLAYER: GUID = GUID::from_u128(0x3d6f8b42_9c1e_4f7a_b5d3_7e2a91c40002);
/// Filter keys are this base plus the filter's index in `LAYERS` x `KINDS`.
const FILTER_BASE: u128 = 0x3d6f8b42_9c1e_4f7a_b5d3_7e2a91c40100;
/// Evaluated before most other sublayers. Its permits are ordinary ones, so
/// a block from Windows Firewall or another program still applies.
const SUBLAYER_WEIGHT: u16 = 0xFFFF;

/// The addresses Xray gives LumenTun (`gateway` in xray::config). A connection
/// from one of them goes through the tunnel.
pub(crate) const TUNNEL_V4: (Ipv4Addr, u8) = (Ipv4Addr::new(172, 31, 255, 0), 30);
pub(crate) const TUNNEL_V6: (Ipv6Addr, u8) =
    (Ipv6Addr::new(0xfd42, 0x6c75, 0x6d65, 0, 0, 0, 0, 0), 126);

/// Private, link-local, multicast and broadcast destinations. They never leave
/// the local network, and Windows routes them past LumenTun in any case.
const LOCAL_V4: [(Ipv4Addr, u8); 6] = [
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
    (Ipv4Addr::new(255, 255, 255, 255), 32),
];
const LOCAL_V6: [(Ipv6Addr, u8); 3] = [
    (Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0), 7),
    (Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), 10),
    (Ipv6Addr::new(0xff00, 0, 0, 0, 0, 0, 0, 0), 8),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Family {
    V4,
    V6,
}
/// Outgoing connections and UDP (connect) and incoming ones (accept): a program
/// that accepts a peer over the physical network shows that peer its address.
const LAYERS: [(GUID, Family); 4] = [
    (FWPM_LAYER_ALE_AUTH_CONNECT_V4, Family::V4),
    (FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4, Family::V4),
    (FWPM_LAYER_ALE_AUTH_CONNECT_V6, Family::V6),
    (FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6, Family::V6),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Loopback, which carries the system proxy and local IPC.
    Loopback,
    Local,
    Tunnel,
    /// Everything else. Lowest weight: any permit above wins over it.
    Block,
}
const KINDS: [Kind; 4] = [Kind::Loopback, Kind::Local, Kind::Tunnel, Kind::Block];

fn filter_key(layer: usize, kind: usize) -> GUID {
    GUID::from_u128(FILTER_BASE + (layer * KINDS.len() + kind) as u128)
}

fn invalid(message: &'static str) -> BackendError {
    BackendError::new("KILL_SWITCH_INVALID", message)
}
fn failed() -> BackendError {
    BackendError::new(
        "KILL_SWITCH_FAILED",
        "Windows did not accept the kill switch filters",
    )
}
fn unavailable() -> BackendError {
    BackendError::new(
        "KILL_SWITCH_UNAVAILABLE",
        "The Lumen Tunnel service is not available",
    )
}

fn lower(path: &Path) -> String {
    let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
    if let Some(unc) = path.strip_prefix(r"\\?\unc\") {
        format!(r"\\{unc}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
    }
}

/// `path` is `folder` or inside it.
fn inside(path: &Path, folder: &Path) -> bool {
    let path = lower(path);
    let folder = lower(folder);
    let folder = folder.trim_end_matches('\\');
    path == folder || path.starts_with(&format!("{folder}\\"))
}

/// The list as the service applies it: absolute `.exe` paths without duplicates.
/// Windows' own programs and Lumen's are refused: blocking them would cut DNS,
/// updates or the VPN connection itself, not a program the user chose.
pub fn validate(
    apps: &[String],
    windows: Option<&Path>,
    protected: &[PathBuf],
) -> Result<Vec<String>> {
    if apps.len() > MAX_APPS {
        return Err(invalid("Too many programs"));
    }
    let mut result: Vec<String> = Vec::new();
    let protected: Vec<String> = protected
        .iter()
        .flat_map(|own| {
            std::iter::once(lower(own))
                .chain(std::fs::canonicalize(own).ok().map(|path| lower(&path)))
        })
        .collect();
    for app in apps {
        let app = app.trim();
        if app.is_empty() || app.len() > MAX_PATH_LENGTH || app.chars().any(char::is_control) {
            return Err(invalid("Invalid program path"));
        }
        let path = Path::new(app);
        let plain = path
            .components()
            .all(|part| !matches!(part, Component::CurDir | Component::ParentDir));
        if !path.is_absolute()
            || !plain
            || !path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
        {
            return Err(invalid("Choose a program file (.exe)"));
        }
        // Xray carries the VPN itself; it has to reach the server directly.
        let resolved = std::fs::canonicalize(path).ok();
        let core = |path: &Path| {
            path.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("xray.exe"))
        };
        if core(path)
            || resolved.as_deref().is_some_and(core)
            || windows.is_some_and(|windows| {
                inside(path, windows)
                    || resolved
                        .as_deref()
                        .is_some_and(|real| inside(real, windows))
            })
            || protected.iter().any(|own| {
                *own == lower(path) || resolved.as_ref().is_some_and(|real| *own == lower(real))
            })
        {
            return Err(invalid("This program cannot be blocked"));
        }
        if !result.iter().any(|known| known.eq_ignore_ascii_case(app)) {
            result.push(app.to_owned());
        }
    }
    Ok(result)
}

pub fn windows_directory() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut buffer = vec![0u16; 260];
    let length = unsafe {
        windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW(
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        )
    } as usize;
    (length > 0 && length < buffer.len())
        .then(|| PathBuf::from(std::ffi::OsString::from_wide(&buffer[..length])))
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn check(status: u32) -> Result<()> {
    if status == 0 {
        Ok(())
    } else {
        log::warn!("Windows Filtering Platform error 0x{status:08X}");
        Err(failed())
    }
}

/// Status codes that mean the object is already in the wanted state.
fn check_except(status: u32, accepted: i32) -> Result<()> {
    if status == accepted as u32 {
        Ok(())
    } else {
        check(status)
    }
}

struct Engine(HANDLE);
impl Engine {
    fn open() -> Result<Self> {
        let session = FWPM_SESSION0 {
            // Not dynamic: the filters outlive this handle and this process.
            txnWaitTimeoutInMSec: 5_000,
            ..Default::default()
        };
        let mut handle: HANDLE = std::ptr::null_mut();
        check(unsafe {
            FwpmEngineOpen0(
                std::ptr::null(),
                RPC_C_AUTHN_WINNT,
                std::ptr::null(),
                &session,
                &mut handle,
            )
        })?;
        Ok(Self(handle))
    }

    /// Runs `body` in one transaction: Windows sees either every change or none.
    fn transaction<T>(&self, body: impl FnOnce() -> Result<T>) -> Result<T> {
        check(unsafe { FwpmTransactionBegin0(self.0, 0) })?;
        match body() {
            Ok(value) => {
                let committed = unsafe { FwpmTransactionCommit0(self.0) };
                if committed != 0 {
                    unsafe { FwpmTransactionAbort0(self.0) };
                }
                check(committed).map(|()| value)
            }
            Err(error) => {
                unsafe { FwpmTransactionAbort0(self.0) };
                Err(error)
            }
        }
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        unsafe { FwpmEngineClose0(self.0) };
    }
}

/// The identity Windows gives a program file: its NT path in lower case, as
/// UTF-16 with the terminating zero (`\device\harddiskvolume4\games\game.exe`).
type AppId = Vec<u8>;

fn same_guid(left: &GUID, right: &GUID) -> bool {
    (left.data1, left.data2, left.data3, left.data4)
        == (right.data1, right.data2, right.data3, right.data4)
}

/// The bytes of a blob Windows returned.
///
/// # Safety
/// `blob` is null or points to a valid `FWP_BYTE_BLOB`.
unsafe fn blob_bytes(blob: *const FWP_BYTE_BLOB) -> Option<AppId> {
    if blob.is_null() || (*blob).data.is_null() || (*blob).size == 0 {
        return None;
    }
    Some(std::slice::from_raw_parts((*blob).data, (*blob).size as usize).to_vec())
}

/// The identity of an existing program file; `None` when the file is missing.
fn app_id(path: &str) -> Option<AppId> {
    let path = wide(path);
    let mut blob: *mut FWP_BYTE_BLOB = std::ptr::null_mut();
    let status = unsafe { FwpmGetAppIdFromFileName0(path.as_ptr(), &mut blob) };
    let id = if status == 0 {
        unsafe { blob_bytes(blob) }
    } else {
        None
    };
    if !blob.is_null() {
        let mut memory = blob as *mut std::ffi::c_void;
        unsafe { FwpmFreeMemory0(&mut memory) };
    }
    id
}

/// `D:\Games\game.exe` -> `\games\game.exe`: the part of a program's path its
/// identity keeps, whatever volume the drive letter names at the moment.
fn path_tail(path: &str) -> Option<String> {
    let path = lower(Path::new(path));
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    let bytes = path.as_bytes();
    (bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\')
        .then(|| path[2..].to_owned())
}

/// `\device\harddiskvolume7\games\game.exe` -> `\games\game.exe`.
fn id_tail(id: &[u8]) -> Option<String> {
    let units: Vec<u16> = id
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = String::from_utf16(&units).ok()?.to_lowercase();
    let rest = text.trim_end_matches('\0').strip_prefix(r"\device\")?;
    let volume_end = rest.find('\\')?;
    Some(rest[volume_end..].to_owned())
}

fn v4_mask((address, prefix): (Ipv4Addr, u8)) -> FWP_V4_ADDR_AND_MASK {
    FWP_V4_ADDR_AND_MASK {
        // Host byte order, as WFP expects for IPv4 values.
        addr: u32::from(address),
        mask: if prefix == 0 {
            0
        } else {
            u32::MAX << (32 - u32::from(prefix))
        },
    }
}

fn v6_mask((address, prefix): (Ipv6Addr, u8)) -> FWP_V6_ADDR_AND_MASK {
    FWP_V6_ADDR_AND_MASK {
        addr: address.octets(),
        prefixLength: prefix,
    }
}

/// The address ranges a permit filter of `kind` matches in `family`.
fn ranges(kind: Kind, family: Family) -> (Vec<FWP_V4_ADDR_AND_MASK>, Vec<FWP_V6_ADDR_AND_MASK>) {
    match (kind, family) {
        (Kind::Local, Family::V4) => (LOCAL_V4.map(v4_mask).to_vec(), Vec::new()),
        (Kind::Local, Family::V6) => (Vec::new(), LOCAL_V6.map(v6_mask).to_vec()),
        (Kind::Tunnel, Family::V4) => (vec![v4_mask(TUNNEL_V4)], Vec::new()),
        (Kind::Tunnel, Family::V6) => (Vec::new(), vec![v6_mask(TUNNEL_V6)]),
        _ => (Vec::new(), Vec::new()),
    }
}

/// One filter for every listed program. Conditions on the same field are ORed
/// and different fields ANDed, so this reads "one of these programs, and one of
/// these addresses".
unsafe fn add_filter(
    engine: &Engine,
    key: GUID,
    layer: GUID,
    family: Family,
    kind: Kind,
    apps: &[AppId],
) -> Result<()> {
    let (mut v4, mut v6) = ranges(kind, family);
    // Windows copies the values; it never writes through these pointers.
    let mut blobs: Vec<FWP_BYTE_BLOB> = apps
        .iter()
        .map(|app| FWP_BYTE_BLOB {
            size: app.len() as u32,
            data: app.as_ptr() as *mut u8,
        })
        .collect();
    let mut conditions: Vec<FWPM_FILTER_CONDITION0> =
        Vec::with_capacity(apps.len() + v4.len() + v6.len() + 1);
    for blob in &mut blobs {
        conditions.push(FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_ALE_APP_ID,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_BYTE_BLOB_TYPE,
                Anonymous: FWP_CONDITION_VALUE0_0 { byteBlob: blob },
            },
        });
    }
    let field = if kind == Kind::Tunnel {
        FWPM_CONDITION_IP_LOCAL_ADDRESS
    } else {
        FWPM_CONDITION_IP_REMOTE_ADDRESS
    };
    for range in &mut v4 {
        conditions.push(FWPM_FILTER_CONDITION0 {
            fieldKey: field,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_V4_ADDR_MASK,
                Anonymous: FWP_CONDITION_VALUE0_0 { v4AddrMask: range },
            },
        });
    }
    for range in &mut v6 {
        conditions.push(FWPM_FILTER_CONDITION0 {
            fieldKey: field,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_V6_ADDR_MASK,
                Anonymous: FWP_CONDITION_VALUE0_0 { v6AddrMask: range },
            },
        });
    }
    if kind == Kind::Loopback {
        conditions.push(FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_FLAGS,
            matchType: FWP_MATCH_FLAGS_ANY_SET,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_UINT32,
                Anonymous: FWP_CONDITION_VALUE0_0 {
                    uint32: FWP_CONDITION_FLAG_IS_LOOPBACK,
                },
            },
        });
    }
    let mut name = wide("Lumen kill switch");
    let mut provider = PROVIDER;
    let block = kind == Kind::Block;
    let filter = FWPM_FILTER0 {
        filterKey: key,
        displayData: FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: std::ptr::null_mut(),
        },
        flags: FWPM_FILTER_FLAG_PERSISTENT,
        providerKey: &mut provider,
        layerKey: layer,
        subLayerKey: SUBLAYER,
        weight: FWP_VALUE0 {
            r#type: FWP_UINT8,
            Anonymous: FWP_VALUE0_0 {
                uint8: if block { 0 } else { 15 },
            },
        },
        numFilterConditions: conditions.len() as u32,
        filterCondition: conditions.as_mut_ptr(),
        action: FWPM_ACTION0 {
            r#type: if block {
                FWP_ACTION_BLOCK
            } else {
                FWP_ACTION_PERMIT
            },
            ..Default::default()
        },
        ..Default::default()
    };
    check(FwpmFilterAdd0(
        engine.0,
        &filter,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
    ))
}

unsafe fn remove_filters(engine: &Engine) -> Result<()> {
    for layer in 0..LAYERS.len() {
        for kind in 0..KINDS.len() {
            let key = filter_key(layer, kind);
            check_except(
                FwpmFilterDeleteByKey0(engine.0, &key),
                FWP_E_FILTER_NOT_FOUND,
            )?;
        }
    }
    Ok(())
}

unsafe fn add_owner(engine: &Engine) -> Result<()> {
    let mut name = wide("Lumen");
    let provider = FWPM_PROVIDER0 {
        providerKey: PROVIDER,
        displayData: FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: std::ptr::null_mut(),
        },
        flags: FWPM_PROVIDER_FLAG_PERSISTENT,
        ..Default::default()
    };
    check_except(
        FwpmProviderAdd0(engine.0, &provider, std::ptr::null_mut()),
        FWP_E_ALREADY_EXISTS,
    )?;
    let mut name = wide("Lumen kill switch");
    let mut provider_key = PROVIDER;
    let sublayer = FWPM_SUBLAYER0 {
        subLayerKey: SUBLAYER,
        displayData: FWPM_DISPLAY_DATA0 {
            name: name.as_mut_ptr(),
            description: std::ptr::null_mut(),
        },
        flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
        providerKey: &mut provider_key,
        weight: SUBLAYER_WEIGHT,
        ..Default::default()
    };
    check_except(
        FwpmSubLayerAdd0(engine.0, &sublayer, std::ptr::null_mut()),
        FWP_E_ALREADY_EXISTS,
    )
}

unsafe fn remove_owner(engine: &Engine) -> Result<()> {
    check_except(
        FwpmSubLayerDeleteByKey0(engine.0, &SUBLAYER),
        FWP_E_SUBLAYER_NOT_FOUND,
    )?;
    check_except(
        FwpmProviderDeleteByKey0(engine.0, &PROVIDER),
        FWP_E_PROVIDER_NOT_FOUND,
    )
}

/// The programs the installed filters hold. Every filter lists the same ones;
/// this reads the IPv4 connect block.
fn installed_ids(engine: &Engine) -> Vec<AppId> {
    let key = filter_key(0, KINDS.len() - 1);
    let mut filter: *mut FWPM_FILTER0 = std::ptr::null_mut();
    let status = unsafe { FwpmFilterGetByKey0(engine.0, &key, &mut filter) };
    if filter.is_null() {
        return Vec::new();
    }
    let mut ids = Vec::new();
    unsafe {
        let count = (*filter).numFilterConditions as usize;
        if status == 0 && count > 0 && !(*filter).filterCondition.is_null() {
            for condition in std::slice::from_raw_parts((*filter).filterCondition, count) {
                if same_guid(&condition.fieldKey, &FWPM_CONDITION_ALE_APP_ID)
                    && condition.conditionValue.r#type == FWP_BYTE_BLOB_TYPE
                {
                    ids.extend(blob_bytes(condition.conditionValue.Anonymous.byteBlob));
                }
            }
        }
        let mut memory = filter as *mut std::ffi::c_void;
        FwpmFreeMemory0(&mut memory);
    }
    ids
}

/// Replace every filter with ones for `ids`; an empty list removes them all.
fn install(engine: &Engine, ids: &[AppId]) -> Result<()> {
    engine.transaction(|| unsafe {
        remove_filters(engine)?;
        if ids.is_empty() {
            return remove_owner(engine);
        }
        add_owner(engine)?;
        for (index, (layer, family)) in LAYERS.iter().enumerate() {
            for (kind_index, kind) in KINDS.iter().enumerate() {
                add_filter(
                    engine,
                    filter_key(index, kind_index),
                    *layer,
                    *family,
                    *kind,
                    ids,
                )?;
            }
        }
        Ok(())
    })
}

/// The identities for `apps`. A program whose file is missing keeps the
/// identity the filters `previous` already hold for its path, if any.
fn identities(
    apps: &[String],
    previous: &[AppId],
    resolve: impl Fn(&str) -> Option<AppId>,
) -> (Vec<AppId>, Vec<String>) {
    let mut ids: Vec<AppId> = Vec::new();
    let mut missing = Vec::new();
    for app in apps {
        let found: Vec<AppId> = match resolve(app) {
            Some(id) => vec![id],
            None => {
                missing.push(app.clone());
                let tail = path_tail(app);
                previous
                    .iter()
                    .filter(|id| tail.is_some() && id_tail(id) == tail)
                    .cloned()
                    .collect()
            }
        };
        for id in found {
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    (ids, missing)
}

/// Replace the filters with ones for `apps` (already validated). Needs
/// administrator rights. Returns the programs whose file is missing: each
/// keeps the filter it had (see the module notes); one that had none gets
/// none, since Windows cannot name a file that is not there. An empty list
/// removes every filter.
pub fn apply(apps: &[String]) -> Result<Vec<String>> {
    let engine = Engine::open()?;
    let previous = if apps.is_empty() {
        Vec::new()
    } else {
        installed_ids(&engine)
    };
    let (ids, missing) = identities(apps, &previous, app_id);
    install(&engine, &ids)?;
    log::info!(
        "Kill switch filters {} ({} programs, {} missing)",
        if ids.is_empty() {
            "removed"
        } else {
            "installed"
        },
        ids.len(),
        missing.len()
    );
    Ok(missing)
}

/// Remove every kill switch filter; run by the uninstaller.
pub fn clear() -> Result<()> {
    apply(&[]).map(|_| ())
}

/// Whether the block filter is in place: `None` when Windows does not let this
/// process read filters.
pub fn installed() -> Option<bool> {
    let engine = Engine::open().ok()?;
    let mut filter: *mut FWPM_FILTER0 = std::ptr::null_mut();
    let key = filter_key(0, KINDS.len() - 1);
    let status = unsafe { FwpmFilterGetByKey0(engine.0, &key, &mut filter) };
    if !filter.is_null() {
        let mut memory = filter as *mut std::ffi::c_void;
        unsafe { FwpmFreeMemory0(&mut memory) };
    }
    match status {
        0 => Some(true),
        status if status == FWP_E_FILTER_NOT_FOUND as u32 => Some(false),
        _ => None,
    }
}

// Service side ------------------------------------------------------------------

use super::kill_switch_guard::{self, GuardConfig, GuardSnapshot};

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Request {
    /// Replace the filters and guard settings with ones for these programs.
    Apply {
        apps: Vec<String>,
        #[serde(default)]
        freeze_processes: bool,
        #[serde(default)]
        block_launch: bool,
        #[serde(default)]
        geo_check: bool,
        #[serde(default)]
        blocked_countries: Vec<String>,
    },
    /// Only tell whether Windows holds the filters and the live guard state.
    Status,
    /// Immediately unlock every file, resume every process, and clear WFP filters.
    EmergencyUnlock,
}

#[derive(serde::Serialize, serde::Deserialize, Debug, PartialEq)]
#[serde(tag = "result", rename_all = "camelCase", deny_unknown_fields)]
enum Reply {
    Applied {
        missing: Vec<String>,
        active: Option<bool>,
        #[serde(default)]
        guard: GuardSnapshot,
    },
    Status {
        active: Option<bool>,
        #[serde(default)]
        guard: GuardSnapshot,
    },
    Unlocked,
    Invalid,
    Failed,
}

/// One kill switch request on an authenticated service pipe. `client` is the
/// Lumen executable that asked; it is never blocked.
pub(super) async fn serve<P: AsyncRead + AsyncWrite + Unpin>(
    pipe: &mut P,
    client: &Path,
) -> Result<()> {
    let bytes = tokio::time::timeout(Duration::from_secs(15), super::helper::read_frame(pipe))
        .await
        .map_err(|_| failed())??;
    let request: Request = serde_json::from_slice(&bytes).map_err(|_| failed())?;
    let mut protected = vec![client.to_path_buf()];
    protected.extend(std::env::current_exe().ok());
    let reply = match request {
        Request::Status => Reply::Status {
            active: tokio::task::spawn_blocking(installed).await.ok().flatten(),
            guard: kill_switch_guard::snapshot(),
        },
        Request::EmergencyUnlock => {
            let ok = tokio::task::spawn_blocking(|| {
                let unlocked = kill_switch_guard::emergency_unlock();
                super::service::set_auto_start(!unlocked);
                let cleared = clear().is_ok();
                unlocked && cleared
            })
            .await
            .unwrap_or(false);
            if ok {
                Reply::Unlocked
            } else {
                Reply::Failed
            }
        }
        Request::Apply {
            apps,
            freeze_processes,
            block_launch,
            geo_check,
            blocked_countries,
        } => match validate(&apps, windows_directory().as_deref(), &protected) {
            Err(_) => Reply::Invalid,
            Ok(apps) => {
                let guard_cfg = GuardConfig {
                    apps: apps.clone(),
                    freeze_processes,
                    block_launch,
                    geo_check,
                    blocked_countries,
                };
                match tokio::task::spawn_blocking(move || {
                    let result = apply(&apps).map(|missing| (missing, installed()));
                    if result.is_ok() {
                        if !kill_switch_guard::update(guard_cfg) {
                            return Err(failed());
                        }
                        super::service::set_auto_start(kill_switch_guard::is_active());
                    }
                    result
                })
                .await
                {
                    Ok(Ok((missing, active))) => Reply::Applied {
                        missing,
                        active,
                        guard: kill_switch_guard::snapshot(),
                    },
                    _ => Reply::Failed,
                }
            }
        },
    };
    let bytes = serde_json::to_vec(&reply).map_err(|_| failed())?;
    super::helper::write_frame(pipe, &bytes).await
}

// Lumen side --------------------------------------------------------------------

/// Options sent from Lumen to the service alongside the target executable list.
#[derive(Clone, Debug, Default)]
pub struct ApplyOptions {
    pub freeze_processes: bool,
    pub block_launch: bool,
    pub geo_check: bool,
    pub blocked_countries: Vec<String>,
}

/// What the service did with a list.
pub struct Applied {
    /// The programs whose file was not found.
    pub missing: Vec<String>,
    /// Whether Windows now holds filters; `None` when the service could not tell.
    pub active: Option<bool>,
    /// Live state of the application guard daemon.
    pub guard: GuardSnapshot,
}

/// Full status returned by `status()`.
pub struct StatusInfo {
    pub active: Option<bool>,
    pub guard: GuardSnapshot,
}

/// Send one request to the Lumen Tunnel service. With `install`, a missing or
/// outdated service is installed first, which asks for administrator
/// permission once.
async fn exchange(request: &Request, install: bool) -> Result<Reply> {
    use super::service::{Opened, KIND_KILL_SWITCH};
    let mut opened = super::service::open(KIND_KILL_SWITCH).await;
    if install && matches!(opened, Opened::Install) {
        match super::service::install_elevated().await {
            Ok(()) => opened = super::service::open(KIND_KILL_SWITCH).await,
            Err(error) if error.code == "PERMISSION_DENIED" => return Err(error),
            Err(error) => {
                log::warn!("Tunnel service installation failed: {}", error.message);
                return Err(unavailable());
            }
        }
    }
    let Opened::Ready(mut pipe) = opened else {
        return Err(unavailable());
    };
    let bytes = serde_json::to_vec(request).map_err(|_| failed())?;
    super::helper::write_frame(&mut pipe, &bytes).await?;
    let bytes = tokio::time::timeout(
        Duration::from_secs(30),
        super::helper::read_frame(&mut pipe),
    )
    .await
    .map_err(|_| failed())??;
    serde_json::from_slice(&bytes).map_err(|_| failed())
}

/// Ask the Lumen Tunnel service to install filters and configure the guard for
/// `apps` (an empty list removes them); see `exchange` for `install`.
pub async fn request(apps: Vec<String>, options: ApplyOptions, install: bool) -> Result<Applied> {
    match exchange(
        &Request::Apply {
            apps,
            freeze_processes: options.freeze_processes,
            block_launch: options.block_launch,
            geo_check: options.geo_check,
            blocked_countries: options.blocked_countries,
        },
        install,
    )
    .await?
    {
        Reply::Applied {
            missing,
            active,
            guard,
        } => Ok(Applied {
            missing,
            active,
            guard,
        }),
        Reply::Invalid => Err(invalid("This program cannot be blocked")),
        Reply::Status { .. } | Reply::Unlocked | Reply::Failed => Err(failed()),
    }
}

/// Whether Windows holds the filters and the live guard status, as the service
/// sees them: Lumen itself may not read them.
pub async fn status() -> Option<StatusInfo> {
    match exchange(&Request::Status, false).await {
        Ok(Reply::Status { active, guard }) => Some(StatusInfo { active, guard }),
        _ => None,
    }
}

/// Ask the service to immediately unlock all files, resume all frozen
/// processes, and clear WFP filters.
pub async fn emergency_unlock() -> Result<()> {
    match exchange(&Request::EmergencyUnlock, false).await? {
        Reply::Unlocked => Ok(()),
        _ => Err(failed()),
    }
}

/// `--lumen-clear-kill-switch` and `--lumen-unlock-kill-switch`: unlock every
/// locked file, resume every frozen process, and remove all WFP filters.
/// 0 when they are gone.
pub fn clear_through_service() -> i32 {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return 1;
    };
    match runtime.block_on(emergency_unlock()) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

/// For tests that install real filters: puts back the ones the machine had.
#[cfg(test)]
pub(crate) struct Restore(Vec<AppId>);

#[cfg(test)]
impl Restore {
    pub(crate) fn take() -> Self {
        Self(installed_ids(&Engine::open().expect("an elevated shell")))
    }
}

#[cfg(test)]
impl Drop for Restore {
    fn drop(&mut self) {
        let restored = Engine::open().and_then(|engine| install(&engine, &self.0));
        if restored.is_err() {
            eprintln!("The kill switch filters this machine had were not restored");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn checked(values: &[&str]) -> Result<Vec<String>> {
        validate(
            &apps(values),
            Some(Path::new(r"C:\Windows")),
            &[PathBuf::from(r"C:\Users\me\AppData\Local\Lumen\Lumen.exe")],
        )
    }

    #[test]
    fn keeps_absolute_programs_once() {
        assert_eq!(
            checked(&[
                r"C:\Program Files\App\app.exe",
                r"c:\program files\app\APP.EXE",
                r" D:\Games\game.exe ",
            ])
            .unwrap(),
            apps(&[r"C:\Program Files\App\app.exe", r"D:\Games\game.exe"])
        );
    }

    #[test]
    fn refuses_what_is_not_a_program_path() {
        for value in [
            "app.exe",
            r"Games\app.exe",
            r"C:\Program Files\App\app.dll",
            r"C:\Program Files\App",
            "",
            "C:\\Program Files\\App\\a\npp.exe",
        ] {
            assert!(checked(&[value]).is_err(), "{value:?}");
        }
    }

    #[test]
    fn refuses_windows_lumen_and_the_core() {
        for value in [
            r"C:\Windows\System32\svchost.exe",
            r"\\?\C:\Windows\System32\svchost.exe",
            r"c:/windows/explorer.exe",
            r"C:\Program Files\..\Windows\System32\svchost.exe",
            r"C:\Users\me\AppData\Local\Lumen\lumen.exe",
            r"\\?\C:\Users\me\AppData\Local\Lumen\lumen.exe",
            r"C:\ProgramData\Lumen\core\26.9.9\xray.exe",
        ] {
            assert!(checked(&[value]).is_err(), "{value:?}");
        }
        // A folder that only starts like the Windows folder is not inside it.
        assert!(checked(&[r"C:\WindowsApps\tool.exe"]).is_ok());
    }

    #[test]
    fn bounds_the_list() {
        let many: Vec<String> = (0..=MAX_APPS)
            .map(|index| format!(r"C:\Apps\app{index}.exe"))
            .collect();
        assert!(validate(&many, None, &[]).is_err());
        assert!(validate(&many[..MAX_APPS], None, &[]).is_ok());
    }

    /// An identity as Windows builds it, for tests that cannot ask Windows.
    fn id(path: &str) -> AppId {
        path.encode_utf16()
            .chain(Some(0))
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    #[test]
    fn tails_ignore_the_volume() {
        assert_eq!(
            path_tail(r"D:\Games\Game.exe").as_deref(),
            Some(r"\games\game.exe")
        );
        assert_eq!(
            path_tail(r"\\?\d:/Games/Game.exe").as_deref(),
            Some(r"\games\game.exe")
        );
        assert_eq!(path_tail(r"\\server\share\game.exe"), None);
        assert_eq!(
            id_tail(&id(r"\device\harddiskvolume7\games\game.exe")).as_deref(),
            Some(r"\games\game.exe")
        );
        assert_eq!(id_tail(&id(r"\games\game.exe")), None);
        assert_eq!(id_tail(&[0x41]), None);
    }

    /// A listed program whose file is gone keeps the identity the filters hold
    /// for its path; a program no longer listed loses its own.
    #[test]
    fn a_missing_program_keeps_its_identity() {
        let previous = [
            id(r"\device\harddiskvolume7\games\game.exe"),
            id(r"\device\harddiskvolume4\apps\old.exe"),
        ];
        let resolve = |path: &str| {
            (path == r"C:\Apps\app.exe").then(|| id(r"\device\harddiskvolume4\apps\app.exe"))
        };
        let (ids, missing) = identities(
            &apps(&[r"C:\Apps\app.exe", r"D:\Games\game.exe", r"E:\New\new.exe"]),
            &previous,
            resolve,
        );
        assert_eq!(
            ids,
            vec![
                id(r"\device\harddiskvolume4\apps\app.exe"),
                id(r"\device\harddiskvolume7\games\game.exe"),
            ]
        );
        assert_eq!(missing, apps(&[r"D:\Games\game.exe", r"E:\New\new.exe"]));
        let (ids, _) = identities(&apps(&[]), &previous, resolve);
        assert!(ids.is_empty());
    }

    fn value(key: GUID) -> u128 {
        (u128::from(key.data1) << 96)
            | (u128::from(key.data2) << 80)
            | (u128::from(key.data3) << 64)
            | u128::from(u64::from_be_bytes(key.data4))
    }

    #[test]
    fn filter_keys_are_distinct_and_stable() {
        let mut keys = Vec::new();
        for layer in 0..LAYERS.len() {
            for kind in 0..KINDS.len() {
                keys.push(value(filter_key(layer, kind)));
            }
        }
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), LAYERS.len() * KINDS.len());
        assert_eq!(value(filter_key(0, 0)), FILTER_BASE);
        assert!(keys
            .iter()
            .all(|key| *key != value(PROVIDER) && *key != value(SUBLAYER)));
    }

    #[test]
    fn masks_are_in_wfp_order() {
        let mask = v4_mask((Ipv4Addr::new(172, 16, 0, 0), 12));
        assert_eq!(mask.addr, 0xAC10_0000);
        assert_eq!(mask.mask, 0xFFF0_0000);
        assert_eq!(v4_mask((Ipv4Addr::BROADCAST, 32)).mask, u32::MAX);
        let mask = v6_mask(TUNNEL_V6);
        assert_eq!(mask.addr[..6], [0xfd, 0x42, 0x6c, 0x75, 0x6d, 0x65]);
        assert_eq!(mask.prefixLength, 126);
    }

    /// Every permit matches its own family only; the block has no address.
    #[test]
    fn ranges_follow_the_layer_family() {
        for (_, family) in LAYERS {
            for kind in KINDS {
                let (v4, v6) = ranges(kind, family);
                match family {
                    Family::V4 => assert!(v6.is_empty()),
                    Family::V6 => assert!(v4.is_empty()),
                }
                let has_ranges = !v4.is_empty() || !v6.is_empty();
                assert_eq!(has_ranges, matches!(kind, Kind::Local | Kind::Tunnel));
            }
        }
    }

    /// The tunnel permit must cover the addresses Xray gives LumenTun.
    #[test]
    fn tunnel_ranges_cover_the_tun_gateway() {
        let repo = crate::storage::repository::Repository {
            nodes: vec![
                crate::subscription::uri::parse("socks5://example.com:1080", "sub").unwrap(),
            ],
            ..Default::default()
        };
        let id = repo.nodes[0].id.clone();
        let config = crate::xray::config::build(&repo, &id, 10808, 10809, true).unwrap();
        let config = serde_json::to_value(config).unwrap();
        let tun = config["inbounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|inbound| inbound["protocol"] == "tun")
            .unwrap();
        let gateways = tun["settings"]["gateway"].as_array().unwrap();
        assert_eq!(gateways.len(), 2);
        for gateway in gateways {
            let (address, prefix) = gateway.as_str().unwrap().split_once('/').unwrap();
            let prefix: u8 = prefix.parse().unwrap();
            match address.parse::<std::net::IpAddr>().unwrap() {
                std::net::IpAddr::V4(address) => {
                    let range = v4_mask(TUNNEL_V4);
                    assert_eq!(u32::from(address) & range.mask, range.addr);
                    assert!(prefix >= TUNNEL_V4.1);
                }
                std::net::IpAddr::V6(address) => {
                    let network = u128::from(TUNNEL_V6.0);
                    let mask = u128::MAX << (128 - u32::from(TUNNEL_V6.1));
                    assert_eq!(u128::from(address) & mask, network);
                    assert!(prefix >= TUNNEL_V6.1);
                }
            }
        }
    }

    #[test]
    fn replies_round_trip() {
        for reply in [
            Reply::Applied {
                missing: apps(&[r"C:\Gone\app.exe"]),
                active: Some(true),
                guard: GuardSnapshot {
                    state: "blocked".into(),
                    country: Some("RU".into()),
                    frozen_count: 2,
                    locked_count: 3,
                },
            },
            Reply::Status {
                active: None,
                guard: GuardSnapshot::default(),
            },
            Reply::Unlocked,
            Reply::Invalid,
            Reply::Failed,
        ] {
            let bytes = serde_json::to_vec(&reply).unwrap();
            assert_eq!(serde_json::from_slice::<Reply>(&bytes).unwrap(), reply);
        }
    }

    /// The service checks the list itself and answers on the same pipe; an
    /// invalid list never reaches Windows.
    #[tokio::test]
    async fn service_refuses_an_invalid_list() {
        use super::super::helper::{read_frame, write_frame};
        let client = Path::new(r"C:\Lumen\Lumen.exe");
        for list in [&["app.exe"][..], &[r"C:\Lumen\Lumen.exe"][..]] {
            let (mut lumen, mut service) = tokio::io::duplex(64 * 1024);
            let request = serde_json::to_vec(&Request::Apply {
                apps: apps(list),
                freeze_processes: true,
                block_launch: true,
                geo_check: true,
                blocked_countries: vec!["RU".into()],
            })
            .unwrap();
            write_frame(&mut lumen, &request).await.unwrap();
            serve(&mut service, client).await.unwrap();
            let reply = read_frame(&mut lumen).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Reply>(&reply).unwrap(),
                Reply::Invalid,
                "{list:?}"
            );
        }
    }

    /// A status request changes nothing and is answered with the state only.
    #[tokio::test]
    async fn service_answers_a_status_request() {
        use super::super::helper::{read_frame, write_frame};
        let (mut lumen, mut service) = tokio::io::duplex(64 * 1024);
        let request = serde_json::to_vec(&Request::Status).unwrap();
        write_frame(&mut lumen, &request).await.unwrap();
        serve(&mut service, Path::new(r"C:\Lumen\Lumen.exe"))
            .await
            .unwrap();
        let reply = read_frame(&mut lumen).await.unwrap();
        assert!(matches!(
            serde_json::from_slice::<Reply>(&reply).unwrap(),
            Reply::Status { .. }
        ));
    }

    /// Installs real filters for a copy of curl and removes them. Needs an
    /// elevated shell and internet access:
    /// `cargo test kill_switch_blocks_a_listed_program -- --ignored`
    ///
    /// While Lumen is connected in TUN mode, set `LUMEN_PHYSICAL_IP` to the
    /// physical adapter's IPv4 address: the copy must keep the internet through
    /// LumenTun and lose it when it binds to that address. Without the variable
    /// the copy must lose the internet outright.
    ///
    /// The kill switch filters the machine had are put back at the end; the
    /// programs on that list are not blocked while the test runs.
    #[test]
    #[ignore]
    fn kill_switch_blocks_a_listed_program() {
        let _restore = Restore::take();
        let physical = std::env::var("LUMEN_PHYSICAL_IP").ok();
        let folder = tempfile::tempdir().unwrap();
        let curl = folder.path().join("curl-kill-switch-test.exe");
        std::fs::copy(r"C:\Windows\System32\curl.exe", &curl).unwrap();
        let run = |url: &str, bind: Option<&str>| {
            let mut command = std::process::Command::new(&curl);
            command.args(["-sS", "-o", "NUL", "--max-time", "8", url]);
            if let Some(address) = bind {
                command.args(["--interface", address]);
            }
            command.status().unwrap().success()
        };
        let internet = "https://www.microsoft.com";
        assert!(run(internet, None), "curl works before the filters");
        if let Some(address) = physical.as_deref() {
            assert!(
                run(internet, Some(address)),
                "curl bypasses LumenTun before the filters"
            );
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::{Read, Write};
            for mut stream in listener.incoming().flatten() {
                let mut buffer = [0u8; 1024];
                let _ = stream.read(&mut buffer);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
        });
        let path = curl.to_string_lossy().into_owned();
        let missing = apply(&[path.clone(), r"C:\Missing\gone.exe".into()]).unwrap();
        let default_route = run(internet, None);
        let bypass = physical
            .as_deref()
            .map(|address| run(internet, Some(address)));
        let loopback = run(&format!("http://127.0.0.1:{port}/"), None);
        let present = installed();
        // The file is gone while the list is applied again (Lumen starting while
        // a disk is unplugged): the copy is still blocked once it is back.
        let hidden = folder.path().join("curl-kill-switch-test.hidden");
        std::fs::rename(&curl, &hidden).unwrap();
        let gone = apply(std::slice::from_ref(&path));
        std::fs::rename(&hidden, &curl).unwrap();
        let returned = run(internet, physical.as_deref());
        clear().unwrap();
        let restored = run(internet, physical.as_deref());
        assert_eq!(missing, apps(&[r"C:\Missing\gone.exe"]));
        assert_eq!(present, Some(true));
        assert_eq!(gone.unwrap(), vec![path]);
        assert!(!returned, "the program came back unblocked");
        assert_eq!(installed(), Some(false));
        assert!(loopback, "the listed program lost loopback");
        match bypass {
            Some(bypass) => {
                assert!(default_route, "the listed program lost the tunnel");
                assert!(
                    !bypass,
                    "the listed program reached the internet past LumenTun"
                );
            }
            None => assert!(!default_route, "the listed program reached the internet"),
        }
        assert!(restored, "the program stayed blocked after clear");
    }
}
