//! Loopback-only startup checks. These never enable a system proxy or TUN,
//! contact a subscription provider, or use the user's saved repository.
#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
async fn foreground_and_probe_startups_share_ports_safely() {
    use crate::{
        engine::{
            xray::{XrayBackend, XraySession},
            CoreBackend,
        },
        storage::repository::Repository,
    };
    let data = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let state = crate::app::state::AppState::open(data.path().into(), runtime).unwrap();
    let node = crate::subscription::uri::parse("socks5://127.0.0.1:9#Local", "fixture").unwrap();
    let mut repo = Repository {
        nodes: vec![node.clone()],
        ..Default::default()
    };
    repo.settings.network_mode = "proxy".into();
    repo.settings.auto_routing = false;
    *state.repository.write().await = repo.clone();
    let mut session = XraySession::default();
    let mut probes = tokio::task::JoinSet::new();
    for _ in 0..4 {
        let state = state.clone();
        let id = node.id.clone();
        probes.spawn(async move {
            crate::services::latency_service::isolated_core(&state, &id, false).await
        });
    }
    let started = std::time::Instant::now();
    let result = XrayBackend
        .connect(&state, &repo, &node.id, &mut session)
        .await;
    let startup_ms = started.elapsed().as_millis();
    let mut running = Vec::new();
    while let Some(probe) = probes.join_next().await {
        running.push(probe.unwrap());
    }
    let mut ports = vec![session.proxy_port];
    for probe in running.iter().flatten() {
        ports.push(probe.proxy_port);
    }
    ports.sort_unstable();
    ports.dedup();
    let previous_start = session.started;
    let reuse_at = std::time::Instant::now();
    let reuse = if result.is_ok() {
        XrayBackend
            .connect(&state, &repo, &node.id, &mut session)
            .await
    } else {
        result.clone()
    };
    let reuse_ms = reuse_at.elapsed().as_millis();
    let reused = session.started == previous_start;
    let disconnect_at = std::time::Instant::now();
    let stopped = XrayBackend.disconnect(&mut session, false).await;
    let disconnect_ms = disconnect_at.elapsed().as_millis();
    let ready_count = running.iter().flatten().count();
    for probe in running.into_iter().flatten() {
        probe.stop().await;
    }
    result.unwrap();
    reuse.unwrap();
    stopped.unwrap();
    assert_eq!(ready_count, 4, "every concurrent probe must start");
    assert_eq!(
        ports.len(),
        5,
        "all cores must have distinct bound SOCKS ports"
    );
    assert!(
        reused,
        "an unchanged connection must reuse the running core"
    );
    eprintln!(
        "local proxy: startup={startup_ms} ms, reuse={reuse_ms} ms, disconnect={disconnect_ms} ms"
    );
}
