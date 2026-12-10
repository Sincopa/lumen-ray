//! Application guard running inside the Lumen Tunnel service.
//!
//! Designed for near-zero idle CPU and minimal RAM footprint:
//! - Event-driven via Windows IP Helper (`NotifyIpInterfaceChange`), waking in
//!   <1 ms when `LumenTun` appears or drops instead of polling every second.
//! - Adaptive sleep intervals: infinite sleep when off, 15-30 s when VPN is up
//!   and verified, 2-5 s when blocked (waking instantly on any network event).
//! - Pre-filters `PROCESSENTRY32W.szExeFile` before calling `OpenProcess` /
//!   `QueryFullProcessImageNameW` with a stack buffer, avoiding 99% of syscalls
//!   and heap allocations during process scans.
//! - Caches a single `reqwest::Client` per tunnel IPv4 address (no repeated OS
//!   root-cert loads) and drops it as soon as the tunnel goes down.
use crate::platform::{kill_switch::TUNNEL_V4, kill_switch_scope::lower};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};
use tokio::sync::{watch, Notify};
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_BUFFER_OVERFLOW, FILETIME, HANDLE, INVALID_HANDLE_VALUE, NO_ERROR},
    NetworkManagement::{
        IpHelper::{
            CancelMibChangeNotify2, GetAdaptersAddresses, NotifyIpInterfaceChange,
            GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER, GAA_FLAG_SKIP_MULTICAST,
            IP_ADAPTER_ADDRESSES_LH, MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE,
        },
        Ndis::IfOperStatusUp,
    },
    Networking::WinSock::{AF_INET, SOCKADDR_IN},
    System::{
        Com::CoTaskMemFree,
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
        LibraryLoader::{GetModuleHandleW, GetProcAddress},
        Threading::{
            GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, CREATE_NO_WINDOW,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SUSPEND_RESUME,
        },
    },
    UI::Shell::{FOLDERID_ProgramData, SHGetKnownFolderPath},
};

const STATE_DIR: &str = "Lumen";
const STATE_FILE: &str = "kill_switch_guard.json";
const GEO_TTL: Duration = Duration::from_secs(15);
const GEO_STALE: Duration = Duration::from_secs(15);
const GEO_TIMEOUT: Duration = Duration::from_secs(3);
const CHECKING_INTERVAL: Duration = Duration::from_secs(2);
const BLOCKED_FREEZE_ONLY_INTERVAL: Duration = Duration::from_secs(2);
const BLOCKED_LOCKED_INTERVAL: Duration = Duration::from_secs(5);
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const CLOUDFLARE_TRACE_URL: &str = "https://1.1.1.1/cdn-cgi/trace";

/// Configuration pushed from Lumen to the service.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardConfig {
    /// Full validated `.exe` paths to guard (listed apps + versions + folder exes).
    #[serde(default)]
    pub apps: Vec<String>,
    #[serde(default)]
    pub freeze_processes: bool,
    #[serde(default)]
    pub block_launch: bool,
    #[serde(default)]
    pub geo_check: bool,
    #[serde(default)]
    pub blocked_countries: Vec<String>,
}

impl GuardConfig {
    pub fn is_active(&self) -> bool {
        !self.apps.is_empty() && (self.freeze_processes || self.block_launch)
    }
}

/// Persisted on disk in `C:\ProgramData\Lumen\kill_switch_guard.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardState {
    #[serde(default)]
    pub config: GuardConfig,
    /// Exact paths currently carrying an `icacls /deny *S-1-1-0:(X)` ACE.
    #[serde(default)]
    pub locked_files: Vec<String>,
}

/// Live status reported back to Lumen UI.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GuardSnapshot {
    /// `"off" | "allowed" | "checking" | "blocked"`
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    pub frozen_count: usize,
    pub locked_count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    Off,
    Allowed,
    Checking,
    Blocked,
}

impl Verdict {
    fn as_str(self) -> &'static str {
        match self {
            Verdict::Off => "off",
            Verdict::Allowed => "allowed",
            Verdict::Checking => "checking",
            Verdict::Blocked => "blocked",
        }
    }
}

#[derive(Default)]
struct GeoCache {
    tunnel_ip: Option<Ipv4Addr>,
    /// Reused across geo checks on the same tunnel IP to avoid reloading TLS
    /// root certificates on every check; dropped when the tunnel goes down.
    client: Option<reqwest::Client>,
    country: Option<String>,
    checked_at: Option<Instant>,
    /// When we first started failing on the current tunnel without a fresh answer.
    failing_since: Option<Instant>,
}

