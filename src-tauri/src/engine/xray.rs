use super::{BackendFuture, BackendSession, CoreBackend};
use crate::{
    app::state::AppState,
    domain::errors::{BackendError, Result},
    storage::repository::Repository,
};
use sha2::{Digest, Sha256};
use std::{
    process::Stdio,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{io::AsyncWriteExt, process::Command};
#[derive(Default)]
pub struct XraySession {
    pub is_tun: bool,
    #[cfg(any(windows, target_os = "macos"))]
    pub child: Option<crate::platform::process::CoreProcess>,
    #[cfg(not(any(windows, target_os = "macos")))]
    pub child: Option<tokio::process::Child>,
    #[cfg(windows)]
    pub helper: Option<crate::platform::helper::Helper>,
    pub proxy_port: u16,
    pub metrics_port: u16,
    pub started: Option<Instant>,
    #[cfg(any(windows, target_os = "macos", target_os = "android"))]
    pub prepared_server_id: Option<String>,
    #[cfg(any(windows, target_os = "macos"))]
    pub prepared_config_hash: Option<[u8; 32]>,
    #[cfg(any(windows, target_os = "macos"))]
    pub prepared_core_version: Option<String>,
    #[cfg(any(windows, target_os = "macos"))]
    pub prepared_geo_hash: Option<[u8; 32]>,
    #[cfg(any(windows, target_os = "macos"))]
    pub base_server_id: Option<String>,
    #[cfg(any(windows, target_os = "macos"))]
    base_outbound_hash: Option<[u8; 32]>,
    #[cfg(any(windows, target_os = "macos"))]
    pub active_proxy_tag: Option<String>,
    #[cfg(any(windows, target_os = "macos"))]
    pub live_outbound_tags: Vec<(String, String, [u8; 32])>,
    #[cfg(any(windows, target_os = "macos"))]
    pub pending_live_switch: Option<LiveSwitchRollback>,
    #[cfg(any(windows, target_os = "macos"))]
    prepared_repository: Option<Arc<Repository>>,
    #[cfg(any(windows, target_os = "macos"))]
    base_repository: Option<Arc<Repository>>,
}

#[cfg(any(windows, target_os = "macos"))]
pub struct LiveSwitchRollback {
    previous_server_id: String,
    previous_config_hash: [u8; 32],
    previous_proxy_tag: String,
    previous_repository: Arc<Repository>,
    routing_patch: serde_json::Value,
}

#[cfg(any(windows, target_os = "macos"))]
fn stripped(repo: &Repository) -> Arc<Repository> {
    let mut repo = repo.clone();
    repo.sources.clear();
    Arc::new(repo)
}

#[cfg(any(windows, target_os = "macos"))]
fn api_available(session: &XraySession) -> bool {
    #[cfg(windows)]
    if session.is_tun {
        return session
            .helper
            .as_ref()
            .is_some_and(|helper| !helper.exited());
    }
    !session.is_tun
        && session.started.is_some()
        && session
            .child
            .as_ref()
            .is_some_and(|child| matches!(child.try_wait(), Ok(None)))
}
fn tun_mode(repo: &Repository) -> bool {
    cfg!(target_os = "android") || repo.settings.network_mode == "tun"
}
fn supported(repo: &Repository) -> Result<()> {
    if cfg!(target_os = "macos") && repo.settings.network_mode == "tun" {
        return Err(BackendError::new(
            "PLATFORM_UNSUPPORTED",
            "TUN mode is not available on macOS yet",
        ));
    }
    Ok(())
}
pub const GO_RUNTIME_ENV: [(&str, &str); 3] = [
    ("GOGC", "50"),
    ("GOMEMLIMIT", "384MiB"),
    ("GODEBUG", "madvdontneed=1"),
];
pub fn command(core: &std::path::Path) -> Command {
    let mut command = Command::new(core);
    if let Some(parent) = core.parent() {
        command.current_dir(parent);
        command.env(
            "XRAY_LOCATION_ASSET",
            crate::xray::geo::assets_for_core(core),
        );
    } else {
        command.current_dir(core);
    }
    command.envs(GO_RUNTIME_ENV);
    command.kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    command
}
pub async fn validate(core: &std::path::Path, config: &[u8]) -> Result<()> {
    let mut child = command(core)
        .args(["run", "-test", "-config", "stdin:"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| {
            BackendError::new("CORE_START_FAILED", "Could not run Xray config validation")
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(config).await.map_err(|_| {
            BackendError::new("INVALID_CONFIG", "Could not pass configuration to Xray")
        })?;
    }
    let output = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
        .await
        .map_err(|_| BackendError::new("INVALID_CONFIG", "Xray validation timed out"))?
        .map_err(|_| BackendError::new("INVALID_CONFIG", "Xray validation failed"))?;
    if !output.status.success() {
        let output = format!(
            "{} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let failure = output
            .lines()
            .find(|line| line.contains("Failed to start"))
            .unwrap_or(&output);
        log::warn!("Xray config validation failed: {}", failure.trim());
        return Err(rejection(failure));
    }
    Ok(())
}
fn rejection(failure: &str) -> BackendError {
    if failure.contains("failed to open geoip.dat")
        || failure.contains("failed to open geosite.dat")
        || failure.contains("failed to check code")
        || failure.contains("illegal ip rule: geoip:")
        || failure.contains("illegal domain rule: geosite:")
    {
        return BackendError::new(
            "GEO_DATA_MISSING",
            "GeoIP/GeoSite database files are missing or corrupted. Please update databases in Settings.",
        );
    }
    let category = [
        "fingerprint",
        "password",
        "shortId",
        "serverName",
        "flow",
        "ALPN",
        "alpn",
        "encryption",
        "security",
        "Vision",
        "REALITY",
        "routing",
        "Host",
        "headers",
        "removed",
        "WebSocket",
        "XHTTP",
    ]
    .into_iter()
    .find(|s| failure.contains(s))
    .unwrap_or("configuration");
    BackendError::new(
        "INVALID_CONFIG",
        format!("Xray rejected {category} parameters"),
    )
}
/// Find a proxy port and a metrics port with three free successors for
/// HTTP, the control API and direct probes. The listeners are released on
/// return, so callers must still handle a bind failure during startup.
///
/// # Errors
/// Returns `CORE_START_FAILED` if no suitable port set can be obtained.
pub(crate) fn ports() -> Result<(u16, u16)> {
    let error = || BackendError::new("CORE_START_FAILED", "No local ports available");
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").map_err(|_| error())?;
    for _ in 0..32 {
        let metrics = std::net::TcpListener::bind("127.0.0.1:0").map_err(|_| error())?;
        let port = metrics.local_addr().map_err(|_| error())?.port();
        if let (Some(http), Some(api), Some(direct)) = (
            port.checked_add(1),
            port.checked_add(2),
            port.checked_add(3),
        ) {
            if let (Ok(_http), Ok(_api), Ok(_direct)) = (
                std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, http)),
                std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, api)),
                std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, direct)),
            ) {
                return Ok((proxy.local_addr().map_err(|_| error())?.port(), port));
            }
        }
    }
    Err(error())
}
fn ports_free(proxy: u16, metrics: u16) -> bool {
    let (Some(http), Some(api), Some(direct)) = (
        metrics.checked_add(1),
        metrics.checked_add(2),
        metrics.checked_add(3),
    ) else {
        return false;
    };
    [proxy, metrics, http, api, direct]
        .into_iter()
        .all(|port| std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).is_ok())
}
#[cfg(any(windows, target_os = "macos"))]
fn configuration_fingerprint(
    repo: &crate::storage::repository::Repository,
    selected: &str,
    tun: bool,
) -> Result<[u8; 32]> {
    let config = crate::xray::config::build(repo, selected, 10808, 10809, tun)?;
    let mut config = serde_json::to_value(config)
        .map_err(|_| BackendError::new("INVALID_CONFIG", "Could not serialize Xray config"))?;
    if repo.settings.dns_server == "system" && !repo.settings.dns_policy.enabled {
        if let Some(inbounds) = config["inbounds"].as_array_mut() {
            for inbound in inbounds {
                if inbound["protocol"] == "tun" {
                    inbound["settings"]["dns"] = serde_json::json!(["system"]);
                }
            }
        }
        if config["dns"].is_object() {
            config["dns"]["servers"] = serde_json::json!(["system"]);
        }
    }
    let mut hasher = Sha256::new();
    serde_json::to_writer(&mut hasher, &config)
        .map_err(|_| BackendError::new("INVALID_CONFIG", "Could not serialize Xray config"))?;
    Ok(hasher.finalize().into())
}

