use crate::{
    domain::errors::{BackendError, Result},
    storage::repository::Repository,
};
use std::{
    os::windows::io::AsRawHandle,
    pin::Pin,
    task::{Context, Poll},
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf},
    net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{
        Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PeekNamedPipe},
        Threading::{
            GetProcessId, OpenProcess, QueryFullProcessImageNameW, WaitForSingleObject,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
    UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW},
};
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartTunnel {
    pub core_version: String,
    pub repository: Repository,
    pub selected: String,
    pub proxy_port: u16,
    pub metrics_port: u16,
}
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StartRequest {
    tunnel: StartTunnel,
    geo: crate::xray::geo::GeoDatabaseMetadata,
    standby: bool,
}

#[derive(Debug, PartialEq, Eq)]
struct RuntimeKey {
    core_version: String,
    geoip_sha256: String,
    geosite_sha256: String,
}
impl RuntimeKey {
    fn from_request(request: &StartRequest) -> Self {
        Self {
            core_version: request.tunnel.core_version.clone(),
            geoip_sha256: request.geo.geoip_sha256.clone(),
            geosite_sha256: request.geo.geosite_sha256.clone(),
        }
    }
}

pub(super) struct SessionAssets {
    data: tempfile::TempDir,
    _directory: super::staging::Directory,
    key: RuntimeKey,
    core: Option<std::path::PathBuf>,
}
impl SessionAssets {
    fn new(key: RuntimeKey) -> Result<Self> {
        let directory = super::staging::Directory::create()?;
        let data = tempfile::tempdir_in(directory.path()).map_err(|_| error())?;
        Ok(Self {
            data,
            _directory: directory,
            key,
            core: None,
        })
    }
}
pub struct Helper {
    pipe: Link,
    standby: bool,
}
enum Link {
    Process(NamedPipeServer, ProcessHandle),
    Service(NamedPipeClient),
}
impl Link {
    fn exited(&self) -> bool {
        match self {
            Link::Process(_, process) => unsafe { WaitForSingleObject(process.0, 0) == 0 },
            Link::Service(pipe) => unsafe {
                let mut available = 0;
                PeekNamedPipe(
                    pipe.as_raw_handle() as _,
                    std::ptr::null_mut(),
                    0,
                    std::ptr::null_mut(),
                    &mut available,
                    std::ptr::null_mut(),
                ) == 0
            },
        }
    }
}
impl AsyncRead for Link {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Link::Process(pipe, _) => Pin::new(pipe).poll_read(cx, buf),
            Link::Service(pipe) => Pin::new(pipe).poll_read(cx, buf),
        }
    }
}
impl AsyncWrite for Link {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        match self.get_mut() {
            Link::Process(pipe, _) => Pin::new(pipe).poll_write(cx, buf),
            Link::Service(pipe) => Pin::new(pipe).poll_write(cx, buf),
        }
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Link::Process(pipe, _) => Pin::new(pipe).poll_flush(cx),
            Link::Service(pipe) => Pin::new(pipe).poll_flush(cx),
        }
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Link::Process(pipe, _) => Pin::new(pipe).poll_shutdown(cx),
            Link::Service(pipe) => Pin::new(pipe).poll_shutdown(cx),
        }
    }
}
struct ProcessHandle(HANDLE);
unsafe impl Send for ProcessHandle {}
impl Drop for ProcessHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
impl Helper {
    pub fn is_standby(&self) -> bool {
        self.standby
    }
    pub async fn activate(&mut self) -> Result<()> {
        if !self.standby {
            return Err(error());
        }
        self.pipe.write_u8(1).await.map_err(|_| error())?;
        let reply = tokio::time::timeout(Duration::from_secs(5), self.pipe.read_u8())
            .await
            .map_err(|_| error())?
            .map_err(|_| error())?;
        match reply {
            1 => Ok(()),
            2 => Err(BackendError::new(
                "TUN_ADAPTER_TIMEOUT",
                "Windows did not make the tunnel adapter ready",
            )),
            4 => {
                if let Ok(Ok(bytes)) =
                    tokio::time::timeout(Duration::from_secs(1), read_frame(&mut self.pipe)).await
                {
                    log_route_reason(&bytes);
                }
                Err(BackendError::new(
                    "ROUTING_CONFLICT",
                    "Windows selected a route outside Lumen. Retry or check competing routes",
                ))
            }
            _ => Err(error()),
        }
    }
    pub async fn deactivate(&mut self) -> Result<()> {
        if !self.standby {
            return Err(error());
        }
        self.pipe.write_u8(2).await.map_err(|_| error())?;
        let reply = tokio::time::timeout(Duration::from_secs(5), self.pipe.read_u8())
            .await
            .map_err(|_| error())?
            .map_err(|_| error())?;
        if reply == 1 {
            Ok(())
        } else {
            Err(error())
        }
    }
    pub async fn stop(&mut self) -> Result<()> {
        for _ in 0..2 {
            self.pipe.write_u8(0).await.map_err(|_| error())?;
            let reply = tokio::time::timeout(Duration::from_secs(8), self.pipe.read_u8())
                .await
                .map_err(|_| error())?
                .map_err(|_| error())?;
            if reply == 1 {
                return Ok(());
            }
        }
        Err(error())
    }
    pub async fn reload(&mut self, request: StartTunnel, data: &std::path::Path) -> Result<()> {
        let (geo, geoip, geosite) = crate::xray::geo::snapshot(data)?;
        let envelope = StartRequest {
            tunnel: request,
            geo,
            standby: true,
        };
        self.pipe.write_u8(3).await.map_err(|_| error())?;
        write_frame(
            &mut self.pipe,
            &serde_json::to_vec(&envelope).map_err(|_| error())?,
        )
        .await?;
        write_asset(&mut self.pipe, &geoip, crate::xray::geo::MAX_GEOIP_SIZE).await?;
        write_asset(&mut self.pipe, &geosite, crate::xray::geo::MAX_GEOSITE_SIZE).await?;
        let reply = tokio::time::timeout(Duration::from_secs(120), self.pipe.read_u8())
            .await
            .map_err(|_| error())?
            .map_err(|_| error())?;
        if reply == 1 {
            self.standby = true;
            Ok(())
        } else {
            Err(match reply {
                2 => BackendError::new(
                    "TUN_ADAPTER_TIMEOUT",
                    "Windows did not make the tunnel adapter ready",
                ),
                3 => BackendError::new(
                    "CORE_START_FAILED",
                    "Xray exited before the tunnel was ready",
                ),
                4 => BackendError::new(
                    "ROUTING_CONFLICT",
                    "Windows selected a route outside Lumen. Retry or check competing routes",
                ),
                _ => error(),
            })
        }
    }
    pub fn exited(&self) -> bool {
        self.pipe.exited()
    }
}
fn error() -> BackendError {
    BackendError::new(
        "TUN_FAILED",
        "The tunnel helper could not complete the operation",
    )
}