struct Runtime {
    state: GuardState,
    /// Processes we suspended: `pid -> creation_time` (prevents PID-reuse bugs
    /// and prevents double-suspending with `NtSuspendProcess`).
    frozen: HashMap<u32, u64>,
    verdict: Verdict,
    country: Option<String>,
    geo: GeoCache,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            state: GuardState::default(),
            frozen: HashMap::new(),
            verdict: Verdict::Off,
            country: None,
            geo: GeoCache::default(),
        }
    }
}

static RUNTIME: OnceLock<Mutex<Runtime>> = OnceLock::new();
static WAKE: OnceLock<Notify> = OnceLock::new();

fn runtime() -> &'static Mutex<Runtime> {
    RUNTIME.get_or_init(|| Mutex::new(Runtime::default()))
}

fn wake() -> &'static Notify {
    WAKE.get_or_init(Notify::new)
}

/// Normalize country codes to unique, uppercase 2-letter ISO codes.
pub fn normalize_countries(list: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in list {
        let code = item.trim().to_ascii_uppercase();
        if code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic()) && !out.contains(&code)
        {
            out.push(code);
        }
    }
    out
}

fn program_data() -> Option<PathBuf> {
    unsafe {
        let mut path = std::ptr::null_mut();
        if SHGetKnownFolderPath(&FOLDERID_ProgramData, 0, std::ptr::null_mut(), &mut path) != 0 {
            CoTaskMemFree(path as _);
            return None;
        }
        let mut length = 0;
        while *path.add(length) != 0 {
            length += 1;
        }
        let value = String::from_utf16_lossy(std::slice::from_raw_parts(path, length));
        CoTaskMemFree(path as _);
        Some(PathBuf::from(value))
    }
}

fn state_path() -> Option<PathBuf> {
    Some(program_data()?.join(STATE_DIR).join(STATE_FILE))
}

fn load_state_from(path: &Path) -> GuardState {
    let Ok(bytes) = std::fs::read(path) else {
        return GuardState::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

fn save_state_to(path: &Path, state: &GuardState) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(bytes) = serde_json::to_vec_pretty(state) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::write(path, &bytes);
        let _ = std::fs::remove_file(&tmp);
    }
}

fn save_persisted(state: &GuardState) {
    if let Some(path) = state_path() {
        save_state_to(&path, state);
    }
}

// Kernel interface-change notification ---------------------------------------

unsafe extern "system" fn on_interface_change(
    _: *const core::ffi::c_void,
    _: *const MIB_IPINTERFACE_ROW,
    _: MIB_NOTIFICATION_TYPE,
) {
    wake().notify_one();
}

struct InterfaceWatch(HANDLE);
unsafe impl Send for InterfaceWatch {}

impl InterfaceWatch {
    fn new() -> Self {
        let mut handle = std::ptr::null_mut();
        let status = unsafe {
            NotifyIpInterfaceChange(
                AF_INET,
                Some(on_interface_change),
                std::ptr::null(),
                false,
                &mut handle,
            )
        };
        if status != 0 {
            log::warn!("Kill switch guard: NotifyIpInterfaceChange failed ({status})");
        }
        Self(handle)
    }
}

impl Drop for InterfaceWatch {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CancelMibChangeNotify2(self.0);
            }
        }
    }
}

// NtSuspendProcess / NtResumeProcess -----------------------------------------

type NtProcessFn = unsafe extern "system" fn(HANDLE) -> i32;

struct NtProcessApi {
    suspend: Option<NtProcessFn>,
    resume: Option<NtProcessFn>,
}

static NT_API: OnceLock<NtProcessApi> = OnceLock::new();

fn nt_api() -> &'static NtProcessApi {
    NT_API.get_or_init(|| unsafe {
        let module_name: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        let module = GetModuleHandleW(module_name.as_ptr());
        if module.is_null() {
            return NtProcessApi {
                suspend: None,
                resume: None,
            };
        }
        let suspend = GetProcAddress(module, c"NtSuspendProcess".as_ptr().cast())
            .map(|f| std::mem::transmute::<_, NtProcessFn>(f));
        let resume = GetProcAddress(module, c"NtResumeProcess".as_ptr().cast())
            .map(|f| std::mem::transmute::<_, NtProcessFn>(f));
        NtProcessApi { suspend, resume }
    })
}

