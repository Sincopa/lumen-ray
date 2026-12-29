use crate::engine::backend;
pub use crate::engine::Session;
use crate::{
    app::state::AppState,
    domain::errors::{BackendError, Result},
};
use serde::Serialize;
use std::{
    sync::{atomic::Ordering, Arc},
    time::{Duration, Instant},
};
use tauri::Emitter;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionInfo {
    pub server_id: String,
    pub ip: String,
    pub protocol: String,
    pub connected_at: u64,
    pub demo: bool,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub status: String,
    pub info: Option<ConnectionInfo>,
    pub error: Option<BackendError>,
}
impl Default for Snapshot {
    fn default() -> Self {
        Self {
            status: "disconnected".into(),
            info: None,
            error: None,
        }
    }
}
pub async fn publish(state: &AppState, app: &tauri::AppHandle, snapshot: Snapshot) {
    #[cfg(target_os = "macos")]
    crate::platform::activity::keep_active(matches!(
        snapshot.status.as_str(),
        "connecting" | "connected"
    ));
    *state.snapshot.write().await = snapshot.clone();
    crate::app::tray::show_connection(app, snapshot.status == "connected");
    if app.emit("vpn://state", snapshot).is_err() {
        log::warn!("Unable to deliver connection state event");
    }
    crate::app::tray::update_tray_menu(app, state);
}
async fn maintenance(state: &AppState, ticket: u64) -> Result<tokio::sync::MutexGuard<'_, ()>> {
    let mut shutdown = state.shutdown.subscribe();
    tokio::select! {
        guard = state.updates.lock() => Ok(guard),
        _ = superseded(state, ticket) => Err(cancelled()),
        _ = shutdown.wait_for(|stopping| *stopping) => Err(cancelled()),
        _ = tokio::time::sleep(Duration::from_secs(90)) => {
            Err(BackendError::new("BUSY", "Maintenance is in progress"))
        }
    }
}
pub async fn connect(state: &Arc<AppState>, app: &tauri::AppHandle, id: String) -> Result<()> {
    let ticket = begin_request(state, None)?;
    let _transaction = maintenance(state, ticket).await?;
    state.recovery_attempts.lock().await.clear();
    connect_with_selection(state, app, id, true, Some(ticket), true).await
}
/// Connect to the requested server without ranking alternative candidates.
///
/// Use [`connect`] when the connection policy may select another server.
///
/// # Errors
/// Returns an error if a newer request supersedes this one, maintenance
/// cannot be acquired, or the selected server fails to connect.
pub async fn connect_exact(
    state: &Arc<AppState>,
    app: &tauri::AppHandle,
    id: String,
) -> Result<()> {
    let ticket = begin_request(state, None)?;
    let _transaction = maintenance(state, ticket).await?;
    state.recovery_attempts.lock().await.clear();
    connect_with_selection(state, app, id, false, Some(ticket), true).await
}

pub async fn connect_if_current(
    state: &Arc<AppState>,
    app: &tauri::AppHandle,
    id: String,
    expected: u64,
) -> Result<()> {
    connect_with_selection(state, app, id, false, Some(expected), false).await
}