fn log_route_reason(bytes: &[u8]) {
    if let Ok(message) = std::str::from_utf8(bytes) {
        for reason in [
            "LumenTun unavailable",
            "cloudflare lookup",
            "cloudflare selected another interface",
            "google lookup",
            "google selected another interface",
        ] {
            if message == format!("Windows selected a route outside Lumen: {reason}") {
                log::warn!("Lumen tunnel route verification failed: {reason}");
                break;
            }
        }
    }
}
fn wide(input: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    input.encode_wide().chain(Some(0)).collect()
}
fn launch(id: String) -> Result<ProcessHandle> {
    let executable = std::env::current_exe().map_err(|_| error())?;
    let file = wide(executable.as_os_str());
    let verb = wide(std::ffi::OsStr::new("runas"));
    let arguments = wide(std::ffi::OsStr::new(&format!(
        "--lumen-tunnel {id} {}",
        std::process::id()
    )));
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of_val(&info) as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpParameters = arguments.as_ptr();
        info.nShow = 0;
        if ShellExecuteExW(&mut info) == 0 || info.hProcess.is_null() {
            return Err(BackendError::new(
                "PERMISSION_DENIED",
                "Administrator permission was not granted for the tunnel",
            ));
        }
        Ok(ProcessHandle(info.hProcess))
    }
}

#[cfg(debug_assertions)]
pub async fn start(request: StartTunnel, data: &std::path::Path) -> Result<Helper> {
    start_internal(request, data, false).await
}

