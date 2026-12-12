use super::*;

/// Hash the effective outbound so credential rotation invalidates a cached
/// connection even when the subscription keeps the same server ID.
pub(super) fn outbound_fingerprint(repo: &Repository, selected: &str) -> Result<[u8; 32]> {
    let node = repo
        .nodes
        .iter()
        .find(|node| node.id == selected)
        .ok_or_else(BackendError::invalid)?;
    let outbound = crate::xray::config::outbound(node, "proxy")?;
    let mut hasher = Sha256::new();
    serde_json::to_writer(&mut hasher, &outbound).map_err(|_| BackendError::invalid())?;
    Ok(hasher.finalize().into())
}

fn cached_outbound_matches(session: &XraySession, selected: &str, hash: [u8; 32]) -> bool {
    if session.base_server_id.as_deref() == Some(selected) {
        return session.base_outbound_hash == Some(hash);
    }
    session
        .live_outbound_tags
        .iter()
        .find(|(id, _, _)| id == selected)
        .is_none_or(|(_, _, cached)| *cached == hash)
}

/// Patch routing against the configuration actually running in Xray.
///
/// `Applied` also covers an unchanged configuration. `KeepTunnel` leaves the
/// current session in place when a patch cannot be derived safely.
/// `NeedsConnect` tells the caller to establish a new session.
///
/// # Errors
/// Returns an error if planning or an API call fails. Added outbounds can
/// remain in Xray if the final routing patch fails.
pub async fn apply_live_rules(
    state: &Arc<AppState>,
    selected: &str,
    before: Option<&Repository>,
    after: &Repository,
    session: &mut XraySession,
) -> Result<crate::engine::LiveRoutingStatus> {
    let tun = session.is_tun;
    if (after.settings.network_mode == "tun") != tun {
        log::info!("engine=xray routing update needs a new connection: network mode changed");
        return Ok(crate::engine::LiveRoutingStatus::NeedsConnect);
    }
    if !api_available(session) {
        log::info!("engine=xray routing update skipped: core is not running");
        return Ok(crate::engine::LiveRoutingStatus::NeedsConnect);
    }
    if session.prepared_server_id.as_deref() != Some(selected) {
        log::warn!("engine=xray routing update kept the tunnel: active server changed");
        return Ok(crate::engine::LiveRoutingStatus::KeepTunnel);
    }
    if session.pending_live_switch.is_some() {
        return Ok(crate::engine::LiveRoutingStatus::KeepTunnel);
    }
    let after_hash = configuration_fingerprint(after, selected, tun)?;
    if session.prepared_config_hash == Some(after_hash) {
        return Ok(crate::engine::LiveRoutingStatus::Applied);
    }
    let current = match (session.prepared_repository.clone(), before) {
        (Some(current), _) => current,
        (None, Some(before))
            if session.prepared_config_hash
                == Some(configuration_fingerprint(before, selected, tun)?) =>
        {
            stripped(before)
        }
        _ => {
            log::warn!("engine=xray routing update kept the tunnel: configuration changed");
            return Ok(crate::engine::LiveRoutingStatus::KeepTunnel);
        }
    };
    let Some(mut plan) = crate::xray::config::live_routing_plan(&current, after, selected, tun)?
    else {
        log::info!("engine=xray routing update kept the tunnel");
        return Ok(crate::engine::LiveRoutingStatus::KeepTunnel);
    };
    if let Some(tag) = session.active_proxy_tag.as_deref() {
        replace_primary_proxy_tag(&mut plan.patch, tag);
    }
    let core = state.core.read().await.clone();
    let applied_at = Instant::now();
    let api_port = session.metrics_port + 2;
    for outbound in &plan.added_outbounds {
        if let Err(error) = run_live_outbound_add(&core, api_port, outbound).await {
            log::warn!(
                "engine=xray routing outbound add failed: {} ({})",
                error.code,
                error.message
            );
            return Err(error);
        }
    }
    if let Err(error) = run_live_routing_patch(&core, api_port, &plan.patch).await {
        log::warn!(
            "engine=xray routing update failed: {} ({})",
            error.code,
            error.message
        );
        return Err(error);
    }
    session.prepared_config_hash = Some(after_hash);
    session.prepared_repository = Some(stripped(after));
    log::info!(
        "engine=xray routing update applied {} ms",
        applied_at.elapsed().as_millis()
    );
    Ok(crate::engine::LiveRoutingStatus::Applied)
}

