use super::*;

#[test]
fn rule_model_backward_compatibility_migration() {
    use crate::storage::repository::{Rule, RuleMatcher};

    let legacy_domain = r#"{
        "id": "leg-dom",
        "name": "example.com",
        "isDomain": true,
        "serverId": "direct",
        "enabled": true
    }"#;
    let rule: Rule = serde_json::from_str(legacy_domain).unwrap();
    assert_eq!(rule.matcher, RuleMatcher::Domain);
    assert!(rule.is_domain);
    assert_eq!(rule.id, "leg-dom");

    let legacy_app = r#"{
        "id": "leg-app",
        "name": "discord.exe",
        "isDomain": false,
        "serverId": "subscription",
        "enabled": true
    }"#;
    let rule: Rule = serde_json::from_str(legacy_app).unwrap();
    assert_eq!(rule.matcher, RuleMatcher::Application);
    assert!(!rule.is_domain);

    let geosite_rule = r#"{
        "id": "geo-s",
        "name": "category-ru",
        "matcher": "geosite",
        "serverId": "direct",
        "enabled": true
    }"#;
    let rule: Rule = serde_json::from_str(geosite_rule).unwrap();
    assert_eq!(rule.matcher, RuleMatcher::Geosite);
    assert!(!rule.is_domain);

    let geoip_rule = r#"{
        "id": "geo-i",
        "name": "ru",
        "matcher": "geoip",
        "serverId": "direct",
        "enabled": true
    }"#;
    let rule: Rule = serde_json::from_str(geoip_rule).unwrap();
    assert_eq!(rule.matcher, RuleMatcher::Geoip);

    let serialized = serde_json::to_value(&rule).unwrap();
    assert_eq!(serialized["matcher"], "geoip");
    assert_eq!(serialized["isDomain"], false);
}

#[test]
fn geo_rules_xray_config_compilation() {
    use crate::storage::repository::{Rule, RuleMatcher};

    let node = uri::parse(VLESS, "sub").unwrap();
    let mut repo = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };

    repo.rules = vec![
        Rule {
            id: "r1".into(),
            name: "private".into(),
            matcher: RuleMatcher::Geoip,
            server_id: "direct".into(),
            enabled: true,
            preset_id: None,
            is_domain: false,
        },
        Rule {
            id: "r2".into(),
            name: "geosite:antifilter".into(),
            matcher: RuleMatcher::Geosite,
            server_id: "subscription".into(),
            enabled: true,
            preset_id: None,
            is_domain: false,
        },
        Rule {
            id: "r3".into(),
            name: "category-ru".into(),
            matcher: RuleMatcher::Geosite,
            server_id: "block".into(),
            enabled: true,
            preset_id: None,
            is_domain: false,
        },
        Rule {
            id: "r4".into(),
            name: "geoip:ru".into(),
            matcher: RuleMatcher::Geoip,
            server_id: "direct".into(),
            enabled: true,
            preset_id: None,
            is_domain: false,
        },
    ];

    let value =
        serde_json::to_value(config::build(&repo, &node.id, 10808, 10809, true).unwrap()).unwrap();

    assert_eq!(value["routing"]["domainStrategy"], "IPIfNonMatch");

    let rules = value["routing"]["rules"].as_array().unwrap();
    let rule =
        |pred: &dyn Fn(&serde_json::Value) -> bool| rules.iter().find(|rule| pred(rule)).unwrap();

    let private = rule(&|rule| rule["ip"][0] == "geoip:private");
    assert!(private.get("domain").is_none());
    assert_eq!(private["outboundTag"], "direct");

    let blocked = rule(&|rule| rule["domain"][0] == "geosite:ru-blocked");
    assert!(blocked.get("ip").is_none());
    assert_eq!(blocked["outboundTag"], "proxy");

    let category_ru = rule(&|rule| rule["domain"][0] == "geosite:category-ru");
    assert_eq!(category_ru["outboundTag"], "block");

    let geoip_ru = rule(&|rule| rule["ip"][0] == "geoip:ru");
    assert_eq!(geoip_ru["outboundTag"], "direct");

    let last = rules.last().unwrap();
    assert_eq!(last["ip"], serde_json::json!(["0.0.0.0/0", "::/0"]));
    assert!(last.get("network").is_none());
    assert_eq!(last["outboundTag"], "direct");

    let catch_all_target = |preset_id: Option<&str>| {
        let mut everything = repo.clone();
        everything.rules.push(Rule {
            id: "everything".into(),
            name: "match".into(),
            matcher: RuleMatcher::Final,
            server_id: "subscription".into(),
            enabled: true,
            preset_id: preset_id.map(Into::into),
            is_domain: false,
        });
        let value =
            serde_json::to_value(config::build(&everything, &node.id, 10808, 10809, true).unwrap())
                .unwrap();
        let last = value["routing"]["rules"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        assert_eq!(last["ip"], serde_json::json!(["0.0.0.0/0", "::/0"]));
        last["outboundTag"].clone()
    };
    assert_eq!(catch_all_target(None), "proxy");
    assert_eq!(catch_all_target(Some("subscription:sub")), "direct");

    repo.rules = vec![Rule {
        id: "bad".into(),
        name: "geosite:category-ru".into(),
        matcher: RuleMatcher::Geoip,
        server_id: "direct".into(),
        enabled: true,
        preset_id: None,
        is_domain: false,
    }];
    assert!(config::build(&repo, &node.id, 10808, 10809, true).is_err());

    repo.rules = vec![Rule {
        id: "bad2".into(),
        name: "ext:bad.dat:ru".into(),
        matcher: RuleMatcher::Geosite,
        server_id: "direct".into(),
        enabled: true,
        preset_id: None,
        is_domain: false,
    }];
    assert!(config::build(&repo, &node.id, 10808, 10809, true).is_err());
}