pub async fn start_standby(request: StartTunnel, data: &std::path::Path) -> Result<Helper> {
    start_internal(request, data, true).await
}
async fn start_internal(
    request: StartTunnel,
    data: &std::path::Path,
    standby: bool,
) -> Result<Helper> {
    let started_at = std::time::Instant::now();
    let (geo, geoip, geosite) = crate::xray::geo::snapshot(data)?;
    log::info!(
        "VPN timing: TUN assets verified {} ms",
        started_at.elapsed().as_millis()
    );
    let request = StartRequest {
        tunnel: request,
        geo,
        standby,
    };
    let mut pipe = connect(started_at).await?;
    write_frame(
        &mut pipe,
        &serde_json::to_vec(&request).map_err(|_| error())?,
    )
    .await?;
    write_asset(&mut pipe, &geoip, crate::xray::geo::MAX_GEOIP_SIZE).await?;
    write_asset(&mut pipe, &geosite, crate::xray::geo::MAX_GEOSITE_SIZE).await?;
    log::info!(
        "VPN timing: TUN assets transferred {} ms",
        started_at.elapsed().as_millis()
    );
    let ready = tokio::time::timeout(Duration::from_secs(120), pipe.read_u8())
        .await
        .map_err(|_| error())?
        .map_err(|_| error())?;
    if ready != 1 {
        let core_failure = if ready == 3 || ready == 4 || ready == 5 {
            tokio::time::timeout(Duration::from_secs(1), read_frame(&mut pipe))
                .await
                .ok()
                .and_then(std::result::Result::ok)
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .filter(|value| {
                    if ready == 4 {
                        log_route_reason(value.as_bytes());
                    }
                    [
                        "Windows tunnel route setup failed",
                        "Windows tunnel address setup failed",
                        "Windows tunnel DNS setup failed",
                        "Windows tunnel interface is not ready",
                        "Wintun adapter startup failed",
                        "startup failure",
                        "core error (details withheld)",
                        "core warning (details withheld)",
                        "Xray exited before the tunnel was ready",
                        "Tunnel adapter is unavailable",
                        "Tunnel interface is not ready",
                        "Could not lower standby tunnel priority",
                        "Prepared tunnel is not isolated from normal networking",
                    ]
                    .contains(&value.as_str())
                })
        } else {
            None
        };
        return Err(match ready {
            2 => BackendError::new(
                "TUN_ADAPTER_TIMEOUT",
                "Windows did not make the tunnel adapter ready",
            ),
            3 => BackendError::new(
                "CORE_START_FAILED",
                core_failure.unwrap_or_else(|| "Xray exited before the tunnel was ready".into()),
            ),
            4 => BackendError::new(
                "ROUTING_CONFLICT",
                "Windows selected a route outside Lumen. Retry or check competing routes",
            ),
            5 => BackendError::new(
                "TUN_FAILED",
                core_failure.unwrap_or_else(|| error().message),
            ),
            _ => error(),
        });
    }
    let mut stages = [0u32; 7];
    tokio::time::timeout(Duration::from_secs(5), async {
        for stage in &mut stages {
            *stage = pipe.read_u32().await.map_err(|_| error())?;
        }
        Ok::<(), BackendError>(())
    })
    .await
    .map_err(|_| error())??;
    log::info!(
        "engine=xray VPN timing: TUN worker request={} assets={} config={} core={} geo={} xray={} routes={} ms",
        stages[0], stages[1], stages[2], stages[3], stages[4], stages[5], stages[6]
    );
    log::info!(
        "VPN timing: TUN helper acknowledged {} ms",
        started_at.elapsed().as_millis()
    );
    Ok(Helper { pipe, standby })
}

async fn connect(started_at: Instant) -> Result<Link> {
    use super::service::Opened;
    let mut opened = super::service::open(super::service::KIND_TUNNEL).await;
    if matches!(opened, Opened::Install) {
        match super::service::install_elevated().await {
            Ok(()) => {
                log::info!(
                    "VPN timing: tunnel service installed {} ms",
                    started_at.elapsed().as_millis()
                );
                opened = super::service::open(super::service::KIND_TUNNEL).await;
            }
            Err(failure) if failure.code == "PERMISSION_DENIED" => return Err(failure),
            Err(failure) => {
                log::warn!("Tunnel service installation failed: {}", failure.message);
                opened = Opened::Unavailable;
            }
        }
    }
    match opened {
        Opened::Ready(pipe) => {
            log::info!(
                "VPN timing: tunnel service connected {} ms",
                started_at.elapsed().as_millis()
            );
            Ok(Link::Service(pipe))
        }
        Opened::Install | Opened::Unavailable => {
            log::warn!("Tunnel service unavailable; starting a helper for this session");
            launch_helper(started_at).await
        }
    }
}