#[cfg(any(windows, target_os = "macos"))]
fn geo_fingerprint(data: &std::path::Path) -> Option<[u8; 32]> {
    std::fs::read(crate::xray::geo::metadata_path(data))
        .ok()
        .map(|bytes| Sha256::digest(bytes).into())
}

#[cfg(any(windows, target_os = "macos"))]
fn assets_match(session: &XraySession, version: &str, geo: Option<[u8; 32]>) -> bool {
    session.prepared_core_version.as_deref() == Some(version) && session.prepared_geo_hash == geo
}

#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HelperPlan {
    Reuse,
    Reload,
    Launch,
}

#[cfg(windows)]
pub(crate) fn helper_plan(alive: bool, config_matches: bool) -> HelperPlan {
    if !alive {
        HelperPlan::Launch
    } else if config_matches {
        HelperPlan::Reuse
    } else {
        HelperPlan::Reload
    }
}

#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn note_prepared(
    session: &mut XraySession,
    selected: &str,
    hash: [u8; 32],
    version: &str,
    geo: Option<[u8; 32]>,
    outbound_hash: [u8; 32],
    repository: Arc<Repository>,
    proxy_port: u16,
    metrics_port: u16,
) {
    session.prepared_server_id = Some(selected.into());
    session.prepared_config_hash = Some(hash);
    session.prepared_core_version = Some(version.into());
    session.prepared_geo_hash = geo;
    session.base_server_id = Some(selected.into());
    session.base_outbound_hash = Some(outbound_hash);
    session.base_repository = Some(repository.clone());
    session.prepared_repository = Some(repository);
    session.active_proxy_tag = Some("proxy".into());
    session.live_outbound_tags.clear();
    session.pending_live_switch = None;
    session.proxy_port = proxy_port;
    session.metrics_port = metrics_port;
    session.is_tun = true;
}