#[test]
fn preset_application_idempotency_and_preservation() {
    use crate::services::catalog_service::generate_preset_rules;

    let rules = generate_preset_rules("russia-optimized", "sub-1").unwrap();
    assert_eq!(rules.len(), 13);
    assert_eq!(
        rules.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        vec![
            "Discord.exe",
            "private",
            "category-ru",
            "ru-available-only-inside",
            "ru",
            "category-ai-!cn",
            "discord",
            "telegram",
            "youtube",
            "ru-blocked",
            "telegram",
            "ru-blocked",
            "ru-blocked-community"
        ]
    );
    assert_eq!(rules[9].server_id, "sub-1");
    assert_eq!(
        rules
            .iter()
            .find(|rule| rule.name == "Discord.exe")
            .unwrap()
            .matcher,
        crate::storage::repository::RuleMatcher::Application
    );
    for r in &rules {
        assert_eq!(r.preset_id.as_deref(), Some("russia-optimized"));
    }

    let bb = generate_preset_rules("bypass-blocking", "sub-1").unwrap();
    assert_eq!(bb.len(), 8);
    assert!(bb
        .iter()
        .any(|r| r.name == "ru-blocked"
            && r.matcher == crate::storage::repository::RuleMatcher::Geosite));
    let rd = generate_preset_rules("russia-direct", "sub-1").unwrap();
    assert_eq!(
        rd.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        vec!["private", "category-ru", "ru-available-only-inside", "ru"]
    );

    assert_eq!(
        crate::storage::repository::normalize_geo_tag("GeoSite:category-ru", "geosite").unwrap(),
        "category-ru"
    );
    assert_eq!(
        crate::storage::repository::normalize_geo_tag("GEOSITE:antifilter", "geosite").unwrap(),
        "ru-blocked"
    );
    assert_eq!(
        crate::storage::repository::normalize_geo_tag("GeoIP:ru", "geoip").unwrap(),
        "ru"
    );
    assert_eq!(
        crate::storage::repository::normalize_geo_tag("GEOIP:private", "geoip").unwrap(),
        "private"
    );

    let json_str = r#"{"kind":"applyPreset","presetId":"russia-optimized"}"#;
    let mutation: crate::services::catalog_service::Mutation =
        serde_json::from_str(json_str).unwrap();
    match mutation {
        crate::services::catalog_service::Mutation::ApplyPreset { preset_id } => {
            assert_eq!(preset_id, "russia-optimized");
        }
        _ => panic!("Expected ApplyPreset"),
    }

    let json_rm = r#"{"kind":"removePreset","presetId":"russia-optimized"}"#;
    let mutation_rm: crate::services::catalog_service::Mutation =
        serde_json::from_str(json_rm).unwrap();
    match mutation_rm {
        crate::services::catalog_service::Mutation::RemovePreset { preset_id } => {
            assert_eq!(preset_id, "russia-optimized");
        }
        _ => panic!("Expected RemovePreset"),
    }
}