async fn launch_helper(started_at: Instant) -> Result<Link> {
    let id = uuid::Uuid::new_v4().to_string();
    let pipe = ServerOptions::new()
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .create(format!(r"\\.\pipe\lumen-{id}"))
        .map_err(|_| error())?;
    let log_pipe = ServerOptions::new()
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .access_outbound(false)
        .create(super::helper_log::pipe_name(&id))
        .ok();
    let process = tokio::task::spawn_blocking(move || launch(id))
        .await
        .map_err(|_| error())??;
    log::info!(
        "VPN timing: TUN helper launched {} ms",
        started_at.elapsed().as_millis()
    );
    tokio::time::timeout(Duration::from_secs(30), pipe.connect())
        .await
        .map_err(|_| error())?
        .map_err(|_| error())?;
    log::info!(
        "VPN timing: TUN pipe connected {} ms",
        started_at.elapsed().as_millis()
    );
    let mut pid = 0;
    let helper_pid = unsafe { GetProcessId(process.0) };
    unsafe {
        if GetNamedPipeClientProcessId(pipe.as_raw_handle() as _, &mut pid) == 0
            || pid != helper_pid
        {
            return Err(error());
        }
    }
    if let Some(log_pipe) = log_pipe {
        super::helper_log::forward(log_pipe, helper_pid);
    }
    Ok(Link::Process(pipe, process))
}
async fn write_asset<W: AsyncWrite + Unpin>(
    writer: &mut W,
    bytes: &[u8],
    limit: usize,
) -> Result<()> {
    if bytes.len() > limit {
        return Err(error());
    }
    writer
        .write_u32(bytes.len() as u32)
        .await
        .map_err(|_| error())?;
    writer.write_all(bytes).await.map_err(|_| error())
}
async fn read_asset<R: AsyncRead + Unpin>(reader: &mut R, limit: usize) -> Result<Vec<u8>> {
    let size = reader.read_u32().await.map_err(|_| error())? as usize;
    if size < 1024 || size > limit {
        return Err(error());
    }
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes).await.map_err(|_| error())?;
    Ok(bytes)
}
pub(super) async fn write_frame<W: AsyncWrite + Unpin>(writer: &mut W, bytes: &[u8]) -> Result<()> {
    if bytes.len() > 8 * 1024 * 1024 {
        return Err(error());
    }
    writer
        .write_u32(bytes.len() as u32)
        .await
        .map_err(|_| error())?;
    writer.write_all(bytes).await.map_err(|_| error())?;
    Ok(())
}
pub(super) async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> Result<Vec<u8>> {
    let size = reader.read_u32().await.map_err(|_| error())? as usize;
    if size > 8 * 1024 * 1024 {
        return Err(error());
    }
    let mut bytes = vec![0; size];
    reader.read_exact(&mut bytes).await.map_err(|_| error())?;
    Ok(bytes)
}
fn verify_parent(pid: u32) -> Result<ProcessHandle> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return Err(error());
        }
        let handle = ProcessHandle(handle);
        let mut path = vec![0u16; 32768];
        let mut size = path.len() as u32;
        if QueryFullProcessImageNameW(handle.0, 0, path.as_mut_ptr(), &mut size) == 0 {
            return Err(error());
        }
        let parent = std::path::PathBuf::from(String::from_utf16_lossy(&path[..size as usize]));
        if parent != std::env::current_exe().map_err(|_| error())? {
            return Err(error());
        }
        Ok(handle)
    }
}
static RUNTIME_BASE: std::sync::Mutex<Option<std::path::PathBuf>> = std::sync::Mutex::new(None);

pub(super) fn set_runtime_base(base: Option<std::path::PathBuf>) {
    if let Ok(mut slot) = RUNTIME_BASE.lock() {
        *slot = base;
    }
}

fn resolve_resources() -> Result<crate::runtime::RuntimePaths> {
    let base = RUNTIME_BASE.lock().ok().and_then(|slot| slot.clone());
    crate::runtime::resolve_from(base.as_deref())
}

static SHUTDOWN: std::sync::OnceLock<tokio::sync::watch::Receiver<bool>> =
    std::sync::OnceLock::new();