mod backend;
pub use backend::XrayBackend;

#[cfg(any(windows, target_os = "macos"))]
mod live;
#[cfg(any(windows, target_os = "macos"))]
pub(crate) use live::run_live_routing_patch;
#[cfg(any(windows, target_os = "macos"))]
pub use live::{apply_live_rules, rollback_live_server_switch};
#[cfg(any(windows, target_os = "macos"))]
use live::{outbound_fingerprint, update_running_core};

#[cfg(windows)]
async fn start_tunnel(
    session: &mut XraySession,
    data: &std::path::Path,
    repository: &crate::storage::repository::Repository,
    selected: String,
    (proxy_port, metrics_port): (u16, u16),
    core_version: String,
    #[cfg(windows)] config_hash: [u8; 32],
) -> Result<()> {
    #[cfg(windows)]
    let outbound_hash = outbound_fingerprint(repository, &selected)?;
    #[cfg(windows)]
    let repository = stripped(repository);
    let tunnel_at = Instant::now();
    #[cfg(windows)]
    {
        if session
            .helper
            .as_ref()
            .is_some_and(|helper| helper.exited())
        {
            session.helper = None;
        }
        if session.helper.is_none() {
            session.helper = Some(
                crate::platform::helper::start_standby(
                    crate::platform::helper::StartTunnel {
                        core_version: core_version.clone(),
                        repository: (*repository).clone(),
                        selected: selected.clone(),
                        proxy_port,
                        metrics_port,
                    },
                    data,
                )
                .await?,
            );
            session.base_server_id = Some(selected.clone());
            session.base_outbound_hash = Some(outbound_hash);
            session.base_repository = Some(repository.clone());
            session.active_proxy_tag = Some("proxy".into());
            session.live_outbound_tags.clear();
            session.pending_live_switch = None;
        }
        session
            .helper
            .as_mut()
            .ok_or_else(BackendError::invalid)?
            .activate()
            .await?;
        session.prepared_server_id = Some(selected);
        session.prepared_config_hash = Some(config_hash);
        session.prepared_repository = Some(repository);
        session.prepared_core_version = Some(core_version);
        session.prepared_geo_hash = geo_fingerprint(data);
        session.proxy_port = proxy_port;
        session.metrics_port = metrics_port;
        session.started = Some(Instant::now());
        log::info!(
            "engine=xray VPN timing: TUN helper ready {} ms",
            tunnel_at.elapsed().as_millis()
        );
        let mut port_ready = false;
        for _ in 0..100 {
            if session.helper.as_ref().is_some_and(|h| h.exited()) {
                return Err(BackendError::new("TUN_FAILED", "Tunnel helper exited"));
            }
            if tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, proxy_port))
                .await
                .is_ok()
            {
                port_ready = true;
                if crate::platform::network::verify_tunnel_routes().is_ok() {
                    log::info!(
                        "engine=xray VPN timing: TUN local port and routes ready {} ms",
                        tunnel_at.elapsed().as_millis()
                    );
                    return Ok(());
                }
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        if port_ready {
            crate::platform::network::verify_tunnel_routes()?;
        }
    }
    Err(BackendError::new("TUN_FAILED", "Tunnel was not ready"))
}
pub(crate) async fn start(
    core: &std::path::Path,
    session: &mut XraySession,
    bytes: &[u8],
    proxy_port: u16,
    metrics_port: u16,
) -> Result<()> {
    let core_at = Instant::now();
    #[cfg(any(windows, target_os = "macos"))]
    {
        session.child = Some(crate::platform::process::CoreProcess::spawn(core, bytes).await?);
        log::info!(
            "engine=xray VPN timing: Xray spawned {} ms",
            core_at.elapsed().as_millis()
        );
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    return Err(BackendError::new(
        "PLATFORM_UNSUPPORTED",
        "This build supports Windows networking only",
    ));
    session.proxy_port = proxy_port;
    session.metrics_port = metrics_port;
    session.started = Some(Instant::now());
    for _ in 0..100 {
        if session
            .child
            .as_mut()
            .ok_or_else(BackendError::invalid)?
            .try_wait()
            .map_err(|_| BackendError::new("CORE_CRASHED", "Could not inspect Xray process"))?
            .is_some()
        {
            return Err(BackendError::new(
                "CORE_START_FAILED",
                "Xray exited during startup; TUN requires administrator privileges",
            ));
        }
        if tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, proxy_port))
            .await
            .is_ok()
        {
            log::info!(
                "engine=xray VPN timing: Xray local port ready {} ms",
                core_at.elapsed().as_millis()
            );
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Err(BackendError::new(
        "CORE_START_FAILED",
        "Xray did not become ready",
    ))
}

#[cfg(target_os = "android")]
async fn start_android(
    core: &std::path::Path,
    repo: &Repository,
    selected: &str,
    session: &mut XraySession,
    proxy_port: u16,
    metrics_port: u16,
) -> Result<()> {
    let core_at = Instant::now();
    let config = crate::xray::config::build(repo, selected, proxy_port, metrics_port, true)?;
    let bytes = serde_json::to_vec(&config)
        .map_err(|_| BackendError::new("INVALID_CONFIG", "Could not serialize Xray config"))?;
    let assets = crate::xray::geo::assets_for_core(core);
    crate::platform::android::start(repo, selected, &bytes, &assets.to_string_lossy()).await?;
    log::info!(
        "engine=xray VPN timing: Android tunnel up {} ms",
        core_at.elapsed().as_millis()
    );
    session.proxy_port = proxy_port;
    session.metrics_port = metrics_port;
    session.started = Some(Instant::now());
    session.prepared_server_id = Some(selected.into());
    for _ in 0..200 {
        if tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, proxy_port))
            .await
            .is_ok()
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Err(BackendError::new(
        "CORE_START_FAILED",
        "Xray did not become ready",
    ))
}

