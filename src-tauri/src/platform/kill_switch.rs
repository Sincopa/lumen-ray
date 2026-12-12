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

pub const MAX_LISTED: usize = 64;
pub const MAX_APPS: usize = 256;
const MAX_PATH_LENGTH: usize = 1024;

const PROVIDER: GUID = GUID::from_u128(0x3d6f8b42_9c1e_4f7a_b5d3_7e2a91c40001);
const SUBLAYER: GUID = GUID::from_u128(0x3d6f8b42_9c1e_4f7a_b5d3_7e2a91c40002);
const FILTER_BASE: u128 = 0x3d6f8b42_9c1e_4f7a_b5d3_7e2a91c40100;
const SUBLAYER_WEIGHT: u16 = 0xFFFF;

pub(crate) const TUNNEL_V4: (Ipv4Addr, u8) = (Ipv4Addr::new(172, 31, 255, 0), 30);
pub(crate) const TUNNEL_V6: (Ipv6Addr, u8) =
    (Ipv6Addr::new(0xfd42, 0x6c75, 0x6d65, 0, 0, 0, 0, 0), 126);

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
const LAYERS: [(GUID, Family); 4] = [
    (FWPM_LAYER_ALE_AUTH_CONNECT_V4, Family::V4),
    (FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4, Family::V4),
    (FWPM_LAYER_ALE_AUTH_CONNECT_V6, Family::V6),
    (FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6, Family::V6),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Loopback,
    Local,
    Tunnel,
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

fn inside(path: &Path, folder: &Path) -> bool {
    let path = lower(path);
    let folder = lower(folder);
    let folder = folder.trim_end_matches('\\');
    path == folder || path.starts_with(&format!("{folder}\\"))
}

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

type AppId = Vec<u8>;

fn same_guid(left: &GUID, right: &GUID) -> bool {
    (left.data1, left.data2, left.data3, left.data4)
        == (right.data1, right.data2, right.data3, right.data4)
}

unsafe fn blob_bytes(blob: *const FWP_BYTE_BLOB) -> Option<AppId> {
    if blob.is_null() || (*blob).data.is_null() || (*blob).size == 0 {
        return None;
    }
    Some(std::slice::from_raw_parts((*blob).data, (*blob).size as usize).to_vec())
}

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

fn path_tail(path: &str) -> Option<String> {
    let path = lower(Path::new(path));
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    let bytes = path.as_bytes();
    (bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\')
        .then(|| path[2..].to_owned())
}

fn id_tail(id: &[u8]) -> Option<String> {
    let units: Vec<u16> = id
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect();
    let text = String::from_utf16(&units).ok()?.to_lowercase();
    let rest = text.trim_end_matches('\0').strip_prefix(r"\device\")?;
    let volume_end = rest.find('\\')?;
    Some(rest[volume_end..].to_owned())
}

fn v4_mask((address, prefix): (Ipv4Addr, u8)) -> FWP_V4_ADDR_AND_MASK {
    FWP_V4_ADDR_AND_MASK {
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

fn ranges(kind: Kind, family: Family) -> (Vec<FWP_V4_ADDR_AND_MASK>, Vec<FWP_V6_ADDR_AND_MASK>) {
    match (kind, family) {
        (Kind::Local, Family::V4) => (LOCAL_V4.map(v4_mask).to_vec(), Vec::new()),
        (Kind::Local, Family::V6) => (Vec::new(), LOCAL_V6.map(v6_mask).to_vec()),
        (Kind::Tunnel, Family::V4) => (vec![v4_mask(TUNNEL_V4)], Vec::new()),
        (Kind::Tunnel, Family::V6) => (Vec::new(), vec![v6_mask(TUNNEL_V6)]),
        _ => (Vec::new(), Vec::new()),
    }
}

unsafe fn add_filter(
    engine: &Engine,
    key: GUID,
    layer: GUID,
    family: Family,
    kind: Kind,
    apps: &[AppId],
) -> Result<()> {
    let (mut v4, mut v6) = ranges(kind, family);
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

pub fn clear() -> Result<()> {
    apply(&[]).map(|_| ())
}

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

use super::kill_switch_guard::{self, GuardConfig, GuardSnapshot};

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
enum Request {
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
    Status,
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

#[derive(Clone, Debug, Default)]
pub struct ApplyOptions {
    pub freeze_processes: bool,
    pub block_launch: bool,
    pub geo_check: bool,
    pub blocked_countries: Vec<String>,
}

pub struct Applied {
    pub missing: Vec<String>,
    pub active: Option<bool>,
    pub guard: GuardSnapshot,
}

pub struct StatusInfo {
    pub active: Option<bool>,
    pub guard: GuardSnapshot,
}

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

pub async fn status() -> Option<StatusInfo> {
    match exchange(&Request::Status, false).await {
        Ok(Reply::Status { active, guard }) => Some(StatusInfo { active, guard }),
        _ => None,
    }
}

pub async fn emergency_unlock() -> Result<()> {
    match exchange(&Request::EmergencyUnlock, false).await? {
        Reply::Unlocked => Ok(()),
        _ => Err(failed()),
    }
}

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
mod tests;