fn suspend_pid(pid: u32) -> bool {
    let Some(func) = nt_api().suspend else {
        return false;
    };
    unsafe {
        let handle = OpenProcess(PROCESS_SUSPEND_RESUME, 0, pid);
        if handle.is_null() {
            return false;
        }
        let status = func(handle);
        CloseHandle(handle);
        status == 0
    }
}

/// Resume `pid` only if it is still the same process instance (`created` matches),
/// without scanning all processes in the system.
fn resume_pid_checked(pid: u32, expected_created: u64) -> bool {
    let Some(func) = nt_api().resume else {
        return false;
    };
    unsafe {
        let handle = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SUSPEND_RESUME,
            0,
            pid,
        );
        if handle.is_null() {
            return false;
        }
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        let same = GetProcessTimes(handle, created, exited, kernel, user) != 0
            && ((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
                == expected_created;
        let resumed = same && func(handle) == 0;
        CloseHandle(handle);
        resumed
    }
}

/// Query full path + creation time for a single PID using a small stack buffer.
fn query_pid_info(pid: u32) -> Option<(String, u64)> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut stack_buf = [0u16; 512];
        let mut size = stack_buf.len() as u32;
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        let ok = QueryFullProcessImageNameW(handle, 0, stack_buf.as_mut_ptr(), &mut size) != 0
            && GetProcessTimes(handle, created, exited, kernel, user) != 0;
        let info = if ok {
            let created_ts =
                (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime);
            Some((
                String::from_utf16_lossy(&stack_buf[..size as usize]),
                created_ts,
            ))
        } else {
            None
        };
        CloseHandle(handle);
        info
    }
}

/// Fast process scan: pre-filters by `PROCESSENTRY32W.szExeFile` before opening
/// any process handle or querying full paths.
fn matching_processes(target_paths: &HashSet<String>, target_names: &HashSet<String>) -> Vec<(u32, u64, String)> {
    let own_pid = std::process::id();
    let mut found = Vec::new();
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of_val(&entry) as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            let pid = entry.th32ProcessID;
            if pid != own_pid {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let exe_name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
                if target_names.contains(&exe_name) {
                    if let Some((path, created)) = query_pid_info(pid) {
                        if target_paths.contains(&lower(&path)) {
                            found.push((pid, created, path));
                        }
                    }
                }
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    found
}

// Launch lock via icacls.exe -------------------------------------------------

fn icacls_exe() -> PathBuf {
    crate::platform::kill_switch::windows_directory()
        .map(|win| win.join("System32").join("icacls.exe"))
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32\icacls.exe"))
}

fn icacls_deny_execute(path: &str) -> bool {
    if !Path::new(path).is_file() {
        return false;
    }
    std::process::Command::new(icacls_exe())
        .args([path, "/deny", "*S-1-1-0:(X)"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|out| out.status.success())
}

fn icacls_remove_deny(path: &str) -> bool {
    if !Path::new(path).is_file() {
        return true;
    }
    std::process::Command::new(icacls_exe())
        .args([path, "/remove:d", "*S-1-1-0"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|out| out.status.success())
}

// Tunnel & Geo-check ---------------------------------------------------------

fn in_v4_subnet(ip: Ipv4Addr, (net, prefix): (Ipv4Addr, u8)) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix))
    };
    (u32::from(ip) & mask) == (u32::from(net) & mask)
}

/// Returns the IPv4 address of the active `LumenTun` adapter if it is up.
pub fn tunnel_ipv4() -> Option<Ipv4Addr> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    let mut buffer = vec![0u8; size as usize];
    for _ in 0..3 {
        let status = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                flags,
                std::ptr::null_mut(),
                buffer.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut size,
            )
        };
        if status == ERROR_BUFFER_OVERFLOW {
            buffer.resize(size as usize, 0);
            continue;
        }
        if status != NO_ERROR {
            return None;
        }
        let mut current = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !current.is_null() {
            let adapter = unsafe { &*current };
            if adapter.OperStatus == IfOperStatusUp {
                let mut unicast = adapter.FirstUnicastAddress;
                while !unicast.is_null() {
                    let addr = unsafe { &*unicast };
                    if !addr.Address.lpSockaddr.is_null() {
                        let sa = unsafe { &*addr.Address.lpSockaddr };
                        if sa.sa_family == AF_INET {
                            let sin = unsafe { &*(addr.Address.lpSockaddr as *const SOCKADDR_IN) };
                            let ip =
                                Ipv4Addr::from(u32::from_be(unsafe { sin.sin_addr.S_un.S_addr }));
                            if in_v4_subnet(ip, TUNNEL_V4) {
                                return Some(ip);
                            }
                        }
                    }
                    unicast = addr.Next;
                }
            }
            current = adapter.Next;
        }
        return None;
    }
    None
}

