use super::*;
use crate::engine::CORE_STARTUP;
pub struct XrayBackend;
impl CoreBackend for XrayBackend {
    fn validate(&self, repo: &Repository, selected: &str) -> Result<()> {
        supported(repo)?;
        crate::xray::config::build(repo, selected, 10808, 10809, tun_mode(repo))?;
        Ok(())
    }
    fn validate_runtime<'a>(
        &'a self,
        state: &'a AppState,
        repo: &'a Repository,
        selected: &'a str,
    ) -> BackendFuture<'a, ()> {
        Box::pin(async move {
            supported(repo)?;
            let config = crate::xray::config::build(repo, selected, 10808, 10809, tun_mode(repo))?;
            let bytes = serde_json::to_vec(&config).map_err(|_| BackendError::invalid())?;
            #[cfg(target_os = "android")]
            {
                let assets = crate::xray::geo::assets_for_core(&state.core.read().await);
                crate::platform::android::validate(&bytes, &assets.to_string_lossy())
                    .await
                    .map_err(|output| rejection(&output))
            }
            #[cfg(not(target_os = "android"))]
            validate(&state.core.read().await, &bytes).await
        })
    }
    fn connect<'a>(
        &self,
        state: &'a Arc<AppState>,
        repo: &'a Repository,
        selected: &'a str,
        session: &'a mut BackendSession,
    ) -> BackendFuture<'a, ()> {
        Box::pin(async move {
            let s = session;
            supported(repo)?;
            let tun = tun_mode(repo);
            #[cfg(any(windows, target_os = "macos"))]
            let hash = configuration_fingerprint(repo, selected, tun)?;
            let core = state.core.read().await.clone();
            let version = core
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|s| s.to_str())
                .unwrap_or(crate::xray::bundle::VERSION);
            #[cfg(any(windows, target_os = "macos"))]
            let current_geo = geo_fingerprint(&state.data);
            #[cfg(any(windows, target_os = "macos"))]
            if s.is_tun == tun
                && api_available(s)
                && assets_match(s, version, current_geo)
                && update_running_core(state, repo, selected, hash, s).await
                && s.started.is_some()
            {
                return Ok(());
            }
            #[cfg(windows)]
            let reuse = tun
                && s.started.is_none()
                && s.prepared_server_id.as_deref() == Some(selected)
                && s.prepared_config_hash == Some(hash)
                && assets_match(s, version, current_geo)
                && s.helper
                    .as_ref()
                    .is_some_and(|h| !h.exited() && h.is_standby());
            #[cfg(not(windows))]
            let reuse = false;
            let uses_geo = repo.settings.dns_policy.enabled
                || (repo.routing_mode == "rules"
                    && repo.rules.iter().any(|r| {
                        r.enabled
                            && matches!(
                                r.matcher,
                                crate::storage::repository::RuleMatcher::Geosite
                                    | crate::storage::repository::RuleMatcher::Geoip
                            )
                    }));
            if uses_geo && !reuse {
                let data = state.data.clone();
                let valid =
                    tokio::task::spawn_blocking(move || crate::xray::geo::info(&data).valid)
                        .await
                        .unwrap_or(false);
                if !valid {
                    return Err(BackendError::new(
                        "GEO_DATA_CORRUPTED",
                        "Geo databases must pass validation before connecting",
                    ));
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            let kept = (!tun
                && !s.is_tun
                && s.started.is_some()
                && s.child
                    .as_ref()
                    .is_some_and(|child| matches!(child.try_wait(), Ok(None))))
            .then_some((s.proxy_port, s.metrics_port));
            #[cfg(not(any(windows, target_os = "macos")))]
            let kept: Option<(u16, u16)> = None;
            let _startup = CORE_STARTUP.lock().await;
            let (mut proxy_port, mut metrics_port) = if reuse {
                (s.proxy_port, s.metrics_port)
            } else if let Some(ports) = kept {
                ports
            } else {
                ports()?
            };
            let proxy_config = |proxy_port: u16, metrics_port: u16| -> Result<Vec<u8>> {
                #[allow(unused_mut)]
                let mut config =
                    crate::xray::config::build(repo, selected, proxy_port, metrics_port, false)?;
                #[cfg(any(windows, target_os = "macos"))]
                crate::xray::config::enable_api(&mut config, metrics_port)?;
                serde_json::to_vec(&config).map_err(|_| {
                    BackendError::new("INVALID_CONFIG", "Could not serialize Xray config")
                })
            };
            let mut bytes = if tun {
                Vec::new()
            } else {
                proxy_config(proxy_port, metrics_port)?
            };
            #[cfg(windows)]
            {
                let alive = tun
                    && s.helper
                        .as_ref()
                        .is_some_and(|helper| !helper.exited() && helper.is_standby());
                match helper_plan(alive, reuse) {
                    HelperPlan::Reuse => {}
                    HelperPlan::Reload => {
                        let repository = stripped(repo);
                        let request = crate::platform::helper::StartTunnel {
                            core_version: version.to_owned(),
                            repository: (*repository).clone(),
                            selected: selected.into(),
                            proxy_port,
                            metrics_port,
                        };
                        s.helper
                            .as_mut()
                            .ok_or_else(BackendError::invalid)?
                            .reload(request, &state.data)
                            .await?;
                        note_prepared(
                            s,
                            selected,
                            hash,
                            version,
                            current_geo,
                            outbound_fingerprint(repo, selected)?,
                            repository,
                            proxy_port,
                            metrics_port,
                        );
                    }
                    HelperPlan::Launch => {
                        stop(s).await?;
                    }
                }
            }
            #[cfg(not(any(windows, target_os = "android")))]
            if !reuse {
                stop(s).await?;
            }
            if kept.is_some() && !ports_free(proxy_port, metrics_port) {
                log::info!("engine=xray previous local ports are taken; using new ones");
                (proxy_port, metrics_port) = ports()?;
                bytes = proxy_config(proxy_port, metrics_port)?;
            }
            s.is_tun = tun;
            if tun {
                #[cfg(windows)]
                return start_tunnel(
                    s,
                    &state.data,
                    repo,
                    selected.into(),
                    (proxy_port, metrics_port),
                    version.into(),
                    hash,
                )
                .await;
                #[cfg(target_os = "android")]
                return start_android(&core, repo, selected, s, proxy_port, metrics_port).await;
                #[cfg(not(any(windows, target_os = "android")))]
                return Err(BackendError::new("TUN_FAILED", "Tunnel was not ready"));
            }
            start(&core, s, &bytes, proxy_port, metrics_port).await?;
            #[cfg(any(windows, target_os = "macos"))]
            {
                let repository = stripped(repo);
                s.base_server_id = Some(selected.into());
                s.base_outbound_hash = Some(outbound_fingerprint(repo, selected)?);
                s.base_repository = Some(repository.clone());
                s.prepared_repository = Some(repository);
                s.prepared_server_id = Some(selected.into());
                s.prepared_config_hash = Some(hash);
                s.prepared_core_version = Some(version.into());
                s.prepared_geo_hash = current_geo;
                s.active_proxy_tag = Some("proxy".into());
                s.live_outbound_tags.clear();
                s.pending_live_switch = None;
            }
            Ok(())
        })
    }
    fn prewarm<'a>(
        &self,
        state: &'a Arc<AppState>,
        repo: &'a Repository,
        selected: Option<&'a str>,
        session: &'a mut BackendSession,
    ) -> BackendFuture<'a, ()> {
        Box::pin(async move {
            let s = session;
            if s.started.is_some() {
                return Ok(());
            }
            if !tun_mode(repo) || selected.is_none() {
                return stop(s).await;
            }
            supported(repo)?;
            #[cfg(not(windows))]
            let _ = state;
            #[cfg(windows)]
            {
                let selected = selected.ok_or_else(BackendError::invalid)?;
                let hash = configuration_fingerprint(repo, selected, true)?;
                let outbound_hash = outbound_fingerprint(repo, selected)?;
                let geo = geo_fingerprint(&state.data);
                let core = state.core.read().await.clone();
                let version = core
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|s| s.to_str())
                    .unwrap_or(crate::xray::bundle::VERSION)
                    .to_owned();
                let alive = s
                    .helper
                    .as_ref()
                    .is_some_and(|h| !h.exited() && h.is_standby());
                let config_matches = if alive && s.is_tun && assets_match(s, &version, geo) {
                    update_running_core(state, repo, selected, hash, s).await
                } else {
                    false
                };
                match helper_plan(alive, config_matches) {
                    HelperPlan::Reuse => {
                        s.pending_live_switch = None;
                        return Ok(());
                    }
                    HelperPlan::Reload => {
                        let _startup = CORE_STARTUP.lock().await;
                        let (proxy_port, metrics_port) = ports()?;
                        let repository = stripped(repo);
                        let request = crate::platform::helper::StartTunnel {
                            core_version: version.clone(),
                            repository: (*repository).clone(),
                            selected: selected.into(),
                            proxy_port,
                            metrics_port,
                        };
                        s.helper
                            .as_mut()
                            .ok_or_else(BackendError::invalid)?
                            .reload(request, &state.data)
                            .await?;
                        note_prepared(
                            s,
                            selected,
                            hash,
                            &version,
                            geo,
                            outbound_hash,
                            repository,
                            proxy_port,
                            metrics_port,
                        );
                        log::info!("engine=xray TUN reloaded without a new elevation");
                        return Ok(());
                    }
                    HelperPlan::Launch => {
                        let _startup = CORE_STARTUP.lock().await;
                        if s.helper.is_some() {
                            stop(s).await?;
                        }
                        let (proxy_port, metrics_port) = ports()?;
                        let repository = stripped(repo);
                        let request = crate::platform::helper::StartTunnel {
                            core_version: version.clone(),
                            repository: (*repository).clone(),
                            selected: selected.into(),
                            proxy_port,
                            metrics_port,
                        };
                        s.helper = Some(
                            crate::platform::helper::start_standby(request, &state.data).await?,
                        );
                        note_prepared(
                            s,
                            selected,
                            hash,
                            &version,
                            geo,
                            outbound_hash,
                            repository,
                            proxy_port,
                            metrics_port,
                        );
                        log::info!("engine=xray TUN prepared without installing routes");
                    }
                }
            }
            Ok(())
        })
    }
    fn disconnect<'a>(
        &self,
        session: &'a mut BackendSession,
        keep_warm: bool,
    ) -> BackendFuture<'a, ()> {
        Box::pin(async move {
            let s = session;
            #[cfg(not(windows))]
            let _ = keep_warm;
            #[cfg(windows)]
            if keep_warm {
                if let Some(helper) = s.helper.as_mut().filter(|h| h.is_standby() && !h.exited()) {
                    if s.started.is_some() || !crate::platform::network::tunnel_defaults_absent() {
                        if let Err(error) = helper.deactivate().await {
                            log::warn!("engine=xray TUN standby release failed: {}", error.code);
                            return Err(error);
                        }
                    }
                    s.started = None;
                    return Ok(());
                }
            }
            stop(s).await
        })
    }
    fn update_routing<'a>(
        &self,
        state: &'a Arc<AppState>,
        selected: &'a str,
        before: &'a Repository,
        after: &'a Repository,
        session: &'a mut BackendSession,
    ) -> BackendFuture<'a, crate::engine::LiveRoutingStatus> {
        Box::pin(async move {
            #[cfg(any(windows, target_os = "macos"))]
            {
                apply_live_rules(state, selected, Some(before), after, session).await
            }
            #[cfg(not(any(windows, target_os = "macos")))]
            {
                Ok(crate::engine::LiveRoutingStatus::NeedsConnect)
            }
        })
    }
}