pub async fn stop(session: &mut XraySession) -> Result<()> {
    let mut failures = Vec::new();
    let mut retained = false;
    #[cfg(target_os = "android")]
    if session.started.is_some() || crate::platform::android::active() {
        if let Err(error) = crate::platform::android::stop().await {
            failures.push(error);
        }
    }
    #[cfg(windows)]
    if let Some(mut helper) = session.helper.take() {
        if !helper.exited() {
            if let Err(error) = helper.stop().await {
                if !helper.exited() {
                    session.helper = Some(helper);
                    retained = true;
                }
                failures.push(error);
            }
        }
    }
    if let Some(mut child) = session.child.take() {
        if !matches!(child.try_wait(), Ok(Some(_))) && child.kill().await.is_err() {
            failures.push(BackendError::new(
                "CORE_STOP_FAILED",
                "Cannot stop Xray process",
            ));
            session.child = Some(child);
            retained = true;
        }
    }
    if !retained {
        #[cfg(any(windows, target_os = "macos", target_os = "android"))]
        {
            session.prepared_server_id = None;
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            session.prepared_config_hash = None;
            session.prepared_core_version = None;
            session.prepared_geo_hash = None;
            session.base_server_id = None;
            session.base_outbound_hash = None;
            session.active_proxy_tag = None;
            session.live_outbound_tags.clear();
            session.pending_live_switch = None;
            session.prepared_repository = None;
            session.base_repository = None;
        }
        session.started = None;
    }
    for failure in &failures {
        log::warn!("engine=xray VPN cleanup incomplete: {}", failure.code);
    }
    failures.into_iter().next().map_or(Ok(()), Err)
}