/// Parse `loc=XX` from Cloudflare's `/cdn-cgi/trace` response.
pub fn parse_cloudflare_trace(body: &str) -> Option<String> {
    for line in body.lines() {
        if let Some(value) = line.strip_prefix("loc=") {
            let code = value.trim().to_ascii_uppercase();
            if code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Some(code);
            }
        }
    }
    None
}

fn build_tunnel_client(local_ip: Ipv4Addr) -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .local_address(IpAddr::V4(local_ip))
        .timeout(GEO_TIMEOUT)
        .pool_max_idle_per_host(0)
        .no_proxy()
        .build()
        .ok()
}

/// Ask Cloudflare for the exit country using a cached client bound strictly to
/// the tunnel's local IP.
async fn fetch_exit_country(client: &reqwest::Client) -> Option<String> {
    let response = client.get(CLOUDFLARE_TRACE_URL).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.text().await.ok()?;
    parse_cloudflare_trace(&body)
}

/// Pure decision function for unit testing.
fn evaluate_verdict(
    active: bool,
    tunnel_up: bool,
    geo_check: bool,
    blocked_countries: &[String],
    country: Option<&str>,
    geo_stale: bool,
) -> Verdict {
    if !active {
        return Verdict::Off;
    }
    if !tunnel_up {
        return Verdict::Blocked;
    }
    if !geo_check {
        return Verdict::Allowed;
    }
    if geo_stale {
        return Verdict::Blocked;
    }
    match country {
        Some(code) => {
            if blocked_countries
                .iter()
                .any(|blocked| blocked.eq_ignore_ascii_case(code))
            {
                Verdict::Blocked
            } else {
                Verdict::Allowed
            }
        }
        None => Verdict::Checking,
    }
}

/// Adaptive sleep duration between checks (network events still wake immediately).
fn next_sleep(verdict: Verdict, config: &GuardConfig) -> Option<Duration> {
    match verdict {
        Verdict::Off => None,
        Verdict::Allowed => Some(if config.geo_check {
            GEO_TTL
        } else {
            HEARTBEAT_INTERVAL
        }),
        Verdict::Checking => Some(CHECKING_INTERVAL),
        Verdict::Blocked => Some(if !config.freeze_processes {
            HEARTBEAT_INTERVAL
        } else if config.block_launch {
            BLOCKED_LOCKED_INTERVAL
        } else {
            BLOCKED_FREEZE_ONLY_INTERVAL
        }),
    }
}

// Enforcement helpers --------------------------------------------------------

fn apply_block(targets: &[String], freeze: bool, lock: bool) {
    // 1. Launch lock: persist paths BEFORE calling icacls.
    if lock {
        let to_lock: Vec<String> = {
            let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
            let already: HashSet<String> = rt.state.locked_files.iter().map(|p| lower(p)).collect();
            let new_files: Vec<String> = targets
                .iter()
                .filter(|p| !already.contains(&lower(p)) && Path::new(p).is_file())
                .cloned()
                .collect();
            if !new_files.is_empty() {
                rt.state.locked_files.extend(new_files.iter().cloned());
                save_persisted(&rt.state);
            }
            new_files
        };
        if !to_lock.is_empty() {
            let mut failed = HashSet::new();
            for path in &to_lock {
                if !icacls_deny_execute(path) {
                    failed.insert(lower(path));
                }
            }
            if !failed.is_empty() {
                let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
                rt.state
                    .locked_files
                    .retain(|p| !failed.contains(&lower(p)));
                save_persisted(&rt.state);
            }
        }
    } else {
        unlock_all_locked();
    }

    // 2. Process freeze: pre-filtered by executable filename.
    if freeze {
        let target_paths: HashSet<String> = targets.iter().map(|p| lower(p)).collect();
        let target_names: HashSet<String> = targets
            .iter()
            .filter_map(|p| Path::new(p).file_name().and_then(|n| n.to_str()))
            .map(|n| n.to_lowercase())
            .collect();
        let matched = matching_processes(&target_paths, &target_names);
        let alive: HashSet<(u32, u64)> = matched.iter().map(|(pid, c, _)| (*pid, *c)).collect();
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        rt.frozen.retain(|pid, created| alive.contains(&(*pid, *created)));
        for (pid, created, path) in matched {
            if rt.frozen.get(&pid) == Some(&created) {
                continue;
            }
            if suspend_pid(pid) {
                log::info!("Kill switch guard froze PID {pid} ({path})");
                rt.frozen.insert(pid, created);
            }
        }
    } else {
        resume_all_frozen();
    }
}

