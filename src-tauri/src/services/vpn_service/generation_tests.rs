use super::*;

#[tokio::test]
async fn cancellation_wakes_waiters_without_a_polling_interval() {
    let counter = std::sync::atomic::AtomicU64::new(1);
    let changed = tokio::sync::Notify::new();
    let waiting = generation_changed(&counter, &changed, 1);
    tokio::pin!(waiting);
    tokio::select! {
        biased;
        _ = &mut waiting => panic!("the current generation must keep waiting"),
        _ = tokio::task::yield_now() => {},
    }
    counter.store(2, Ordering::Release);
    changed.notify_waiters();
    tokio::time::timeout(Duration::from_secs(1), waiting)
        .await
        .unwrap();
}

#[tokio::test]
async fn cancellation_before_registration_is_not_lost() {
    let counter = std::sync::atomic::AtomicU64::new(2);
    let changed = tokio::sync::Notify::new();
    changed.notify_waiters();
    tokio::time::timeout(
        Duration::from_secs(1),
        generation_changed(&counter, &changed, 1),
    )
    .await
    .unwrap();
}

#[cfg(windows)]
#[tokio::test]
async fn best_candidates_keep_fresh_quality_order_and_default_to_selected() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let state = AppState::open(directory.path().into(), runtime).unwrap();
    let selected = crate::subscription::uri::parse("socks5://a.example:1080", "sub").unwrap();
    let faster = crate::subscription::uri::parse("socks5://b.example:1080", "sub").unwrap();
    {
        let mut repo = state.repository.write().await;
        repo.nodes = vec![selected.clone(), faster.clone()];
        repo.settings.server_selection = "best".into();
    }
    assert_eq!(
        connection_candidates(&state, &selected.id).await[0],
        selected.id
    );
    {
        let mut quality = state.server_quality.write().await;
        quality
            .entry(selected.id.clone())
            .or_default()
            .record(Some(500));
        quality
            .entry(faster.id.clone())
            .or_default()
            .record(Some(20));
    }
    assert_eq!(
        connection_candidates(&state, &selected.id).await[0],
        faster.id
    );
}

#[cfg(windows)]
#[tokio::test]
async fn a_pick_made_while_disconnected_stops_background_retries() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let state = AppState::open(directory.path().into(), runtime).unwrap();
    let old = crate::subscription::uri::parse("socks5://a.example:1080", "first").unwrap();
    let new = crate::subscription::uri::parse("socks5://b.example:1080", "second").unwrap();
    {
        let mut repo = state.repository.write().await;
        repo.nodes = vec![old.clone(), new.clone()];
        repo.selected_server_id = Some(old.id.clone());
    }
    assert!(!picked_elsewhere(&state, &old.id).await);
    let generation = state.connection_generation.load(Ordering::Acquire);
    super::super::catalog_service::mutate(
        &state,
        super::super::catalog_service::Mutation::SelectServer { id: new.id.clone() },
    )
    .await
    .unwrap();
    assert_eq!(
        state.connection_generation.load(Ordering::Acquire),
        generation
    );
    assert!(picked_elsewhere(&state, &old.id).await);
    assert!(!picked_elsewhere(&state, &new.id).await);
}

#[cfg(windows)]
#[tokio::test]
async fn lead_members_are_saved_and_dropped_with_their_auto_server() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let state = AppState::open(directory.path().into(), runtime).unwrap();
    let mut auto = crate::subscription::uri::parse("socks5://a.example:1080", "sub").unwrap();
    auto.balancer = Some(crate::domain::node::BalancerOptions {
        tag: "auto".into(),
        selector: vec!["proxy".into()],
        strategy: serde_json::json!({"type": "leastPing"}),
        observatory: None,
        burst_observatory: None,
        outbounds: vec![
            serde_json::json!({"tag": "proxy-1", "protocol": "socks"}),
            serde_json::json!({"tag": "proxy-2", "protocol": "socks"}),
        ],
    });
    let plain = crate::subscription::uri::parse("socks5://b.example:1080", "sub").unwrap();
    state.repository.write().await.nodes = vec![auto.clone(), plain.clone()];
    let catalog = super::super::catalog_service::set_balancer_lead;
    catalog(&state, &auto.id, "proxy-2").await.unwrap();
    catalog(&state, &auto.id, "missing").await.unwrap();
    catalog(&state, &plain.id, "proxy-1").await.unwrap();
    let leads = state.repository.read().await.balancer_leads.clone();
    assert_eq!(leads.len(), 1);
    assert_eq!(leads[&auto.id], "proxy-2");
    assert_eq!(state.store.load().unwrap().balancer_leads, leads);
}

#[test]
fn local_adapter_failures_stop_candidate_rotation() {
    let local = |code, message| local_tunnel_failure(&BackendError::new(code, message));
    assert!(local("CORE_START_FAILED", "Wintun adapter startup failed"));
    assert!(local(
        "CORE_START_FAILED",
        "Windows tunnel route setup failed"
    ));
    assert!(local(
        "TUN_ADAPTER_TIMEOUT",
        "Windows did not make the tunnel adapter ready"
    ));
    assert!(!local(
        "CORE_START_FAILED",
        "Xray exited before the tunnel was ready"
    ));
    assert!(!local("SERVER_UNREACHABLE", "Server did not answer"));
}

#[test]
fn a_newer_request_supersedes_a_ticket_taken_before_waiting() {
    let generation = std::sync::atomic::AtomicU64::new(0);
    let first = begin_generation(&generation, None).unwrap();
    let second = begin_generation(&generation, None).unwrap();
    assert_eq!(
        begin_generation(&generation, Some(first)).unwrap_err().code,
        "CANCELLED"
    );
    assert_eq!(
        begin_generation(&generation, Some(second)).unwrap(),
        second + 1
    );
}

#[test]
fn connection_check_defaults_off_for_new_and_legacy_settings() {
    let defaults = crate::storage::repository::Settings::default();
    assert!(!defaults.connection_check);
    let mut value = serde_json::to_value(&defaults).unwrap();
    value.as_object_mut().unwrap().remove("connectionCheck");
    let legacy: crate::storage::repository::Settings = serde_json::from_value(value).unwrap();
    assert!(!legacy.connection_check);
}

#[test]
fn disconnect_cancels_pending_recovery_and_old_transaction_rollback() {
    let generation = std::sync::atomic::AtomicU64::new(0);
    let pending = begin_generation(&generation, None).unwrap();
    generation.fetch_add(1, Ordering::AcqRel);
    assert_eq!(
        begin_generation(&generation, Some(pending))
            .unwrap_err()
            .code,
        "CANCELLED"
    );
    assert_eq!(generation.load(Ordering::Acquire), 2);
    assert_eq!(begin_generation(&generation, None).unwrap(), 3);
    assert!(begin_generation(&generation, Some(2)).is_err());
}