pub(super) fn watch_shutdown(stop: tokio::sync::watch::Receiver<bool>) {
    let _ = SHUTDOWN.set(stop);
}

async fn shutdown_requested() {
    match SHUTDOWN.get() {
        Some(stop) => {
            let _ = stop.clone().wait_for(|stopping| *stopping).await;
        }
        None => std::future::pending().await,
    }
}
pub async fn run(id: &str, parent: u32) -> Result<()> {
    let worker_started = Instant::now();
    uuid::Uuid::parse_str(id).map_err(|_| error())?;
    let _parent = verify_parent(parent)?;
    super::helper_log::install(id, parent);
    log::info!("Started");
    let result = serve(id, parent, worker_started).await;
    match &result {
        Ok(()) => log::info!("Stopped after {} s", worker_started.elapsed().as_secs()),
        Err(failure) => log::warn!(
            "Stopped after {} s: {} ({})",
            worker_started.elapsed().as_secs(),
            failure.code,
            failure.message
        ),
    }
    super::helper_log::finish();
    result
}

async fn serve(id: &str, parent: u32, worker_started: Instant) -> Result<()> {
    let mut pipe = ClientOptions::new()
        .open(format!(r"\\.\pipe\lumen-{id}"))
        .map_err(|_| error())?;
    let mut pid = 0;
    unsafe {
        if GetNamedPipeServerProcessId(pipe.as_raw_handle() as _, &mut pid) == 0 || pid != parent {
            return Err(error());
        }
    }
    serve_session(&mut pipe, worker_started, &mut None).await
}

pub(super) async fn serve_session<P: AsyncRead + AsyncWrite + Unpin>(
    pipe: &mut P,
    worker_started: Instant,
    assets: &mut Option<SessionAssets>,
) -> Result<()> {
    let bytes = tokio::time::timeout(Duration::from_secs(15), read_frame(pipe))
        .await
        .map_err(|_| error())??;
    let envelope: StartRequest = serde_json::from_slice(&bytes).map_err(|_| error())?;
    let result = async {
        let key = RuntimeKey::from_request(&envelope);
        if assets.as_ref().is_none_or(|assets| assets.key != key) {
            *assets = Some(SessionAssets::new(key)?);
        }
        let assets = assets.as_mut().ok_or_else(error)?;
        session::run_session(pipe, envelope, worker_started, assets).await
    }
    .await;
    if let Err(failure) = &result {
        let status = match failure.code {
            "TUN_ADAPTER_TIMEOUT" => 2,
            "CORE_START_FAILED" => 3,
            "ROUTING_CONFLICT" => 4,
            "TUN_FAILED" => 5,
            _ => 0,
        };
        let _ = pipe.write_u8(status).await;
        if status == 3 || status == 4 || status == 5 {
            let _ = write_frame(pipe, failure.message.as_bytes()).await;
        }
    }
    result
}

mod session;
#[cfg(test)]
mod runtime_cache_tests {
    use super::*;

    fn request() -> StartRequest {
        StartRequest {
            tunnel: StartTunnel {
                core_version: crate::xray::bundle::VERSION.into(),
                repository: Repository::default(),
                selected: "first".into(),
                proxy_port: 10808,
                metrics_port: 10809,
            },
            geo: crate::xray::geo::GeoDatabaseMetadata {
                version: "test".into(),
                source: "fixture".into(),
                updated_at: 0,
                geoip_sha256: "ip".into(),
                geosite_sha256: "site".into(),
                generation: None,
            },
            standby: true,
        }
    }

    #[test]
    fn runtime_cache_ignores_session_selection_but_invalidates_changed_assets() {
        let mut request = request();
        let key = RuntimeKey::from_request(&request);
        request.tunnel.selected = "another-server".into();
        request.tunnel.proxy_port = 20000;
        request.tunnel.repository.settings.dns_server = "system".into();
        assert_eq!(RuntimeKey::from_request(&request), key);
        request.geo.geosite_sha256 = "new-site".into();
        assert_ne!(RuntimeKey::from_request(&request), key);
        request.geo.geosite_sha256 = "site".into();
        request.geo.geoip_sha256 = "new-ip".into();
        assert_ne!(RuntimeKey::from_request(&request), key);
        request.geo.geoip_sha256 = "ip".into();
        request.tunnel.core_version = "99.0.0".into();
        assert_ne!(RuntimeKey::from_request(&request), key);
    }
}