fn unlock_paths(paths: &[String]) {
    for path in paths {
        let _ = icacls_remove_deny(path);
    }
}

fn unlock_all_locked() {
    let locked = {
        let rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        rt.state.locked_files.clone()
    };
    if locked.is_empty() {
        return;
    }
    unlock_paths(&locked);
    let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
    rt.state.locked_files.clear();
    save_persisted(&rt.state);
}

fn resume_all_frozen() {
    let frozen: Vec<(u32, u64)> = {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        rt.frozen.drain().collect()
    };
    for (pid, created) in frozen {
        if resume_pid_checked(pid, created) {
            log::info!("Kill switch guard resumed PID {pid}");
        }
    }
}

/// Unlock and resume any apps that were removed from `new_targets`.
fn release_removed(new_targets: &[String]) {
    let keep: HashSet<String> = new_targets.iter().map(|p| lower(p)).collect();
    let removed_locks: Vec<String> = {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        let (stay, gone): (Vec<_>, Vec<_>) = rt
            .state
            .locked_files
            .drain(..)
            .partition(|p| keep.contains(&lower(p)));
        rt.state.locked_files = stay;
        if !gone.is_empty() {
            save_persisted(&rt.state);
        }
        gone
    };
    if !removed_locks.is_empty() {
        unlock_paths(&removed_locks);
    }

    let snapshot: Vec<(u32, u64)> = {
        let rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        rt.frozen.iter().map(|(&pid, &c)| (pid, c)).collect()
    };
    if snapshot.is_empty() {
        return;
    }
    let mut to_remove = Vec::new();
    for (pid, created) in snapshot {
        match query_pid_info(pid) {
            Some((path, cur_created)) if cur_created == created => {
                if !keep.contains(&lower(&path)) {
                    let _ = resume_pid_checked(pid, created);
                    to_remove.push(pid);
                }
            }
            _ => to_remove.push(pid),
        }
    }
    if !to_remove.is_empty() {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        for pid in to_remove {
            rt.frozen.remove(&pid);
        }
    }
}

// Public API -----------------------------------------------------------------

/// Whether the guard watchdog requires the service to stay running.
pub fn is_active() -> bool {
    let rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
    rt.state.config.is_active()
}

/// Load persisted guard state from disk (called when the service starts).
pub fn init_from_disk() {
    let loaded = state_path().map(|p| load_state_from(&p)).unwrap_or_default();
    let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
    rt.state = loaded;
    if !rt.state.config.is_active() {
        rt.verdict = Verdict::Off;
    }
}

/// Update guard configuration from an IPC request.
pub fn update(mut config: GuardConfig) {
    config.blocked_countries = normalize_countries(&config.blocked_countries);
    let was_active = {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        let prev = rt.state.config.is_active();
        rt.state.config = config.clone();
        save_persisted(&rt.state);
        if !config.is_active() {
            rt.verdict = Verdict::Off;
            rt.country = None;
            rt.geo = GeoCache::default();
        }
        prev
    };
    if !config.is_active() {
        if was_active {
            unlock_all_locked();
            resume_all_frozen();
        }
    } else {
        release_removed(&config.apps);
        if !config.block_launch {
            unlock_all_locked();
        }
        if !config.freeze_processes {
            resume_all_frozen();
        }
    }
    wake().notify_one();
}

/// Current live snapshot for the Lumen UI.
pub fn snapshot() -> GuardSnapshot {
    let rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
    GuardSnapshot {
        state: rt.verdict.as_str().to_owned(),
        country: rt.country.clone(),
        frozen_count: rt.frozen.len(),
        locked_count: rt.state.locked_files.len(),
    }
}