#[cfg(any(test, all(windows, debug_assertions)))]
pub async fn counters(client: &reqwest::Client, port: u16) -> Result<(u64, u64)> {
    let error = || {
        BackendError::new(
            "METRICS_UNAVAILABLE",
            "Xray traffic metrics are unavailable",
        )
    };
    let response = client
        .get(format!("http://127.0.0.1:{port}/debug/vars"))
        .send()
        .await
        .map_err(|_| error())?;
    let data: serde_json::Value = response.json().await.map_err(|_| error())?;
    let outbound = data["stats"]["outbound"].as_object().ok_or_else(error)?;
    let mut up = 0u64;
    let mut down = 0u64;
    for (tag, stats) in outbound {
        if !["direct", "block", "metrics"].contains(&tag.as_str()) {
            up = up.saturating_add(stats["uplink"].as_u64().unwrap_or(0));
            down = down.saturating_add(stats["downlink"].as_u64().unwrap_or(0));
        }
    }
    Ok((up, down))
}

#[cfg(windows)]
pub async fn reassert_routes(session: &mut XraySession) -> Result<()> {
    if session.started.is_none() || !session.is_tun {
        return Err(BackendError::new("TUN_FAILED", "Tunnel is not connected"));
    }
    let helper = session
        .helper
        .as_mut()
        .filter(|helper| helper.is_standby() && !helper.exited())
        .ok_or_else(|| BackendError::new("TUN_FAILED", "Tunnel helper is unavailable"))?;
    helper.deactivate().await?;
    helper.activate().await
}

pub fn exit_status(session: &XraySession) -> Option<String> {
    #[cfg(any(windows, target_os = "macos"))]
    {
        session
            .child
            .as_ref()
            .and_then(|child| child.try_wait().ok().flatten())
            .map(|status| status.to_string())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = session;
        None
    }
}

pub fn failed(session: &mut XraySession) -> bool {
    #[cfg(target_os = "android")]
    if session.started.is_some() {
        return crate::platform::android::failed();
    }
    #[cfg(windows)]
    if session.helper.as_ref().is_some_and(|h| h.exited()) {
        return true;
    }
    session
        .child
        .as_mut()
        .is_some_and(|c| !matches!(c.try_wait(), Ok(None)))
}
