use super::*;

#[test]
fn active_tun_reuse_requires_current_geo_and_core() {
    let directory = tempfile::tempdir().unwrap();
    let metadata = crate::xray::geo::metadata_path(directory.path());
    std::fs::create_dir_all(metadata.parent().unwrap()).unwrap();
    std::fs::write(&metadata, b"old-generation").unwrap();
    let node = crate::subscription::uri::parse("socks5://example.com:1080", "sub").unwrap();
    let mut repo = Repository {
        nodes: vec![node.clone()],
        ..Default::default()
    };
    repo.settings.dns_server = "1.1.1.1".into();
    let hash = configuration_fingerprint(&repo, &node.id, true).unwrap();
    let session = XraySession {
        prepared_config_hash: Some(hash),
        prepared_core_version: Some("test-version".into()),
        prepared_geo_hash: geo_fingerprint(directory.path()),
        ..Default::default()
    };
    assert!(assets_match(
        &session,
        "test-version",
        geo_fingerprint(directory.path())
    ));
    std::fs::write(&metadata, b"new-generation").unwrap();
    assert_eq!(
        session.prepared_config_hash,
        Some(configuration_fingerprint(&repo, &node.id, true).unwrap())
    );
    assert!(!assets_match(
        &session,
        "test-version",
        geo_fingerprint(directory.path())
    ));
    assert!(!assets_match(
        &session,
        "next-version",
        session.prepared_geo_hash
    ));
}

#[test]
fn credential_rotation_invalidates_base_and_dynamic_outbound_cache() {
    let node =
        crate::subscription::uri::parse("trojan://old-password@example.com:443#Server", "sub")
            .unwrap();
    let mut repo = Repository {
        nodes: vec![node.clone()],
        ..Default::default()
    };
    let hash = outbound_fingerprint(&repo, &node.id).unwrap();
    let mut session = XraySession {
        base_server_id: Some(node.id.clone()),
        base_outbound_hash: Some(hash),
        ..Default::default()
    };
    assert!(cached_outbound_matches(&session, &node.id, hash));
    repo.nodes[0].credential = "new-password".into();
    let rotated = outbound_fingerprint(&repo, &node.id).unwrap();
    assert!(!cached_outbound_matches(&session, &node.id, rotated));
    session.base_server_id = Some("other".into());
    session
        .live_outbound_tags
        .push((node.id.clone(), "live-tag".into(), hash));
    assert!(cached_outbound_matches(&session, &node.id, hash));
    assert!(!cached_outbound_matches(&session, &node.id, rotated));
}

#[cfg(windows)]
#[test]
fn live_helper_is_reloaded_instead_of_launched() {
    assert_eq!(helper_plan(true, true), HelperPlan::Reuse);
    assert_eq!(helper_plan(true, false), HelperPlan::Reload);
    assert_eq!(helper_plan(false, true), HelperPlan::Launch);
    assert_eq!(helper_plan(false, false), HelperPlan::Launch);
}