#[tokio::test]
async fn geo_presets_real_xray_outbound_selection_and_dns_priority() {
    use crate::services::catalog_service::{generate_preset_rules, ordered_rules};
    use crate::storage::repository::{Rule, RuleMatcher};
    use tokio::io::AsyncWriteExt;
    let node = uri::parse(VLESS, "sub").unwrap();
    let mut repo = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    let manual = Rule {
        id: "manual".into(),
        name: "203.0.113.10".into(),
        matcher: RuleMatcher::Domain,
        server_id: "block".into(),
        enabled: true,
        preset_id: None,
        is_domain: true,
    };
    let mut expected = None;
    for order in [
        ["russia-direct", "bypass-blocking"],
        ["bypass-blocking", "russia-direct"],
    ] {
        repo.rules = vec![manual.clone()];
        for preset in order {
            repo.rules
                .extend(generate_preset_rules(preset, "subscription").unwrap());
        }
        let ordered: Vec<_> = ordered_rules(&repo.rules).into_iter().cloned().collect();
        if let Some(expected) = &expected {
            assert_eq!(&ordered, expected);
        } else {
            expected = Some(ordered);
        }
    }
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let data = tempfile::tempdir().unwrap();
    let core = bundle::prepare(&runtime, data.path()).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut config =
        serde_json::to_value(config::build(&repo, &node.id, 10808, 10809, false).unwrap()).unwrap();
    let rules = config["routing"]["rules"].as_array().unwrap();
    assert!(
        rules
            .iter()
            .position(|r| r["outboundTag"] == "dns")
            .unwrap()
            < rules.iter().position(|r| r["ip"].is_array()).unwrap()
    );
    assert_eq!(rules[0]["inboundTag"][0], "dns-query");
    crate::engine::xray::validate(&core, &serde_json::to_vec(&config).unwrap())
        .await
        .unwrap();
    let tun = config::build(&repo, &node.id, 10808, 10809, true).unwrap();
    crate::engine::xray::validate(&core, &serde_json::to_vec(&tun).unwrap())
        .await
        .unwrap();
    config["log"] = serde_json::json!({"loglevel":"info"});
    config["inbounds"] = serde_json::json!([{"tag":"diagnostic","protocol":"http","listen":"127.0.0.1","port":port}]);
    config["dns"] = serde_json::json!({"hosts":{
        "ip-only.test":"203.0.113.10", "www.youtube.com":"77.88.55.77",
        "rr1.googlevideo.com":"77.88.55.77", "youtubei.googleapis.com":"77.88.55.77",
        "i.ytimg.com":"77.88.55.77", "yandex.ru":"77.88.55.77", "fallback.test":"203.0.113.20"
    }});
    config["outbounds"] = serde_json::json!([
        {"tag":"direct","protocol":"blackhole"}, {"tag":"proxy","protocol":"blackhole"},
        {"tag":"block","protocol":"blackhole"}, {"tag":"dns","protocol":"blackhole"}
    ]);
    config.as_object_mut().unwrap().remove("metrics");
    let output = tempfile::NamedTempFile::new().unwrap();
    drop(listener);
    let mut child = crate::engine::xray::command(&core)
        .args(["run", "-config", "stdin:"])
        .stdin(std::process::Stdio::piped())
        .stdout(output.as_file().try_clone().unwrap())
        .stderr(output.as_file().try_clone().unwrap())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&config).unwrap())
        .await
        .unwrap();
    let ready = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            if tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
                .await
                .is_ok()
            {
                return;
            }
            if let Some(status) = child.try_wait().unwrap() {
                let logs = std::fs::read_to_string(output.path()).unwrap();
                panic!("Xray exited before opening its HTTP inbound ({status}):\n{logs}");
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        ready.is_ok(),
        "Xray did not open its HTTP inbound within 10 seconds:\n{}",
        std::fs::read_to_string(output.path()).unwrap()
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).unwrap())
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap();
    let cases = [
        ("ip-only.test", "block"),
        ("www.youtube.com", "proxy"),
        ("rr1.googlevideo.com", "proxy"),
        ("youtubei.googleapis.com", "proxy"),
        ("i.ytimg.com", "proxy"),
        ("yandex.ru", "direct"),
        ("fallback.test", "direct"),
    ];
    for (host, _) in cases {
        let _ = client.get(format!("http://{host}/")).send().await;
    }
    for _ in 0..100 {
        let logs = String::from_utf8_lossy(&std::fs::read(output.path()).unwrap()).into_owned();
        if cases.iter().all(|(host, target)| {
            logs.contains(&format!("taking detour [{target}] for [tcp:{host}:80]"))
        }) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    child.kill().await.unwrap();
    child.wait().await.unwrap();
    let logs = std::fs::read_to_string(output.path()).unwrap();
    for (host, target) in cases {
        assert!(
            logs.contains(&format!("taking detour [{target}] for [tcp:{host}:80]")),
            "No expected route for {host}; Xray logs:\n{logs}"
        );
    }
    repo.rules.retain(|r| r.name != "youtube");
    let value =
        serde_json::to_value(config::build(&repo, &node.id, 10808, 10809, false).unwrap()).unwrap();
    assert!(!value.to_string().contains("geosite:youtube"));
}