/// Returns false when the caller must restart the core to apply the change.
pub(super) async fn update_running_core(
    state: &Arc<AppState>,
    repo: &Repository,
    selected: &str,
    config_hash: [u8; 32],
    session: &mut XraySession,
) -> bool {
    let result = if session.prepared_server_id.as_deref() == Some(selected) {
        if session.prepared_config_hash == Some(config_hash) {
            return true;
        }
        apply_live_rules(state, selected, None, repo, session)
            .await
            .map(|status| status == crate::engine::LiveRoutingStatus::Applied)
    } else if session.started.is_some() {
        return false;
    } else {
        switch_server_live(state, repo, selected, config_hash, session).await
    };
    result.unwrap_or_else(|error| {
        log::warn!("engine=xray live update needs restart: {}", error.code);
        false
    })
}

fn replace_primary_proxy_tag(value: &mut serde_json::Value, tag: &str) {
    match value {
        serde_json::Value::Object(fields) => {
            if fields
                .get("outboundTag")
                .and_then(serde_json::Value::as_str)
                == Some("proxy")
            {
                fields.insert("outboundTag".into(), serde_json::Value::String(tag.into()));
            }
            for child in fields.values_mut() {
                replace_primary_proxy_tag(child, tag);
            }
        }
        serde_json::Value::Array(items) => {
            for child in items {
                replace_primary_proxy_tag(child, tag);
            }
        }
        _ => {}
    }
}

struct LiveSwitchPlan {
    outbound: serde_json::Value,
    forward_patch: serde_json::Value,
    rollback_patch: serde_json::Value,
}

#[allow(clippy::too_many_arguments)]
fn live_switch_plan(
    base_repo: &Repository,
    previous_repo: &Repository,
    repo: &Repository,
    (base_server, previous_server, next_server): (&str, &str, &str),
    previous_tag: &str,
    next_tag: &str,
    ports: (u16, u16),
    tun: bool,
) -> Result<Option<LiveSwitchPlan>> {
    if [
        (base_repo, base_server),
        (previous_repo, previous_server),
        (repo, next_server),
    ]
    .into_iter()
    .any(|(repo, id)| {
        repo.nodes
            .iter()
            .find(|node| node.id == id)
            .is_none_or(|node| node.balancer.is_some())
    }) {
        return Ok(None);
    }
    let config = |repo, selected| {
        crate::xray::config::build(repo, selected, ports.0, ports.1, tun)
            .and_then(|config| serde_json::to_value(config).map_err(|_| BackendError::invalid()))
    };
    let base = config(base_repo, base_server)?;
    let before = config(previous_repo, previous_server)?;
    let after = config(repo, next_server)?;
    if ["inbounds", "dns", "observatory", "burstObservatory"]
        .into_iter()
        .any(|key| base[key] != after[key])
        || ["domainStrategy", "balancers"]
            .into_iter()
            .any(|key| base["routing"][key] != after["routing"][key])
    {
        return Ok(None);
    }
    let Some(base_outbounds) = base["outbounds"].as_array() else {
        return Ok(None);
    };
    let Some(desired_outbounds) = after["outbounds"].as_array() else {
        return Ok(None);
    };
    if desired_outbounds
        .iter()
        .filter(|outbound| outbound["tag"] != "proxy")
        .any(|outbound| !base_outbounds.contains(outbound))
    {
        return Ok(None);
    }
    let Some(mut outbound) = desired_outbounds
        .iter()
        .find(|outbound| outbound["tag"] == "proxy")
        .cloned()
    else {
        return Ok(None);
    };
    outbound["tag"] = serde_json::Value::String(next_tag.into());
    let mut forward_patch = serde_json::json!({"routing":after["routing"]});
    replace_primary_proxy_tag(&mut forward_patch, next_tag);
    let mut rollback_patch = serde_json::json!({"routing":before["routing"]});
    replace_primary_proxy_tag(&mut rollback_patch, previous_tag);
    Ok(Some(LiveSwitchPlan {
        outbound,
        forward_patch,
        rollback_patch,
    }))
}