/// Immediately unlock every locked file, resume every frozen process, and clear
/// the guard config. Safe to call even outside the service (e.g. uninstaller).
pub fn emergency_unlock() {
    let disk_state = state_path().map(|p| load_state_from(&p)).unwrap_or_default();
    let mut to_unlock = disk_state.locked_files;
    for app in &disk_state.config.apps {
        if !to_unlock.iter().any(|p| lower(p) == lower(app)) {
            to_unlock.push(app.clone());
        }
    }
    {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        for locked in &rt.state.locked_files {
            if !to_unlock.iter().any(|p| lower(p) == lower(locked)) {
                to_unlock.push(locked.clone());
            }
        }
        rt.state = GuardState::default();
        rt.verdict = Verdict::Off;
        rt.country = None;
        rt.geo = GeoCache::default();
        save_persisted(&rt.state);
    }
    unlock_paths(&to_unlock);
    resume_all_frozen();
    wake().notify_one();
}

/// Background watchdog task spawned inside `service::serve`.
pub async fn run_watchdog(mut stop: watch::Receiver<bool>) {
    init_from_disk();
    let _net_watch = InterfaceWatch::new();
    loop {
        let sleep_for = step().await;
        match sleep_for {
            Some(duration) => {
                tokio::select! {
                    _ = stop.wait_for(|s| *s) => {
                        resume_all_frozen();
                        break;
                    }
                    _ = wake().notified() => {}
                    _ = tokio::time::sleep(duration) => {}
                }
            }
            // Guard is off: park completely with 0 CPU and 0 allocations until
            // enabled or service stops.
            None => {
                tokio::select! {
                    _ = stop.wait_for(|s| *s) => {
                        resume_all_frozen();
                        break;
                    }
                    _ = wake().notified() => {}
                }
            }
        }
    }
}