#[test]
fn switches_primary_outbound_without_changing_tun_and_keeps_rollback_route() {
    let first = crate::subscription::uri::parse(
        "vless://00000000-0000-4000-8000-000000000001@a.example:443?security=tls#A",
        "sub",
    )
    .unwrap();
    let second = crate::subscription::uri::parse(
        "vless://00000000-0000-4000-8000-000000000002@b.example:443?security=tls#B",
        "sub",
    )
    .unwrap();
    let mut repo = Repository {
        nodes: vec![first.clone(), second.clone()],
        routing_mode: "global".into(),
        ..Default::default()
    };
    repo.settings.dns_server = "1.1.1.1".into();
    let plan = live_switch_plan(
        &repo,
        &repo,
        &repo,
        (&first.id, &first.id, &second.id),
        "lumen-live-old",
        "lumen-live-next",
        (10808, 10809),
        true,
    )
    .unwrap()
    .unwrap();
    assert_eq!(plan.outbound["tag"], "lumen-live-next");
    assert_eq!(
        plan.forward_patch["routing"]["rules"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["outboundTag"],
        "lumen-live-next"
    );
    assert_eq!(
        plan.rollback_patch["routing"]["rules"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["outboundTag"],
        "lumen-live-old"
    );
    let old_config = serde_json::to_value(
        crate::xray::config::build(&repo, &first.id, 10808, 10809, true).unwrap(),
    )
    .unwrap();
    let new_config = serde_json::to_value(
        crate::xray::config::build(&repo, &second.id, 10808, 10809, true).unwrap(),
    )
    .unwrap();
    assert_eq!(old_config["inbounds"], new_config["inbounds"]);
    assert_eq!(old_config["dns"], new_config["dns"]);
}

#[tokio::test]
async fn bundled_xray_accepts_live_outbound_and_route_commands() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let core = crate::xray::bundle::prepare(&runtime, directory.path()).unwrap();
    let (proxy_port, metrics_port) = ports().unwrap();
    let config = serde_json::json!({
        "log":{"loglevel":"warning"},
        "api":{"tag":"lumen-api","listen":format!("127.0.0.1:{}", metrics_port + 2),"services":["RoutingService","HandlerService"]},
        "inbounds":[{"tag":"probe","listen":"127.0.0.1","port":proxy_port,"protocol":"socks","settings":{"auth":"noauth"}}],
        "outbounds":[{"tag":"proxy","protocol":"blackhole"}],
        "routing":{"rules":[{"type":"field","inboundTag":["probe"],"outboundTag":"proxy"}]}
    });
    let bytes = serde_json::to_vec(&config).unwrap();
    validate(&core, &bytes).await.unwrap();
    let mut session = XraySession::default();
    start(&core, &mut session, &bytes, proxy_port, metrics_port)
        .await
        .unwrap();
    let node = crate::subscription::uri::parse(
        "vless://00000000-0000-4000-8000-000000000001@example.com:443?security=tls#Local-Test",
        "local-test",
    )
    .unwrap();
    let outbound = crate::xray::config::outbound(&node, "lumen-live-test").unwrap();
    let result = async {
        run_live_outbound_add(&core, metrics_port + 2, &outbound).await?;
        run_live_routing_patch(
            &core,
            metrics_port + 2,
            &serde_json::json!({"routing":{"rules":[{"type":"field","inboundTag":["probe"],"outboundTag":"lumen-live-test"}]}}),
        )
        .await
    }
    .await;
    stop(&mut session).await.unwrap();
    result.unwrap();
}

#[tokio::test]
async fn system_proxy_core_takes_rules_live_and_restarts_for_servers() {
    use crate::storage::repository::{Rule, RuleMatcher};
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let state = AppState::open(directory.path().into(), runtime).unwrap();
    let first = crate::subscription::uri::parse(
        "vless://00000000-0000-4000-8000-000000000001@a.example:443?security=tls#A",
        "sub",
    )
    .unwrap();
    let second = crate::subscription::uri::parse(
        "vless://00000000-0000-4000-8000-000000000002@b.example:443?security=tls#B",
        "sub",
    )
    .unwrap();
    let mut global = Repository {
        nodes: vec![first.clone(), second.clone()],
        routing_mode: "global".into(),
        ..Default::default()
    };
    global.settings.network_mode = "proxy".into();
    global.settings.dns_server = "1.1.1.1".into();
    let mut rules = global.clone();
    rules.routing_mode = "rules".into();
    rules.rules.push(Rule {
        id: "site".into(),
        name: "example.org".into(),
        matcher: RuleMatcher::Domain,
        server_id: "subscription".into(),
        enabled: true,
        preset_id: None,
        is_domain: true,
    });
    let mut session = BackendSession::default();
    let result = async {
        XrayBackend
            .connect(&state, &global, &first.id, &mut session)
            .await?;
        let started = session.started;
        assert!(started.is_some());
        let ports = (session.proxy_port, session.metrics_port);
        assert_eq!(
            XrayBackend
                .update_routing(&state, &first.id, &global, &rules, &mut session)
                .await?,
            crate::engine::LiveRoutingStatus::Applied
        );
        XrayBackend
            .connect(&state, &rules, &second.id, &mut session)
            .await?;
        let s = &mut session;
        assert_eq!(s.prepared_server_id.as_deref(), Some(second.id.as_str()));
        assert!(s.pending_live_switch.is_none());
        assert_ne!(s.started, started);
        assert_eq!((s.proxy_port, s.metrics_port), ports);
        let started = s.started;
        let mut toggled = rules.clone();
        toggled.rules[0].enabled = false;
        assert_eq!(
            XrayBackend
                .update_routing(&state, &second.id, &rules, &toggled, &mut session)
                .await?,
            crate::engine::LiveRoutingStatus::Applied
        );
        let s = &mut session;
        assert_eq!(
            apply_live_rules(&state, &second.id, None, &global, s).await?,
            crate::engine::LiveRoutingStatus::Applied
        );
        assert_eq!(s.started, started);
        Ok::<_, BackendError>(())
    }
    .await;
    stop(&mut session).await.unwrap();
    result.unwrap();
}