#[cfg(test)]
mod live_switch_tests;
async fn switch_server_live(
    state: &Arc<AppState>,
    repo: &Repository,
    selected: &str,
    config_hash: [u8; 32],
    session: &mut XraySession,
) -> Result<bool> {
    let tun = session.is_tun;
    if (repo.settings.network_mode == "tun") != tun
        || !api_available(session)
        || session.pending_live_switch.is_some()
        || session.live_outbound_tags.len() >= 64
    {
        return Ok(false);
    }
    let (Some(base), Some(previous)) = (
        session.base_server_id.clone(),
        session.prepared_server_id.clone(),
    ) else {
        return Ok(false);
    };
    let (Some(base_repo), Some(previous_repo)) = (
        session.base_repository.clone(),
        session.prepared_repository.clone(),
    ) else {
        return Ok(false);
    };
    if previous == selected {
        return Ok(false);
    }
    let previous_tag = session
        .active_proxy_tag
        .clone()
        .unwrap_or_else(|| "proxy".into());
    let Some(previous_config_hash) = session.prepared_config_hash else {
        return Ok(false);
    };
    let outbound_hash = outbound_fingerprint(repo, selected)?;
    if !cached_outbound_matches(session, selected, outbound_hash) {
        return Ok(false);
    }
    let existing_tag = session
        .live_outbound_tags
        .iter()
        .find(|(server_id, _, _)| server_id == selected)
        .map(|(_, tag, _)| tag.clone());
    let next_tag = if selected == base {
        "proxy".to_owned()
    } else {
        existing_tag
            .clone()
            .unwrap_or_else(|| format!("lumen-live-{}", uuid::Uuid::new_v4().simple()))
    };
    let add_outbound = selected != base && existing_tag.is_none();
    let Some(plan) = live_switch_plan(
        &base_repo,
        &previous_repo,
        repo,
        (&base, &previous, selected),
        &previous_tag,
        &next_tag,
        (session.proxy_port, session.metrics_port),
        tun,
    )?
    else {
        return Ok(false);
    };
    let core = state.core.read().await.clone();
    let switched_at = Instant::now();
    if add_outbound {
        if let Err(error) =
            run_live_outbound_add(&core, session.metrics_port + 2, &plan.outbound).await
        {
            log::warn!(
                "engine=xray live server switch needs restart: {}",
                error.message
            );
            return Ok(false);
        }
        session
            .live_outbound_tags
            .push((selected.into(), next_tag.clone(), outbound_hash));
    }
    if let Err(error) =
        run_live_routing_patch(&core, session.metrics_port + 2, &plan.forward_patch).await
    {
        log::warn!(
            "engine=xray live server routing needs restart: {}",
            error.message
        );
        return Ok(false);
    }
    session.pending_live_switch = Some(LiveSwitchRollback {
        previous_server_id: previous,
        previous_config_hash,
        previous_proxy_tag: previous_tag,
        previous_repository: previous_repo,
        routing_patch: plan.rollback_patch,
    });
    session.prepared_server_id = Some(selected.into());
    session.prepared_config_hash = Some(config_hash);
    session.prepared_repository = Some(stripped(repo));
    session.active_proxy_tag = Some(next_tag);
    log::info!(
        "engine=xray live server routing applied without restarting the core {} ms",
        switched_at.elapsed().as_millis()
    );
    Ok(true)
}

/// Restore the previous route after a server fails verification.
///
/// Returns `Ok(false)` when there is no pending switch. The rollback record
/// is consumed before the API call, so a second call cannot replay it.
///
/// # Errors
/// If Xray rejects the patch, the previous session metadata is not restored.
pub async fn rollback_live_server_switch(
    state: &Arc<AppState>,
    session: &mut XraySession,
) -> Result<bool> {
    let Some(rollback) = session.pending_live_switch.take() else {
        return Ok(false);
    };
    let core = state.core.read().await.clone();
    run_live_routing_patch(&core, session.metrics_port + 2, &rollback.routing_patch).await?;
    session.prepared_server_id = Some(rollback.previous_server_id);
    session.prepared_config_hash = Some(rollback.previous_config_hash);
    session.prepared_repository = Some(rollback.previous_repository);
    session.active_proxy_tag = Some(rollback.previous_proxy_tag);
    log::warn!("engine=xray live server switch rolled back after verification failed");
    Ok(true)
}