async fn step() -> Option<Duration> {
    let config = {
        let rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        rt.state.config.clone()
    };
    if !config.is_active() {
        unlock_all_locked();
        resume_all_frozen();
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        rt.verdict = Verdict::Off;
        rt.country = None;
        rt.geo = GeoCache::default();
        return None;
    }

    let tun_ip = tokio::task::spawn_blocking(tunnel_ipv4)
        .await
        .ok()
        .flatten();

    let (geo_client, prev_country, geo_stale) = {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        match tun_ip {
            None => {
                // Drop cached HTTP client immediately when tunnel is down.
                rt.geo = GeoCache::default();
                (None, None, false)
            }
            Some(ip) if !config.geo_check => {
                rt.geo = GeoCache::default();
                rt.geo.tunnel_ip = Some(ip);
                (None, None, false)
            }
            Some(ip) => {
                if rt.geo.tunnel_ip != Some(ip) {
                    rt.geo = GeoCache {
                        tunnel_ip: Some(ip),
                        client: build_tunnel_client(ip),
                        country: None,
                        checked_at: None,
                        failing_since: None,
                    };
                }
                let due = rt
                    .geo
                    .checked_at
                    .is_none_or(|t| t.elapsed() >= GEO_TTL)
                    || rt.geo.country.is_none();
                let stale = rt
                    .geo
                    .failing_since
                    .is_some_and(|t| t.elapsed() >= GEO_STALE);
                let client = if due {
                    if rt.geo.client.is_none() {
                        rt.geo.client = build_tunnel_client(ip);
                    }
                    rt.geo.client.clone()
                } else {
                    None
                };
                (client, rt.geo.country.clone(), stale)
            }
        }
    };

    let (country, geo_stale) = if let (Some(ip), Some(client)) = (tun_ip, geo_client) {
        match fetch_exit_country(&client).await {
            Some(code) => {
                let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
                if rt.geo.tunnel_ip == Some(ip) {
                    rt.geo.country = Some(code.clone());
                    rt.geo.checked_at = Some(Instant::now());
                    rt.geo.failing_since = None;
                }
                (Some(code), false)
            }
            None => {
                let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
                if rt.geo.tunnel_ip == Some(ip) {
                    let since = *rt.geo.failing_since.get_or_insert_with(Instant::now);
                    let stale = since.elapsed() >= GEO_STALE;
                    let kept = if stale { None } else { rt.geo.country.clone() };
                    (kept, stale)
                } else {
                    (None, false)
                }
            }
        }
    } else {
        (prev_country, geo_stale)
    };

    let verdict = evaluate_verdict(
        true,
        tun_ip.is_some(),
        config.geo_check,
        &config.blocked_countries,
        country.as_deref(),
        geo_stale,
    );

    {
        let mut rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        rt.verdict = verdict;
        rt.country = country;
    }

    match verdict {
        Verdict::Allowed | Verdict::Off => {
            let needs_release = {
                let rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
                !rt.state.locked_files.is_empty() || !rt.frozen.is_empty()
            };
            if needs_release {
                tokio::task::spawn_blocking(|| {
                    unlock_all_locked();
                    resume_all_frozen();
                })
                .await
                .ok();
            }
        }
        // Fail-closed: both `Checking` (before first valid country answer) and
        // `Blocked` keep apps locked and frozen until a valid exit is confirmed.
        Verdict::Checking | Verdict::Blocked => {
            let apps = config.apps.clone();
            let freeze = config.freeze_processes;
            let lock = config.block_launch;
            tokio::task::spawn_blocking(move || apply_block(&apps, freeze, lock))
                .await
                .ok();
        }
    }

    next_sleep(verdict, &config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_country_codes() {
        let got = normalize_countries(&[
            " ru ".into(),
            "CN".into(),
            "ru".into(),
            "bad".into(),
            "12".into(),
            "by".into(),
        ]);
        assert_eq!(got, vec!["RU", "CN", "BY"]);
    }

    #[test]
    fn parses_cloudflare_trace_country() {
        let body = "fl=123f45\nh=1.1.1.1\nip=1.2.3.4\nloc=NL\ntls=TLSv1.3\n";
        assert_eq!(parse_cloudflare_trace(body).as_deref(), Some("NL"));
        assert_eq!(parse_cloudflare_trace("fl=123\nloc=invalid\n"), None);
        assert_eq!(parse_cloudflare_trace("fl=123\n"), None);
    }

    #[test]
    fn verdict_enforces_fail_closed_geo_and_tunnel() {
        let blocked = vec!["RU".into(), "CN".into()];
        assert_eq!(
            evaluate_verdict(false, false, true, &blocked, None, false),
            Verdict::Off
        );
        assert_eq!(
            evaluate_verdict(true, false, true, &blocked, Some("NL"), false),
            Verdict::Blocked
        );
        assert_eq!(
            evaluate_verdict(true, true, false, &blocked, None, false),
            Verdict::Allowed
        );
        assert_eq!(
            evaluate_verdict(true, true, true, &blocked, None, false),
            Verdict::Checking
        );
        assert_eq!(
            evaluate_verdict(true, true, true, &blocked, Some("RU"), false),
            Verdict::Blocked
        );
        assert_eq!(
            evaluate_verdict(true, true, true, &blocked, Some("NL"), false),
            Verdict::Allowed
        );
        assert_eq!(
            evaluate_verdict(true, true, true, &blocked, Some("NL"), true),
            Verdict::Blocked
        );
    }

    #[test]
    fn adaptive_sleep_avoids_busy_polling() {
        let cfg = GuardConfig {
            apps: vec![r"C:\Apps\Claude\claude.exe".into()],
            freeze_processes: true,
            block_launch: true,
            geo_check: true,
            blocked_countries: vec!["RU".into()],
        };
        assert_eq!(next_sleep(Verdict::Off, &cfg), None);
        assert_eq!(next_sleep(Verdict::Allowed, &cfg), Some(GEO_TTL));
        assert_eq!(next_sleep(Verdict::Blocked, &cfg), Some(BLOCKED_LOCKED_INTERVAL));

        let no_geo = GuardConfig {
            geo_check: false,
            block_launch: false,
            ..cfg
        };
        assert_eq!(next_sleep(Verdict::Allowed, &no_geo), Some(HEARTBEAT_INTERVAL));
        assert_eq!(
            next_sleep(Verdict::Blocked, &no_geo),
            Some(BLOCKED_FREEZE_ONLY_INTERVAL)
        );
    }

    #[test]
    fn guard_state_round_trips_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("guard.json");
        let state = GuardState {
            config: GuardConfig {
                apps: vec![r"C:\Apps\Claude\claude.exe".into()],
                freeze_processes: true,
                block_launch: true,
                geo_check: true,
                blocked_countries: vec!["RU".into(), "CN".into()],
            },
            locked_files: vec![r"C:\Apps\Claude\claude.exe".into()],
        };
        save_state_to(&file, &state);
        assert_eq!(load_state_from(&file), state);
    }
}