#[tokio::test]
async fn geo_database_delivery_and_initialization() {
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let temp_data = tempfile::tempdir().unwrap();

    let info = crate::xray::geo::info(temp_data.path());
    assert_eq!(info.status, "missing");

    crate::xray::geo::ensure_initialized(&runtime, temp_data.path()).unwrap();

    let info = crate::xray::geo::info(temp_data.path());
    assert_eq!(info.status, "ready");
    assert_eq!(info.version, crate::xray::geo::BUNDLED_GEO_VERSION);
    assert_eq!(info.source, crate::xray::geo::GEO_SOURCE_NAME);

    let geoip = crate::xray::geo::active_dir(temp_data.path())
        .unwrap()
        .join("geoip.dat");
    let geosite = crate::xray::geo::active_dir(temp_data.path())
        .unwrap()
        .join("geosite.dat");
    assert!(geoip.is_file());
    assert!(geosite.is_file());
    assert!(std::fs::metadata(&geoip).unwrap().len() > 100_000);
    assert!(std::fs::metadata(&geosite).unwrap().len() > 1_000_000);
}

#[test]
fn saved_rules_move_to_the_runetfreedom_categories() {
    use crate::services::catalog_service::migrate_geo_tags;
    use crate::storage::repository::{Rule, RuleMatcher};
    let row = |id: &str, name: &str, matcher, server: &str, preset: Option<&str>| Rule {
        id: id.into(),
        name: name.into(),
        matcher,
        server_id: server.into(),
        enabled: true,
        preset_id: preset.map(Into::into),
        is_domain: false,
    };
    let mut repo = Repository::default();
    for (name, matcher, server) in [
        ("private", RuleMatcher::Geoip, "direct"),
        ("category-ru", RuleMatcher::Geosite, "direct"),
        ("ru", RuleMatcher::Geoip, "direct"),
        ("antifilter", RuleMatcher::Geosite, "node-1"),
        ("antifilter-community", RuleMatcher::Geosite, "node-1"),
        ("antifilter", RuleMatcher::Geoip, "node-1"),
        ("antifilter-community", RuleMatcher::Geoip, "node-1"),
    ] {
        repo.rules
            .push(row(name, name, matcher, server, Some("bypass-blocking")));
    }
    repo.rules
        .push(row("a", "antifilter", RuleMatcher::Geosite, "direct", None));
    repo.rules.push(row(
        "b",
        "antifilter-community",
        RuleMatcher::Geosite,
        "direct",
        None,
    ));
    repo.rules
        .push(row("c", "google", RuleMatcher::Geosite, "node-2", None));
    assert!(migrate_geo_tags(&mut repo));
    let names = |preset: Option<&str>| {
        let mut names: Vec<_> = repo
            .rules
            .iter()
            .filter(|r| r.preset_id.as_deref() == preset)
            .map(|r| (r.name.clone(), r.server_id.clone()))
            .collect();
        names.sort();
        names
    };
    let preset = names(Some("bypass-blocking"));
    assert!(preset.contains(&("ru-blocked".into(), "node-1".into())));
    assert!(preset.contains(&("ru-blocked-community".into(), "node-1".into())));
    assert!(!preset
        .iter()
        .any(|(name, _)| name.starts_with("antifilter")));
    assert_eq!(
        names(None),
        [
            ("google".to_string(), "node-2".to_string()),
            ("ru-blocked".to_string(), "direct".to_string())
        ]
    );
    let migrated = repo.rules.clone();
    assert!(!migrate_geo_tags(&mut repo));
    assert_eq!(repo.rules, migrated);
}

#[test]
fn a_database_from_the_old_source_is_replaced_by_the_bundled_one() {
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let data = tempfile::tempdir().unwrap();
    crate::xray::geo::ensure_initialized(&runtime, data.path()).unwrap();
    let path = crate::xray::geo::metadata_path(data.path());
    let mut meta: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let generation = meta["generation"].clone();
    meta["source"] = "NetworkKeeper/v2ray-rules-ru".into();
    std::fs::write(&path, serde_json::to_vec(&meta).unwrap()).unwrap();
    assert!(crate::xray::geo::info(data.path()).valid);
    crate::xray::geo::ensure_initialized(&runtime, data.path()).unwrap();
    let info = crate::xray::geo::info(data.path());
    assert_eq!(info.source, crate::xray::geo::GEO_SOURCE_NAME);
    assert_eq!(info.version, crate::xray::geo::BUNDLED_GEO_VERSION);
    let meta: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_ne!(meta["generation"], generation);
}