async fn run_live_outbound_add(
    core: &std::path::Path,
    api_port: u16,
    outbound: &serde_json::Value,
) -> Result<()> {
    let mut command = self::command(core);
    command.args([
        "api",
        "ado",
        &format!("--server=127.0.0.1:{api_port}"),
        "-timeout=5",
        "stdin:",
    ]);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|_| {
        BackendError::new("LIVE_SWITCH_FAILED", "Could not start Xray outbound update")
    })?;
    let bytes = serde_json::to_vec(&serde_json::json!({"outbounds":[outbound]}))
        .map_err(|_| BackendError::invalid())?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(&bytes).await.map_err(|_| {
            BackendError::new("LIVE_SWITCH_FAILED", "Could not send Xray outbound update")
        })?;
    }
    let output = tokio::time::timeout(Duration::from_secs(8), child.wait_with_output())
        .await
        .map_err(|_| BackendError::new("LIVE_SWITCH_FAILED", "Xray outbound update timed out"))?
        .map_err(|_| BackendError::new("LIVE_SWITCH_FAILED", "Xray outbound update failed"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        if detail.contains("existing tag") {
            return Ok(());
        }
        log::warn!("engine=xray outbound command failed");
        return Err(BackendError::new(
            "LIVE_SWITCH_FAILED",
            "Xray rejected the outbound update",
        ));
    }
    Ok(())
}

pub(crate) async fn run_live_routing_patch(
    core: &std::path::Path,
    api_port: u16,
    patch: &serde_json::Value,
) -> Result<()> {
    let first = run_live_routing_patch_once(core, api_port, patch).await;
    if let Err(error) = &first {
        if error.message == "Xray rejected the routing update"
            || error.message == "Xray routing update timed out"
        {
            log::warn!("engine=xray routing update retry after {}", error.message);
            tokio::time::sleep(Duration::from_millis(200)).await;
            return run_live_routing_patch_once(core, api_port, patch).await;
        }
    }
    first
}

async fn run_live_routing_patch_once(
    core: &std::path::Path,
    api_port: u16,
    patch: &serde_json::Value,
) -> Result<()> {
    let mut command = self::command(core);
    command.args([
        "api",
        "adrules",
        &format!("--server=127.0.0.1:{api_port}"),
        "-timeout=5",
        "stdin:",
    ]);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|_| {
        BackendError::new("RULE_UPDATE_FAILED", "Could not start Xray routing update")
    })?;
    let bytes = serde_json::to_vec(&patch)
        .map_err(|_| BackendError::new("RULE_UPDATE_FAILED", "Could not encode routing update"))?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(&bytes).await.map_err(|_| {
            BackendError::new("RULE_UPDATE_FAILED", "Could not send routing update")
        })?;
    }
    let output = tokio::time::timeout(Duration::from_secs(8), child.wait_with_output())
        .await
        .map_err(|_| BackendError::new("RULE_UPDATE_FAILED", "Xray routing update timed out"))?
        .map_err(|_| BackendError::new("RULE_UPDATE_FAILED", "Xray routing update failed"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr).to_ascii_lowercase();
        let category = if detail.contains("geosite") || detail.contains("geoip") {
            "geo database rule"
        } else if detail.contains("deadline") || detail.contains("timeout") {
            "api timeout"
        } else if detail.contains("connect") || detail.contains("refused") {
            "api connection"
        } else if detail.contains("rule") || detail.contains("routing") {
            "invalid routing rule"
        } else {
            "unknown"
        };
        log::warn!("engine=xray routing command failed: {category}");
        return Err(BackendError::new(
            "RULE_UPDATE_FAILED",
            "Xray rejected the routing update",
        ));
    }
    Ok(())
}