pub async fn prewarm(state: &Arc<AppState>) {
    let generation = state.connection_generation.load(Ordering::Acquire);
    let Ok(_operation) = state.connection_operation.try_acquire() else {
        return;
    };
    if *state.shutdown.borrow() {
        return;
    }
    let repo = state.repository.read().await.clone();
    let mut session = state.session.lock().await;
    if session.started().is_some() {
        return;
    }
    let selected = match repo.selected_server_id.as_ref() {
        Some(id) => connection_candidates(state, id).await.into_iter().next(),
        None => None,
    };
    if state.connection_generation.load(Ordering::Acquire) != generation {
        return;
    }
    if let Err(error) = backend()
        .prewarm(state, &repo, selected.as_deref(), &mut session.backend)
        .await
    {
        log::warn!(
            "Core preparation failed: {} ({})",
            error.code,
            error.message
        );
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub async fn apply_live_rules(
    state: &Arc<AppState>,
    selected: &str,
    before: &crate::storage::repository::Repository,
    after: &crate::storage::repository::Repository,
) -> Result<crate::engine::LiveRoutingStatus> {
    let _operation = state
        .connection_operation
        .acquire()
        .await
        .map_err(|_| BackendError::new("BUSY", "Connection manager is shutting down"))?;
    let mut session = state.session.lock().await;
    backend()
        .update_routing(state, selected, before, after, &mut session.backend)
        .await
}

async fn connect_with_selection(
    state: &Arc<AppState>,
    app: &tauri::AppHandle,
    id: String,
    best: bool,
    expected_generation: Option<u64>,
    restore_previous: bool,
) -> Result<()> {
    let generation = begin_request(state, expected_generation)?;
    let requested_at = Instant::now();
    let _operation = state
        .connection_operation
        .acquire()
        .await
        .map_err(|_| BackendError::new("BUSY", "Connection manager is shutting down"))?;
    if state.connection_generation.load(Ordering::Acquire) != generation {
        return Err(cancelled());
    }
    log::info!(
        "VPN timing: connection queue {} ms",
        requested_at.elapsed().as_millis()
    );
    let previous_snapshot = if restore_previous {
        Some(state.snapshot.read().await.clone())
    } else {
        None
    };
    let previous_server = previous_snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.info.as_ref())
        .map(|info| info.server_id.clone());
    let previous_repository = if previous_server.is_some() {
        let repo = state.repository.read().await;
        Some(state.session.lock().await.rollback_repository(&repo))
    } else {
        None
    };
    publish(
        state,
        app,
        Snapshot {
            status: "connecting".into(),
            info: None,
            error: None,
        },
    )
    .await;
    let candidates = if best {
        let mut candidates = connection_candidates(state, &id).await;
        candidates.truncate(3);
        candidates
    } else {
        vec![id]
    };
    if state.connection_generation.load(Ordering::Acquire) != generation {
        return Err(cancelled());
    }
    let mut session = std::mem::take(&mut *state.session.lock().await);
    log::info!(
        "VPN timing: candidate selection {} ms",
        requested_at.elapsed().as_millis()
    );
    let mut result = Err(BackendError::new("INVALID_SERVER", "No available server"));
    for candidate in candidates {
        if state.connection_generation.load(Ordering::Acquire) != generation {
            result = Err(cancelled());
            break;
        }
        result = connect_session(state, app, candidate.clone(), &mut session, generation).await;
        if session.is_tun()
            && result.as_ref().err().is_some_and(|error| {
                error.code == "TUN_ADAPTER_TIMEOUT" || error.code == "CORE_START_FAILED"
            })
        {
            if state.connection_generation.load(Ordering::Acquire) != generation {
                result = Err(cancelled());
                break;
            }
            log::warn!(
                "Windows TUN startup failed ({}); retrying once",
                result
                    .as_ref()
                    .err()
                    .map_or("", |error| error.message.as_str())
            );
            result = connect_session(state, app, candidate.clone(), &mut session, generation).await;
        }
        if result.as_ref().err().is_some_and(local_tunnel_failure) {
            break;
        }
        if result.is_ok() {
            let mut desired = state.desired_server.write().await;
            if state.connection_generation.load(Ordering::Acquire) != generation {
                result = Err(cancelled());
                break;
            }
            *desired = Some(candidate.clone());
            drop(desired);
            let selected = state.repository.read().await.selected_server_id.clone();
            if selected.as_deref() != Some(&candidate) {
                if let Ok(catalog) = super::catalog_service::mutate(
                    state,
                    super::catalog_service::Mutation::SelectServer { id: candidate },
                )
                .await
                {
                    let _ = app.emit("catalog://changed", catalog);
                }
            }
            break;
        }
        if ![
            "CORE_START_FAILED",
            "INVALID_CONFIG",
            "UNSUPPORTED_PROTOCOL",
            "SERVER_UNREACHABLE",
            "TUN_NETWORK_UNREACHABLE",
            "TUN_TRAFFIC_BLOCKED",
            "TUN_DNS_FAILED",
            "CORE_CRASHED",
        ]
        .contains(&result.as_ref().err().map(|error| error.code).unwrap_or(""))
        {
            break;
        }
    }
    let mut restored = false;
    if result.is_err() && state.connection_generation.load(Ordering::Acquire) == generation {
        if let (Some(previous), Some(snapshot)) =
            (previous_server.as_deref(), previous_snapshot.as_ref())
        {
            if session.started().is_some()
                && session.backend.prepared_server_id.as_deref() == Some(previous)
            {
                publish(state, app, snapshot.clone()).await;
                restored = true;
            }
        }
    }
    if result.is_err()
        && !restored
        && state.connection_generation.load(Ordering::Acquire) == generation
    {
        if let (Some(previous), Some(repo)) = (previous_server, previous_repository) {
            if connect_session_with_repository(
                state,
                app,
                previous,
                &mut session,
                generation,
                &repo,
            )
            .await
            .is_ok()
            {
                restored = true;
                log::warn!("Connection change failed; previous server restored");
            }
        }
    }
    if let (Err(error), false) = (&result, restored) {
        if let Err(cleanup) = release(&mut session, error).await {
            result = Err(cleanup);
        }
    }
    *state.session.lock().await = session;
    if let Err(error) = &result {
        log::warn!("Connection failed code={}", error.code);
        if !restored && state.connection_generation.load(Ordering::Acquire) == generation {
            publish(
                state,
                app,
                Snapshot {
                    status: "error".into(),
                    info: None,
                    error: Some(error.clone()),
                },
            )
            .await;
        }
    }
    log::info!(
        "VPN timing: connection result {} ms",
        requested_at.elapsed().as_millis()
    );
    result
}
async fn connection_candidates(state: &Arc<AppState>, selected: &str) -> Vec<String> {
    let repo = state.repository.read().await;
    if repo.settings.server_selection != "best" {
        return vec![selected.to_owned()];
    }
    let Some(node) = repo.nodes.iter().find(|node| node.id == selected) else {
        return vec![selected.to_owned()];
    };
    let mut choices: Vec<_> = repo
        .nodes
        .iter()
        .filter(|candidate| candidate.subscription_id == node.subscription_id)
        .map(|node| node.id.clone())
        .collect();
    drop(repo);
    choices.truncate(16);
    if !choices.iter().any(|id| id == selected) {
        choices.pop();
        choices.push(selected.to_owned());
    }
    super::server_quality::rank(choices, selected, &*state.server_quality.read().await)
}
async fn connect_session(
    state: &Arc<AppState>,
    app: &tauri::AppHandle,
    id: String,
    session: &mut Session,
    generation: u64,
) -> Result<()> {
    let repo = state.repository.read().await.clone();
    connect_session_with_repository(state, app, id, session, generation, &repo).await
}

async fn connect_session_with_repository(
    state: &Arc<AppState>,
    app: &tauri::AppHandle,
    id: String,
    session: &mut Session,
    generation: u64,
    repo: &crate::storage::repository::Repository,
) -> Result<()> {
    let session_at = Instant::now();
    let protocol = protocol_name(repo, &id)?;
    let mut result = crate::engine::connect(state, repo, &id, session).await;
    let proxy_port = session.proxy_port();
    let is_tun = session.is_tun();
    #[cfg(any(windows, target_os = "macos"))]
    if result.is_ok() && !is_tun {
        let port = session.http_port();
        if session
            .system_proxy
            .as_ref()
            .is_none_or(|proxy| proxy.port() != port)
        {
            if let Some(previous) = session.system_proxy.take() {
                if let Err(error) = previous.restore() {
                    session.system_proxy = Some(previous);
                    result = Err(error);
                }
            }
            if result.is_ok() {
                match crate::platform::proxy::SystemProxy::enable(&state.data, port) {
                    Ok(proxy) => session.system_proxy = Some(proxy),
                    Err(error) => result = Err(error),
                }
            }
        }
    }
    log::info!(
        "Local startup completed {} ms",
        session_at.elapsed().as_millis()
    );
    let connected_at = super::catalog_service::now();
    let connected = |ip: String| Snapshot {
        status: "connected".into(),
        info: Some(ConnectionInfo {
            server_id: id.clone(),
            ip,
            protocol: protocol.into(),
            connected_at,
            demo: false,
        }),
        error: None,
    };
    if result.is_ok() && state.connection_generation.load(Ordering::Acquire) == generation {
        publish(state, app, connected(String::new())).await;
    }
    let mut verified_ip = None;
    if result.is_ok() {
        if repo.settings.connection_check {
            let mut shutdown = state.shutdown.subscribe();
            let rules_mode = repo.routing_mode == "rules";
            let ping_url = Some(repo.settings.ping_url.as_str());
            let verification = tokio::select! {
                result = super::health::verify(proxy_port, is_tun, rules_mode, ping_url) => result,
                _ = superseded(state, generation) => Err(cancelled()),
                _ = shutdown.wait_for(|stopping| *stopping) => Err(cancelled()),
            };
            match verification {
                Ok(ip) => verified_ip = ip,
                Err(error) => result = Err(error),
            }
        } else {
            #[cfg(windows)]
            if is_tun {
                if let Err(error) = crate::platform::network::verify_tunnel_routes() {
                    result = Err(error);
                }
            }
        }
    }
    if state.connection_generation.load(Ordering::Acquire) != generation {
        result = Err(cancelled());
    }
    #[cfg(any(windows, target_os = "macos"))]
    {
        let active = &mut session.backend;
        if active.pending_live_switch.is_some() {
            if result.is_ok() {
                active.pending_live_switch = None;
            } else if crate::engine::xray::rollback_live_server_switch(state, active)
                .await
                .is_ok()
            {
                return result;
            }
        }
    }
    match result {
        Ok(()) => {
            session.generation = generation;
            if is_tun {
                super::discord_voice::schedule(state.clone(), id.clone(), proxy_port, generation);
            }
            #[cfg(any(windows, target_os = "macos"))]
            if state.repository.read().await.settings.auto_routing {
                super::auto_routing::start(
                    state.clone(),
                    app.clone(),
                    id.clone(),
                    proxy_port,
                    session.direct_check_port(),
                    generation,
                );
            }
            if verified_ip.is_none() {
                let state = state.clone();
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let Ok(ip) = public_ip(proxy_port).await else {
                        return;
                    };
                    let Ok(_operation) = state.connection_operation.acquire().await else {
                        return;
                    };
                    if state.connection_generation.load(Ordering::Acquire) != generation {
                        return;
                    }
                    let mut snapshot = state.snapshot.read().await.clone();
                    if snapshot.status != "connected" {
                        return;
                    }
                    if let Some(info) = snapshot.info.as_mut() {
                        info.ip = ip;
                        publish(&state, &app, snapshot).await;
                    }
                });
            }
            if let Some(ip) = verified_ip {
                publish(state, app, connected(ip)).await;
            }
            if repo.settings.connection_check {
                log::info!(
                    "VPN timing: connection verified {} ms",
                    session_at.elapsed().as_millis()
                );
            } else {
                log::info!(
                    "VPN timing: connection ready {} ms (connection check disabled)",
                    session_at.elapsed().as_millis()
                );
            }
            Ok(())
        }
        Err(error) => {
            release(session, &error).await?;
            Err(error)
        }
    }
}
fn protocol_name(repo: &crate::storage::repository::Repository, id: &str) -> Result<&'static str> {
    let node = repo
        .nodes
        .iter()
        .find(|n| n.id == id)
        .ok_or_else(BackendError::invalid)?;
    Ok(match node.protocol {
        crate::domain::node::Protocol::Socks => "SOCKS5",
        crate::domain::node::Protocol::Http => "HTTP",
        crate::domain::node::Protocol::Vless => "Vless",
        crate::domain::node::Protocol::Vmess => "VMess",
        crate::domain::node::Protocol::Trojan => "Trojan",
        crate::domain::node::Protocol::Shadowsocks => "Shadowsocks",
        crate::domain::node::Protocol::Hysteria => "Hysteria",
        crate::domain::node::Protocol::Wireguard => "WireGuard",
    })
}
pub(super) async fn release_to_standby(session: &mut Session) -> Result<()> {
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(proxy) = session.system_proxy.as_ref() {
        proxy.restore()?;
        session.system_proxy = None;
    }
    backend().disconnect(&mut session.backend, true).await?;
    #[cfg(windows)]
    if session.is_tun() && !crate::platform::network::tunnel_defaults_absent() {
        return Err(BackendError::new(
            "TUN_FAILED",
            "Could not remove tunnel routes",
        ));
    }
    Ok(())
}
async fn release(session: &mut Session, cause: &BackendError) -> Result<()> {
    #[cfg(windows)]
    if tun_helper_alive(session) {
        return backend().disconnect(&mut session.backend, true).await;
    }
    if !keeps_prepared_core(cause.code) {
        return stop(session).await;
    }
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(proxy) = session.system_proxy.as_ref() {
        proxy.restore()?;
        session.system_proxy = None;
    }
    backend().disconnect(&mut session.backend, true).await
}
#[cfg(windows)]
fn tun_helper_alive(session: &Session) -> bool {
    session.backend.is_tun
        && session
            .backend
            .helper
            .as_ref()
            .is_some_and(|helper| !helper.exited() && helper.is_standby())
}
fn local_tunnel_failure(error: &BackendError) -> bool {
    matches!(
        error.code,
        "TUN_ADAPTER_TIMEOUT" | "TUN_FAILED" | "ROUTING_CONFLICT"
    ) || (error.code == "CORE_START_FAILED"
        && (error.message.starts_with("Wintun") || error.message.starts_with("Windows tunnel")))
}
fn keeps_prepared_core(code: &str) -> bool {
    matches!(code, "CANCELLED" | "SERVER_UNREACHABLE" | "IP_UNAVAILABLE")
}
pub async fn public_ip(proxy_port: u16) -> Result<String> {
    super::health::resolve_ip(proxy_port).await
}
pub async fn stop(session: &mut Session) -> Result<()> {
    #[cfg(any(windows, target_os = "macos"))]
    if let Some(proxy) = session.system_proxy.as_ref() {
        proxy.restore()?;
        session.system_proxy = None;
    }
    backend().disconnect(&mut session.backend, false).await
}
fn cancelled() -> BackendError {
    BackendError::new(
        "CANCELLED",
        "Connection request was superseded or cancelled",
    )
}
/// Claim the next request number. A retry supplies its last observed
/// generation so it cannot supersede a newer user action.
fn begin_generation(counter: &std::sync::atomic::AtomicU64, expected: Option<u64>) -> Result<u64> {
    match expected {
        Some(value) => counter
            .compare_exchange(value, value + 1, Ordering::AcqRel, Ordering::Acquire)
            .map(|v| v + 1)
            .map_err(|_| cancelled()),
        None => Ok(counter.fetch_add(1, Ordering::AcqRel) + 1),
    }
}

