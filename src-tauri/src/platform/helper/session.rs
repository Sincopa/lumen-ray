use super::*;
use crate::platform::{network, process};

enum SessionEvent {
    Command(std::io::Result<u8>),
    Exited,
    Sweep,
    Shutdown,
}

/// Encode the reload result as the single status byte expected by the
/// Windows helper client. New error codes use the generic failure value.
fn reload_status(result: &Result<()>) -> u8 {
    match result {
        Ok(()) => 1,
        Err(error) if error.code == "TUN_ADAPTER_TIMEOUT" => 2,
        Err(error) if error.code == "CORE_START_FAILED" => 3,
        Err(error) if error.code == "ROUTING_CONFLICT" => 4,
        Err(_) => 5,
    }
}

const WINTUN_FAILURE: &str = "Wintun adapter startup failed";

async fn spawn_core(core: &std::path::Path, bytes: &[u8]) -> Result<process::CoreProcess> {
    let cleanup_at = Instant::now();
    let removed = tokio::task::spawn_blocking(network::clear_stale_lumen_adapters)
        .await
        .unwrap_or(0);
    if removed > 0 {
        log::warn!(
            "Removed {removed} stale LumenTun adapter(s) before starting Xray ({} ms)",
            cleanup_at.elapsed().as_millis()
        );
    }
    let spawned = process::CoreProcess::spawn(core, bytes).await;
    if let Err(failure) = &spawned {
        log::warn!(
            "Xray could not be launched: {} ({})",
            failure.code,
            failure.message
        );
    }
    spawned
}

async fn release_then_stop(child: &mut process::CoreProcess) {
    let mut logged = false;
    loop {
        let _ = network::release_lumen_routes();
        if network::routes_released() {
            let _ = child.kill().await;
            return;
        }
        if !logged {
            log::warn!("Waiting to remove tunnel routes before stopping Xray");
            logged = true;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn retire(
    routes: &mut network::TunnelRoutes,
    child: &mut Option<process::CoreProcess>,
) -> bool {
    if routes.deactivate().is_err() || !network::routes_released() {
        log::warn!("Tunnel routes are still installed; Xray stays running");
        return false;
    }
    if let Some(current) = child.as_mut() {
        if current.kill().await.is_err() {
            log::warn!("Xray did not exit after tunnel routes were removed");
        }
    }
    true
}

async fn wait_for_standby(child: &mut process::CoreProcess, port: u16) -> Result<()> {
    for _ in 0..800 {
        if child.try_wait().map_err(|_| error())?.is_some() {
            return Err(BackendError::new(
                "CORE_START_FAILED",
                child
                    .diagnostic_category()
                    .unwrap_or("Xray exited before the tunnel was ready"),
            ));
        }
        if network::tunnel_adapter_ready()
            && tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
                .await
                .is_ok()
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Err(BackendError::new(
        "TUN_ADAPTER_TIMEOUT",
        "Windows did not make the tunnel adapter ready",
    ))
}

async fn respawn_standby(
    child: &mut Option<process::CoreProcess>,
    routes: &mut network::TunnelRoutes,
    core: &std::path::Path,
    bytes: &[u8],
    port: u16,
) {
    log::warn!("Xray exited; releasing tunnel routes before restart");
    if routes.deactivate().is_err() || !network::routes_released() {
        log::warn!("Tunnel routes remain after Xray exited");
        *child = None;
        return;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    match spawn_core(core, bytes).await {
        Ok(spawned) => {
            *child = Some(spawned);
            let ready = match child.as_mut() {
                Some(running) => wait_for_standby(running, port).await.is_ok(),
                None => false,
            };
            if ready {
                if let Ok(fresh) = network::TunnelRoutes::new() {
                    *routes = fresh;
                }
                log::warn!("Xray restarted in standby without a new elevation");
            } else if let Some(running) = child.as_mut() {
                log::warn!("Xray standby restart did not become ready");
                let _ = running.kill().await;
                *child = None;
            }
        }
        Err(failure) => {
            log::warn!("Xray standby restart failed: {}", failure.code);
            *child = None;
        }
    }
}

fn restore_active_routes(
    pending: &mut bool,
    routes: &mut network::TunnelRoutes,
    child: &Option<process::CoreProcess>,
) {
    if !*pending || child.is_none() {
        return;
    }
    match routes.activate() {
        Ok(()) => {
            *pending = false;
            log::warn!("Tunnel routes restored after the Xray restart");
        }
        Err(failure) => {
            log::warn!(
                "Tunnel routes were not restored after the Xray restart: {}",
                failure.code
            );
        }
    }
}

async fn apply_reload<P: AsyncRead + AsyncWrite + Unpin>(
    pipe: &mut P,
    child: &mut Option<process::CoreProcess>,
    routes: &mut network::TunnelRoutes,
    bytes: &mut Vec<u8>,
    core: &mut std::path::PathBuf,
    proxy_port: &mut u16,
    data: &std::path::Path,
) -> Result<()> {
    let frame = tokio::time::timeout(Duration::from_secs(15), read_frame(pipe))
        .await
        .map_err(|_| error())??;
    let envelope: StartRequest = serde_json::from_slice(&frame).map_err(|_| error())?;
    let (geoip, geosite) = tokio::time::timeout(Duration::from_secs(30), async {
        let ip = read_asset(pipe, crate::xray::geo::MAX_GEOIP_SIZE).await?;
        let site = read_asset(pipe, crate::xray::geo::MAX_GEOSITE_SIZE).await?;
        Ok::<_, BackendError>((ip, site))
    })
    .await
    .map_err(|_| error())??;
    let config = crate::xray::config::build_standby(
        &envelope.tunnel.repository,
        &envelope.tunnel.selected,
        envelope.tunnel.proxy_port,
        envelope.tunnel.metrics_port,
    )?;
    let next = serde_json::to_vec(&config).map_err(|_| error())?;
    let bundled = if staged_version(core) == Some(envelope.tunnel.core_version.as_str())
        && core.is_file()
        && crate::xray::geo::has_snapshot(data, &envelope.geo)
    {
        core.clone()
    } else {
        stage_core(
            &envelope.tunnel.core_version,
            data,
            envelope.geo,
            &geoip,
            &geosite,
        )
        .await?
    };
    drop((geoip, geosite));
    if routes.deactivate().is_err() || !network::routes_released() {
        return Err(error());
    }
    if let Some(current) = child.as_mut() {
        current.kill().await.map_err(|_| error())?;
    }
    *child = None;
    *child = Some(spawn_core(&bundled, &next).await?);
    let mut ready = {
        let running = child.as_mut().ok_or_else(error)?;
        wait_for_standby(running, envelope.tunnel.proxy_port).await
    };
    if matches!(&ready, Err(failure) if failure.message == WINTUN_FAILURE) {
        log::warn!("Xray could not open LumenTun after reload; retrying after adapter cleanup");
        if let Some(running) = child.as_mut() {
            let _ = running.kill().await;
        }
        *child = None;
        *child = Some(spawn_core(&bundled, &next).await?);
        ready = {
            let running = child.as_mut().ok_or_else(error)?;
            wait_for_standby(running, envelope.tunnel.proxy_port).await
        };
    }
    if let Err(failure) = ready {
        if let Some(running) = child.as_mut() {
            let _ = running.kill().await;
        }
        *child = None;
        return Err(failure);
    }
    let fresh = match network::TunnelRoutes::new() {
        Ok(fresh) => fresh,
        Err(failure) => {
            if let Some(running) = child.as_mut() {
                let _ = running.kill().await;
            }
            *child = None;
            return Err(failure);
        }
    };
    *routes = fresh;
    if !network::standby_isolated() {
        if let Some(running) = child.as_mut() {
            let _ = running.kill().await;
        }
        *child = None;
        return Err(BackendError::new(
            "TUN_FAILED",
            "Prepared tunnel is not isolated from normal networking",
        ));
    }
    *bytes = next;
    *core = bundled;
    *proxy_port = envelope.tunnel.proxy_port;
    Ok(())
}

fn staged_version(core: &std::path::Path) -> Option<&str> {
    core.parent()?.file_name()?.to_str()
}

async fn stage_core(
    version: &str,
    data: &std::path::Path,
    geo: crate::xray::geo::GeoDatabaseMetadata,
    geoip: &[u8],
    geosite: &[u8],
) -> Result<std::path::PathBuf> {
    let runtime = resolve_resources()?;
    let bundled = crate::xray::bundle::prepare_for_tunnel(&runtime, data)?;
    if !crate::xray::geo::has_snapshot(data, &geo) {
        crate::xray::geo::install_trusted_snapshot(data, geo, geoip, geosite)?;
    }
    if version == crate::xray::bundle::VERSION {
        return Ok(bundled);
    }
    crate::xray::updater::prepare(version, &data.join("core")).await
}

pub(super) async fn run_session<P: AsyncRead + AsyncWrite + Unpin>(
    mut pipe: &mut P,
    envelope: StartRequest,
    worker_started: Instant,
    assets: &mut SessionAssets,
) -> Result<()> {
    let data = assets.data.path();
    let standby = envelope.standby;
    let request_ready = worker_started.elapsed().as_millis() as u32;
    let (geoip, geosite) = tokio::time::timeout(Duration::from_secs(30), async {
        let ip = read_asset(&mut pipe, crate::xray::geo::MAX_GEOIP_SIZE).await?;
        let site = read_asset(&mut pipe, crate::xray::geo::MAX_GEOSITE_SIZE).await?;
        Ok::<_, BackendError>((ip, site))
    })
    .await
    .map_err(|_| error())??;
    let assets_ready = worker_started.elapsed().as_millis() as u32;
    let request = envelope.tunnel;
    let config = if standby {
        crate::xray::config::build_standby(
            &request.repository,
            &request.selected,
            request.proxy_port,
            request.metrics_port,
        )?
    } else {
        crate::xray::config::build(
            &request.repository,
            &request.selected,
            request.proxy_port,
            request.metrics_port,
            true,
        )?
    };
    let mut bytes = serde_json::to_vec(&config).map_err(|_| error())?;
    let config_ready = worker_started.elapsed().as_millis() as u32;
    let mut core = if let Some(core) = assets.core.as_ref().filter(|core| {
        staged_version(core) == Some(request.core_version.as_str())
            && core.is_file()
            && crate::xray::geo::has_snapshot(data, &envelope.geo)
    }) {
        log::info!("Reusing protected core and Geo assets from the previous session");
        core.clone()
    } else {
        let core = stage_core(&request.core_version, data, envelope.geo, &geoip, &geosite).await?;
        assets.core = Some(core.clone());
        core
    };
    drop((geoip, geosite));
    let core_ready = worker_started.elapsed().as_millis() as u32;
    let geo_ready = core_ready;
    for _ in 0..10 {
        if network::release_lumen_routes().is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    if !network::routes_released() {
        log::warn!("Leftover LumenTun routes were still installed at helper start");
    }
    let mut child = spawn_core(&core, &bytes).await?;
    let xray_spawned = worker_started.elapsed().as_millis() as u32;
    let mut ready = false;
    let mut routes = None;
    let mut proxy_port = request.proxy_port;
    let attempts = if standby { 800 } else { 400 };
    let mut remaining = attempts;
    let mut adapter_retried = false;
    while remaining > 0 {
        remaining -= 1;
        if child.try_wait().map_err(|_| error())?.is_some() {
            let message = child
                .diagnostic_category()
                .unwrap_or("Xray exited before the tunnel was ready");
            tokio::time::sleep(Duration::from_millis(20)).await;
            release_then_stop(&mut child).await;
            if message == WINTUN_FAILURE && !adapter_retried {
                log::warn!("Xray could not open LumenTun; retrying after adapter cleanup");
                adapter_retried = true;
                remaining = attempts;
                child = spawn_core(&core, &bytes).await?;
                continue;
            }
            return Err(BackendError::new("CORE_START_FAILED", message));
        }
        let network_ready = if standby {
            if network::tunnel_adapter_ready()
                && tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, proxy_port))
                    .await
                    .is_ok()
            {
                if routes.is_none() {
                    match network::TunnelRoutes::new() {
                        Ok(created) => routes = Some(created),
                        Err(failure) => {
                            release_then_stop(&mut child).await;
                            return Err(failure);
                        }
                    }
                }
                true
            } else {
                false
            }
        } else {
            network::tunnel_ready() && network::verify_tunnel_routes().is_ok()
        };
        if network_ready {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    if !ready {
        let port_open = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, proxy_port))
            .await
            .is_ok();
        log::warn!(
            "LumenTun was not ready after {} ms (adapter up: {}, core port open: {})",
            worker_started.elapsed().as_millis(),
            network::tunnel_adapter_ready(),
            port_open
        );
        if !standby && network::tunnel_ready() {
            if let Err(failure) = network::verify_tunnel_routes() {
                release_then_stop(&mut child).await;
                return Err(failure);
            }
        }
        release_then_stop(&mut child).await;
        return Err(BackendError::new(
            "TUN_ADAPTER_TIMEOUT",
            "Windows did not make the tunnel adapter ready",
        ));
    }
    if standby && !network::standby_isolated() {
        release_then_stop(&mut child).await;
        return Err(BackendError::new(
            "TUN_FAILED",
            "Prepared tunnel is not isolated from normal networking",
        ));
    }
    let routes_ready = worker_started.elapsed().as_millis() as u32;
    pipe.write_u8(1).await.map_err(|_| error())?;
    for stage in [
        request_ready,
        assets_ready,
        config_ready,
        core_ready,
        geo_ready,
        xray_spawned,
        routes_ready,
    ] {
        pipe.write_u32(stage).await.map_err(|_| error())?;
    }
    if standby {
        let routes = routes.as_mut().ok_or_else(error)?;
        let data_path = data.to_path_buf();
        let mut child = Some(child);
        let mut restore_routes = false;
        loop {
            let event = if let Some(running) = child.as_mut() {
                tokio::select! {
                    command = pipe.read_u8() => SessionEvent::Command(command),
                    _ = running.wait() => SessionEvent::Exited,
                    _ = shutdown_requested() => SessionEvent::Shutdown,
                }
            } else {
                tokio::select! {
                    command = pipe.read_u8() => SessionEvent::Command(command),
                    _ = tokio::time::sleep(Duration::from_millis(200)) => SessionEvent::Sweep,
                    _ = shutdown_requested() => SessionEvent::Shutdown,
                }
            };
            match event {
                SessionEvent::Exited => {
                    restore_routes |= routes.is_active();
                    respawn_standby(&mut child, routes, &core, &bytes, proxy_port).await;
                    restore_active_routes(&mut restore_routes, routes, &child);
                }
                SessionEvent::Sweep => {
                    if routes.deactivate().is_ok() && network::routes_released() {
                        respawn_standby(&mut child, routes, &core, &bytes, proxy_port).await;
                        restore_active_routes(&mut restore_routes, routes, &child);
                    }
                }
                SessionEvent::Command(Ok(1)) => {
                    restore_routes = false;
                    let mut result = routes.activate();
                    for _ in 0..8 {
                        if !matches!(&result, Err(error) if error.code == "TUN_FAILED") {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(25)).await;
                        result = routes.activate();
                    }
                    match &result {
                        Ok(()) => log::info!("Routes activated"),
                        Err(failure) => log::warn!(
                            "Route activation failed: {} ({})",
                            failure.code,
                            failure.message
                        ),
                    }
                    let (code, detail) = match result {
                        Ok(()) => (1, None),
                        Err(failure) if failure.code == "ROUTING_CONFLICT" => {
                            (4, Some(failure.message))
                        }
                        Err(failure) if failure.code == "TUN_FAILED" => (5, None),
                        Err(_) => (0, None),
                    };
                    pipe.write_u8(code).await.map_err(|_| error())?;
                    if let Some(detail) = detail {
                        write_frame(&mut pipe, detail.as_bytes()).await?;
                    }
                }
                SessionEvent::Command(Ok(2)) => {
                    restore_routes = false;
                    let ok = routes.deactivate().is_ok() && network::routes_released();
                    if ok {
                        log::info!("Routes released");
                    } else {
                        log::warn!("Routes could not be released");
                    }
                    pipe.write_u8(if ok { 1 } else { 0 })
                        .await
                        .map_err(|_| error())?;
                }
                SessionEvent::Command(Ok(3)) => {
                    restore_routes = false;
                    let reload_at = Instant::now();
                    log::info!("Reloading the tunnel core");
                    let result = apply_reload(
                        pipe,
                        &mut child,
                        routes,
                        &mut bytes,
                        &mut core,
                        &mut proxy_port,
                        &data_path,
                    )
                    .await;
                    let code = reload_status(&result);
                    if let Err(failure) = &result {
                        log::warn!(
                            "engine=xray helper reload failed: {} ({})",
                            failure.code,
                            failure.message
                        );
                    } else {
                        log::info!(
                            "Tunnel core reloaded in {} ms",
                            reload_at.elapsed().as_millis()
                        );
                    }
                    pipe.write_u8(code).await.map_err(|_| error())?;
                }
                SessionEvent::Command(Ok(0)) => {
                    log::info!("Stop requested");
                    if retire(routes, &mut child).await {
                        pipe.write_u8(1).await.map_err(|_| error())?;
                        break;
                    }
                    pipe.write_u8(0).await.map_err(|_| error())?;
                }
                SessionEvent::Command(Ok(command)) => {
                    log::warn!("Unknown command {command}");
                    pipe.write_u8(0).await.map_err(|_| error())?;
                }
                SessionEvent::Shutdown => {
                    log::info!("Tunnel service is stopping; releasing routes");
                    for _ in 0..25 {
                        if retire(routes, &mut child).await {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    break;
                }
                SessionEvent::Command(Err(_)) => {
                    log::info!("Lumen closed the helper pipe; releasing routes");
                    while !retire(routes, &mut child).await {
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                    break;
                }
            }
        }
    } else {
        tokio::select! {
            _ = pipe.read_u8() => {}
            _ = child.wait() => {}
            _ = shutdown_requested() => {}
        }
        release_then_stop(&mut child).await;
        let _ = pipe.write_u8(1).await;
    }
    Ok(())
}