fn begin_request(state: &AppState, expected: Option<u64>) -> Result<u64> {
    let generation = begin_generation(&state.connection_generation, expected)?;
    state.connection_changed.notify_waiters();
    Ok(generation)
}

/// Register the waiter before reading the counter. Otherwise a request
/// between the read and registration could leave this task asleep forever.
async fn generation_changed(
    counter: &std::sync::atomic::AtomicU64,
    changed: &tokio::sync::Notify,
    expected: u64,
) {
    loop {
        let notified = changed.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if counter.load(Ordering::Acquire) != expected {
            return;
        }
        notified.await;
    }
}

async fn superseded(state: &AppState, expected: u64) {
    generation_changed(
        &state.connection_generation,
        &state.connection_changed,
        expected,
    )
    .await;
}

pub async fn disconnect(state: &AppState, app: &tauri::AppHandle) -> Result<()> {
    let requested_at = Instant::now();
    state.connection_generation.fetch_add(1, Ordering::AcqRel);
    state.connection_changed.notify_waiters();
    *state.desired_server.write().await = None;
    let _operation = state
        .connection_operation
        .acquire()
        .await
        .map_err(|_| BackendError::new("BUSY", "Connection manager is shutting down"))?;
    let mut session = std::mem::take(&mut *state.session.lock().await);
    let result = disconnect_session(state, app, &mut session).await;
    *state.desired_server.write().await = None;
    *state.session.lock().await = session;
    log::info!(
        "VPN timing: disconnect result {} ms",
        requested_at.elapsed().as_millis()
    );
    result
}
async fn disconnect_session(
    state: &AppState,
    app: &tauri::AppHandle,
    session: &mut Session,
) -> Result<()> {
    publish(
        state,
        app,
        Snapshot {
            status: "disconnecting".into(),
            info: None,
            error: None,
        },
    )
    .await;
    let shutdown = if session.has_system_proxy() {
        stop(session).await
    } else {
        backend().disconnect(&mut session.backend, true).await
    };
    if let Err(error) = shutdown {
        let _ = stop(session).await;
        publish(
            state,
            app,
            Snapshot {
                status: "error".into(),
                info: None,
                error: Some(error.clone()),
            },
        )
        .await;
        return Err(error);
    }
    publish(state, app, Snapshot::default()).await;
    Ok(())
}
pub async fn auto_connect(state: &Arc<AppState>, app: &tauri::AppHandle, id: String) {
    let mut generation = state.connection_generation.load(Ordering::Acquire);
    #[cfg(any(windows, target_os = "macos"))]
    {
        let deadline = Instant::now() + Duration::from_secs(90);
        let mut waited = false;
        while crate::platform::network_watch::physical_fingerprint().is_none()
            && Instant::now() < deadline
        {
            if *state.shutdown.borrow()
                || state.connection_generation.load(Ordering::Acquire) != generation
            {
                return;
            }
            waited = true;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if waited {
            log::info!("Automatic connection waited for the network");
        }
    }
    let mut delay = 3u64;
    for attempt in 1..=6 {
        if *state.shutdown.borrow()
            || state.connection_generation.load(Ordering::Acquire) != generation
            || picked_elsewhere(state, &id).await
        {
            log::info!("Automatic connection stopped: another server was selected");
            return;
        }
        let Ok(ticket) = begin_request(state, Some(generation)) else {
            return;
        };
        let attempt_result = async {
            let _transaction = maintenance(state, ticket).await?;
            if picked_elsewhere(state, &id).await {
                return Err(cancelled());
            }
            state.recovery_attempts.lock().await.clear();
            connect_with_selection(state, app, id.clone(), true, Some(ticket), true).await
        }
        .await;
        generation = ticket.wrapping_add(1);
        let error = match attempt_result {
            Ok(()) => return,
            Err(error) => error,
        };
        log::warn!(
            "Automatic connection attempt {attempt} failed: {}",
            error.code
        );
        if !super::health::retryable(error.code) && error.code != "ROUTING_CONFLICT" {
            return;
        }
        if state.connection_generation.load(Ordering::Acquire) != generation {
            return;
        }
        let mut shutdown = state.shutdown.subscribe();
        tokio::select! {
            _ = shutdown.changed() => return,
            _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
        }
        if *state.shutdown.borrow()
            || state.connection_generation.load(Ordering::Acquire) != generation
            || state.snapshot.read().await.status == "connected"
        {
            return;
        }
        delay = (delay * 2).min(30);
    }
}
async fn picked_elsewhere(state: &AppState, id: &str) -> bool {
    state.repository.read().await.selected_server_id.as_deref() != Some(id)
}
pub(super) fn schedule_recovery(state: Arc<AppState>, app: tauri::AppHandle, server_id: String) {
    if state.recovery_running.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let mut delay = 0u64;
        let first = state.connection_generation.load(Ordering::Acquire);
        for generation in (first..).take(5) {
            if *state.shutdown.borrow()
                || state.connection_generation.load(Ordering::Acquire) != generation
                || state.desired_server.read().await.as_deref() != Some(&server_id)
                || !state.repository.read().await.settings.auto_reconnect
            {
                break;
            }
            let mut shutdown = state.shutdown.subscribe();
            tokio::select! {
                _ = shutdown.changed() => break,
                _ = superseded(&state, generation) => break,
                _ = tokio::time::sleep(Duration::from_millis(delay * 1000 + generation % 400)) => {},
            }
            if *state.shutdown.borrow()
                || state.connection_generation.load(Ordering::Acquire) != generation
                || state.desired_server.read().await.as_deref() != Some(&server_id)
                || !state.repository.read().await.settings.auto_reconnect
            {
                break;
            }
            if state.snapshot.read().await.status == "connected" {
                break;
            }
            if picked_elsewhere(&state, &server_id).await {
                log::info!("Automatic recovery stopped: another server was selected");
                break;
            }
            let transaction = tokio::select! {
                guard = state.updates.lock() => Some(guard),
                _ = shutdown.changed() => None,
                _ = superseded(&state, generation) => None,
                _ = tokio::time::sleep(Duration::from_secs(90)) => None,
            };
            let Some(_transaction) = transaction else {
                break;
            };
            {
                let mut attempts = state.recovery_attempts.lock().await;
                if !super::health::allow_recovery(&mut attempts, Instant::now()) {
                    log::warn!("Automatic recovery stopped after repeated failures; manual connection remains available");
                    break;
                }
            }
            match connect_with_selection(
                &state,
                &app,
                server_id.clone(),
                true,
                Some(generation),
                false,
            )
            .await
            {
                Ok(()) => break,
                Err(error) if super::health::retryable(error.code) => {}
                Err(_) => break,
            }
            delay = (delay.max(1) * 2).min(60);
        }
        state.recovery_running.store(false, Ordering::Release);
    });
}
pub fn monitor(state: Arc<AppState>, app: tauri::AppHandle) {
    super::vpn_monitor::monitor(state, app);
}

#[cfg(test)]
mod generation_tests;
