use super::*;

#[test]
fn ip_rules_and_default_direct() {
    use crate::storage::repository::{Rule, RuleMatcher};
    let node = uri::parse(VLESS, "sub").unwrap();
    let mut repo = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    for name in [
        "203.0.113.0/24",
        "2001:db8::/32",
        "203.0.113.1",
        "example.com/",
    ] {
        repo.rules = vec![Rule {
            id: "rule".into(),
            name: name.into(),
            matcher: RuleMatcher::Domain,
            server_id: "subscription".into(),
            enabled: true,
            preset_id: None,
            is_domain: true,
        }];
        let value =
            serde_json::to_value(config::build(&repo, &node.id, 10808, 10809, true).unwrap())
                .unwrap();
        let key = if name.starts_with("example") {
            "domain"
        } else {
            "ip"
        };
        assert!(value["routing"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r[key].is_array() && r["outboundTag"] == "proxy"));
    }
    repo.rules[0].name = "203.0.113.0/99".into();
    assert!(config::build(&repo, &node.id, 10808, 10809, true).is_err());
}
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn disabling_a_rule_can_replace_live_routing_without_restarting_tun() {
    use crate::storage::repository::{Rule, RuleMatcher};
    let node = uri::parse(VLESS, "sub").unwrap();
    let mut before = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    before.rules.push(Rule {
        id: "steam".into(),
        name: "steam.exe".into(),
        matcher: RuleMatcher::Application,
        server_id: "subscription".into(),
        enabled: true,
        preset_id: None,
        is_domain: false,
    });
    let mut after = before.clone();
    after.rules[0].enabled = false;
    let patch = config::live_routing_patch(&before, &after, &node.id, true)
        .unwrap()
        .unwrap();
    assert!(!patch["routing"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .any(|rule| rule["process"]
            .as_array()
            .is_some_and(|processes| processes.iter().any(|process| process == "steam.exe"))));
    assert!(config::live_routing_patch(&after, &before, &node.id, true)
        .unwrap()
        .is_some());
    let mut removed = before.clone();
    removed.rules.clear();
    assert!(
        config::live_routing_patch(&before, &removed, &node.id, true)
            .unwrap()
            .is_some()
    );
}
#[cfg(windows)]
#[test]
fn tun_captures_ipv6_only_when_the_physical_network_has_it() {
    let node = uri::parse(VLESS, "sub").unwrap();
    let repo = Repository {
        nodes: vec![node.clone()],
        ..Default::default()
    };
    let config =
        serde_json::to_value(config::build(&repo, &node.id, 10808, 10809, true).unwrap()).unwrap();
    let tun = config["inbounds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|inbound| inbound["protocol"] == "tun")
        .unwrap();
    let routes = tun["settings"]["autoSystemRoutingTable"]
        .as_array()
        .unwrap();
    assert_eq!(routes[0], "0.0.0.0/0");
    assert_eq!(
        routes.iter().any(|route| route == "::/0"),
        crate::platform::network::physical_ipv6_available()
    );
}
#[test]
fn manual_rules_and_per_rule_servers_override_all_presets() {
    use crate::services::{
        auto_routing::PRESET as AUTO_PRESET, catalog_service::generate_preset_rules,
    };
    use crate::storage::repository::{Rule, RuleMatcher};
    let estonia = uri::parse(VLESS, "sub").unwrap();
    let germany = uri::parse(
        "vless://00000000-0000-4000-8000-000000000002@de.example:443?security=tls&sni=de.example#DE",
        "sub",
    )
    .unwrap();
    let app = |id: &str, name: &str, server_id: &str| Rule {
        id: id.into(),
        name: name.into(),
        matcher: RuleMatcher::Application,
        server_id: server_id.into(),
        enabled: true,
        preset_id: None,
        is_domain: false,
    };
    let mut repo = Repository {
        nodes: vec![estonia.clone(), germany.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    // Presets, subscription rules and auto rules are added BEFORE manual rules
    // to verify evaluation order does not depend on insertion order.
    repo.rules
        .extend(generate_preset_rules("russia-optimized", "subscription").unwrap());
    repo.rules.push(Rule {
        id: "sub-ai".into(),
        name: "category-ai-!cn".into(),
        matcher: RuleMatcher::Geosite,
        server_id: "subscription".into(),
        enabled: true,
        preset_id: Some("subscription:sub".into()),
        is_domain: false,
    });
    repo.rules.push(Rule {
        id: "auto-ai".into(),
        name: "googleapis.com".into(),
        matcher: RuleMatcher::Domain,
        server_id: "subscription".into(),
        enabled: true,
        preset_id: Some(AUTO_PRESET.into()),
        is_domain: true,
    });
    repo.rules.extend([
        app("antigravity", "Antigravity.exe", &germany.id),
        app("discord-de", "Discord.exe", &germany.id),
        app("torrent", "torrent.exe", "direct"),
    ]);

    let config =
        serde_json::to_value(config::build(&repo, &estonia.id, 10808, 10809, true).unwrap())
            .unwrap();
    let rules = config["routing"]["rules"].as_array().unwrap();
    let position = |f: &dyn Fn(&serde_json::Value) -> bool| rules.iter().position(f).unwrap();
    let process = |name: &'static str, tag: &str| {
        let tag = tag.to_owned();
        move |r: &serde_json::Value| {
            r["process"][0].as_str() == Some(name)
                && r["outboundTag"].as_str() == Some(tag.as_str())
        }
    };

    let antigravity = position(&process("Antigravity.exe", &germany.id));
    let manual_discord = position(&process("Discord.exe", &germany.id));
    let preset_discord = position(&process("Discord.exe", "proxy"));
    let torrent = position(&process("torrent.exe", "direct"));
    let sub_ai =
        position(&|r| r["domain"][0] == "geosite:category-ai-!cn" && r["outboundTag"] == "proxy");
    let auto_ai = position(&|r| r["domain"][0] == "domain:googleapis.com");
    let category_ru = position(&|r| r["domain"][0] == "geosite:category-ru");
    let geoip_ru = position(&|r| r["ip"][0] == "geoip:ru");
    let ru_blocked = position(&|r| r["domain"][0] == "geosite:ru-blocked");

    assert!(antigravity < sub_ai);
    assert!(antigravity < auto_ai);
    assert!(antigravity < preset_discord);
    assert!(antigravity < category_ru);
    assert!(antigravity < geoip_ru);
    assert!(antigravity < ru_blocked);
    assert!(manual_discord < preset_discord);
    assert!(torrent < sub_ai);
    assert!(sub_ai < auto_ai && auto_ai < preset_discord);

    assert!(config["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .any(|ob| ob["tag"] == germany.id && ob["settings"]["address"] == "de.example"));
    let catch_all = rules.last().unwrap();
    assert_eq!(catch_all["ip"], serde_json::json!(["0.0.0.0/0", "::/0"]));
    assert_eq!(catch_all["outboundTag"], "direct");
}

#[test]
fn customized_preset_service_beats_broad_ru_blocked_list() {
    use crate::services::catalog_service::generate_preset_rules;
    let estonia = uri::parse(VLESS, "sub").unwrap();
    let germany = uri::parse(
        "vless://00000000-0000-4000-8000-000000000002@de.example:443?security=tls&sni=de.example#DE",
        "sub",
    )
    .unwrap();
    let mut rules = generate_preset_rules("russia-optimized", "subscription").unwrap();
    for rule in &mut rules {
        if rule.name == "youtube" || rule.name == "telegram" {
            rule.server_id = germany.id.clone();
        }
    }
    let repo = Repository {
        nodes: vec![estonia.clone(), germany.clone()],
        routing_mode: "rules".into(),
        rules,
        ..Default::default()
    };
    let config =
        serde_json::to_value(config::build(&repo, &estonia.id, 10808, 10809, true).unwrap())
            .unwrap();
    let compiled = config["routing"]["rules"].as_array().unwrap();
    let pos = |f: &dyn Fn(&serde_json::Value) -> bool| compiled.iter().position(f).unwrap();
    let youtube = pos(&|r| r["domain"][0] == "geosite:youtube");
    let ru_blocked_site = pos(&|r| r["domain"][0] == "geosite:ru-blocked");
    let telegram_ip = pos(&|r| r["ip"][0] == "geoip:telegram");
    let ru_blocked_ip = pos(&|r| r["ip"][0] == "geoip:ru-blocked");
    assert!(youtube < ru_blocked_site);
    assert_eq!(compiled[youtube]["outboundTag"], germany.id);
    assert_eq!(compiled[ru_blocked_site]["outboundTag"], "proxy");
    assert!(telegram_ip < ru_blocked_ip);
    assert_eq!(compiled[telegram_ip]["outboundTag"], germany.id);
    assert_eq!(compiled[ru_blocked_ip]["outboundTag"], "proxy");
}

#[tokio::test]
async fn balancer_server_works_as_a_per_rule_target_and_live_patch() {
    use crate::storage::repository::{Rule, RuleMatcher};
    let estonia = uri::parse(VLESS, "sub").unwrap();
    let balancer_sub = serde_json::json!([{
        "remarks": "🇩🇪 Авто",
        "outbounds": [
            {
                "tag": "proxy-1",
                "protocol": "vless",
                "settings": {"vnext": [{"address": "203.0.113.11", "port": 443, "users": [{"id": "00000000-0000-4000-8000-000000000001", "encryption": "none"}]}]},
                "streamSettings": {"network": "tcp", "security": "tls", "tlsSettings": {"serverName": "de1.example"}}
            },
            {
                "tag": "proxy-2",
                "protocol": "vless",
                "settings": {"vnext": [{"address": "203.0.113.12", "port": 443, "users": [{"id": "00000000-0000-4000-8000-000000000002", "encryption": "none"}]}]},
                "streamSettings": {"network": "tcp", "security": "tls", "tlsSettings": {"serverName": "de2.example"}}
            },
            {"tag": "direct", "protocol": "freedom"}
        ],
        "routing": {"balancers": [{"tag": "auto-de", "selector": ["proxy"], "strategy": {"type": "leastPing"}}]}
    }]);
    let germany_balancer = parser::parse(&balancer_sub.to_string(), "sub")
        .unwrap()
        .nodes
        .remove(0);
    assert!(germany_balancer.balancer.is_some());

    let mut before = Repository {
        nodes: vec![estonia.clone(), germany_balancer.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    before.settings.dns_server = "1.1.1.1".into();
    before
        .balancer_leads
        .insert(germany_balancer.id.clone(), "proxy-2".into());

    let mut after = before.clone();
    after.rules.push(Rule {
        id: "antigravity".into(),
        name: "Antigravity.exe".into(),
        matcher: RuleMatcher::Application,
        server_id: germany_balancer.id.clone(),
        enabled: true,
        preset_id: None,
        is_domain: false,
    });

    let built = config::build(&after, &estonia.id, 10808, 10809, false).unwrap();
    let value = serde_json::to_value(&built).unwrap();
    let added = value["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|ob| ob["tag"] == germany_balancer.id)
        .expect("per-rule balancer outbound must exist");
    assert_eq!(added["settings"]["address"], "203.0.113.12");
    assert!(added["settings"].get("vnext").is_none());

    #[cfg(any(windows, target_os = "macos"))]
    {
        let plan = config::live_routing_plan(&before, &after, &estonia.id, true)
            .unwrap()
            .expect("adding a balancer-targeted rule must stay on the live path");
        assert_eq!(plan.added_outbounds.len(), 1);
        assert_eq!(plan.added_outbounds[0]["tag"], germany_balancer.id);
    }

    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let core = bundle::prepare(&runtime, directory.path()).unwrap();
    crate::engine::xray::validate(&core, &serde_json::to_vec(&built).unwrap())
        .await
        .unwrap();
}

#[cfg(windows)]
#[test]
fn kill_switch_respects_manual_vpn_server_override_and_still_blocks_direct() {
    use crate::storage::repository::{Rule, RuleMatcher};
    let estonia = uri::parse(VLESS, "sub").unwrap();
    let germany = uri::parse(
        "vless://00000000-0000-4000-8000-000000000002@de.example:443?security=tls&sni=de.example#DE",
        "sub",
    )
    .unwrap();
    let mut repo = Repository {
        nodes: vec![estonia.clone(), germany.clone()],
        routing_mode: "rules".into(),
        rules: vec![
            Rule {
                id: "ag".into(),
                name: "Antigravity.exe".into(),
                matcher: RuleMatcher::Application,
                server_id: germany.id.clone(),
                enabled: true,
                preset_id: None,
                is_domain: false,
            },
            Rule {
                id: "leak".into(),
                name: "Leaky.exe".into(),
                matcher: RuleMatcher::Application,
                server_id: "direct".into(),
                enabled: true,
                preset_id: None,
                is_domain: false,
            },
        ],
        ..Default::default()
    };
    repo.kill_switch.enabled = true;
    repo.kill_switch.apps = vec![
        r"C:\Apps\Antigravity.exe".into(),
        r"C:\Apps\Leaky.exe".into(),
    ];

    let config =
        serde_json::to_value(config::build(&repo, &estonia.id, 10808, 10809, true).unwrap())
            .unwrap();
    let rules = config["routing"]["rules"].as_array().unwrap();
    let first_ag = rules
        .iter()
        .find(|r| {
            r["process"]
                .as_array()
                .is_some_and(|procs| procs.iter().any(|p| p == "Antigravity.exe"))
        })
        .unwrap();
    assert_eq!(first_ag["outboundTag"], germany.id);

    let first_leaky = rules
        .iter()
        .find(|r| {
            r["process"]
                .as_array()
                .is_some_and(|procs| procs.iter().any(|p| p == "Leaky.exe"))
        })
        .unwrap();
    assert_eq!(
        first_leaky["outboundTag"], "proxy",
        "kill switch must prevent a listed app from leaking to direct"
    );
}

#[test]
fn discord_voice_fallback_for_selected_server_does_not_hijack_manual_server_rule() {
    use crate::storage::repository::{Rule, RuleMatcher};
    let estonia = uri::parse(VLESS, "sub").unwrap();
    let germany = uri::parse(
        "vless://00000000-0000-4000-8000-000000000002@de.example:443?security=tls&sni=de.example#DE",
        "sub",
    )
    .unwrap();
    let mut repo = Repository {
        nodes: vec![estonia.clone(), germany.clone()],
        routing_mode: "rules".into(),
        rules: vec![Rule {
            id: "discord-de".into(),
            name: "Discord.exe".into(),
            matcher: RuleMatcher::Application,
            server_id: germany.id.clone(),
            enabled: true,
            preset_id: None,
            is_domain: false,
        }],
        ..Default::default()
    };
    repo.discord_voice_routes
        .insert(estonia.id.clone(), "direct".into());
    let config =
        serde_json::to_value(config::build(&repo, &estonia.id, 10808, 10809, true).unwrap())
            .unwrap();
    let rules = config["routing"]["rules"].as_array().unwrap();
    assert!(
        rules.iter().all(|r| r["network"] != "udp"),
        "Estonia's direct voice fallback must not override manual Discord -> Germany"
    );
}
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn switching_routing_modes_keeps_the_active_tun_configuration() {
    use crate::storage::repository::{Rule, RuleMatcher};
    let node = uri::parse(VLESS, "sub").unwrap();
    let mut rules = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    rules.rules.push(Rule {
        id: "steam".into(),
        name: "steam.exe".into(),
        matcher: RuleMatcher::Application,
        server_id: "subscription".into(),
        enabled: true,
        preset_id: None,
        is_domain: false,
    });
    let mut global = rules.clone();
    global.routing_mode = "global".into();
    let rules_config =
        serde_json::to_value(config::build(&rules, &node.id, 10808, 10809, true).unwrap()).unwrap();
    let global_config =
        serde_json::to_value(config::build(&global, &node.id, 10808, 10809, true).unwrap())
            .unwrap();
    for field in ["inbounds", "outbounds", "dns"] {
        assert_eq!(
            rules_config[field], global_config[field],
            "{field} changed across modes"
        );
    }
    assert_eq!(
        rules_config["routing"]["domainStrategy"],
        global_config["routing"]["domainStrategy"]
    );
    assert_eq!(global_config["routing"]["domainStrategy"], "IPIfNonMatch");
    assert_eq!(
        global_config["routing"]["rules"][0]["inboundTag"][0],
        "dns-query"
    );
    assert!(config::live_routing_patch(&rules, &global, &node.id, true)
        .unwrap()
        .is_some());
    assert!(config::live_routing_patch(&global, &rules, &node.id, true)
        .unwrap()
        .is_some());
    assert_eq!(
        global_config["routing"]["rules"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["outboundTag"],
        "proxy"
    );
    assert_eq!(
        rules_config["routing"]["rules"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["outboundTag"],
        "direct"
    );
}
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn switching_routing_modes_keeps_the_system_proxy_configuration() {
    let node = uri::parse(VLESS, "sub").unwrap();
    let mut rules = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    rules.settings.network_mode = "proxy".into();
    rules.settings.dns_server = "1.1.1.1".into();
    let mut global = rules.clone();
    global.routing_mode = "global".into();
    let rules_config =
        serde_json::to_value(config::build(&rules, &node.id, 10808, 10809, false).unwrap())
            .unwrap();
    let global_config =
        serde_json::to_value(config::build(&global, &node.id, 10808, 10809, false).unwrap())
            .unwrap();
    for field in ["inbounds", "outbounds", "dns"] {
        assert_eq!(
            rules_config[field], global_config[field],
            "{field} changed across modes"
        );
    }
    assert_eq!(
        rules_config["routing"]["domainStrategy"],
        global_config["routing"]["domainStrategy"]
    );
    assert!(config::live_routing_patch(&rules, &global, &node.id, false)
        .unwrap()
        .is_some());
    assert!(config::live_routing_patch(&global, &rules, &node.id, false)
        .unwrap()
        .is_some());
}
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn dns_policy_keeps_mode_and_geo_rules_on_the_live_path() {
    use crate::storage::repository::{Rule, RuleMatcher};
    let node = uri::parse(VLESS, "sub").unwrap();
    let mut rules = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    rules.settings.dns_policy.enabled = true;
    rules.settings.dns_policy.direct = "9.9.9.9".into();
    rules.rules.extend([
        Rule {
            id: "geo-site".into(),
            name: "ru-blocked".into(),
            matcher: RuleMatcher::Geosite,
            server_id: "subscription".into(),
            enabled: true,
            preset_id: None,
            is_domain: false,
        },
        Rule {
            id: "geo-ip".into(),
            name: "ru".into(),
            matcher: RuleMatcher::Geoip,
            server_id: "direct".into(),
            enabled: true,
            preset_id: None,
            is_domain: false,
        },
    ]);
    let mut global = rules.clone();
    global.routing_mode = "global".into();
    let rules_config =
        serde_json::to_value(config::build(&rules, &node.id, 10808, 10809, true).unwrap()).unwrap();
    let global_config =
        serde_json::to_value(config::build(&global, &node.id, 10808, 10809, true).unwrap())
            .unwrap();
    for field in ["inbounds", "outbounds", "dns"] {
        assert_eq!(
            rules_config[field], global_config[field],
            "{field} changed across modes"
        );
    }
    assert!(config::live_routing_patch(&rules, &global, &node.id, true)
        .unwrap()
        .is_some());
    assert!(config::live_routing_patch(&global, &rules, &node.id, true)
        .unwrap()
        .is_some());
    let mut added = rules.clone();
    added.rules.push(Rule {
        id: "extra-site".into(),
        name: "google".into(),
        matcher: RuleMatcher::Geosite,
        server_id: "subscription".into(),
        enabled: true,
        preset_id: None,
        is_domain: false,
    });
    let added_config =
        serde_json::to_value(config::build(&added, &node.id, 10808, 10809, true).unwrap()).unwrap();
    assert_eq!(rules_config["dns"], added_config["dns"]);
    assert_eq!(rules_config["inbounds"], added_config["inbounds"]);
    assert_eq!(rules_config["outbounds"], added_config["outbounds"]);
    assert!(config::live_routing_patch(&rules, &added, &node.id, true)
        .unwrap()
        .is_some());
}
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn rule_for_another_server_is_a_live_outbound_and_route() {
    use crate::storage::repository::{Rule, RuleMatcher};
    let first = uri::parse(VLESS, "sub").unwrap();
    let second = uri::parse(
        "vless://00000000-0000-4000-8000-000000000002@b.example:443?security=tls#B",
        "sub",
    )
    .unwrap();
    let mut before = Repository {
        nodes: vec![first.clone(), second.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    before.settings.dns_server = "1.1.1.1".into();
    before.settings.dns_policy.enabled = true;
    before.settings.dns_policy.direct = "9.9.9.9".into();
    let mut after = before.clone();
    after.rules.push(Rule {
        id: "other".into(),
        name: "example.org".into(),
        matcher: RuleMatcher::Domain,
        server_id: second.id.clone(),
        enabled: true,
        preset_id: None,
        is_domain: true,
    });
    let before_config =
        serde_json::to_value(config::build(&before, &first.id, 10808, 10809, true).unwrap())
            .unwrap();
    let after_config =
        serde_json::to_value(config::build(&after, &first.id, 10808, 10809, true).unwrap())
            .unwrap();
    assert_eq!(before_config["dns"], after_config["dns"]);
    assert_eq!(before_config["inbounds"], after_config["inbounds"]);
    let plan = config::live_routing_plan(&before, &after, &first.id, true)
        .unwrap()
        .unwrap();
    assert_eq!(plan.added_outbounds.len(), 1);
    assert_eq!(plan.added_outbounds[0]["tag"], second.id);
    assert!(plan.patch["routing"]["rules"]
        .as_array()
        .unwrap()
        .iter()
        .any(|rule| rule["outboundTag"] == second.id && rule["domain"][0] == "domain:example.org"));
}

#[tokio::test]
async fn save_rules_mutation_places_manual_rules_above_presets() {
    use crate::services::catalog_service::{mutate, Mutation};
    use crate::storage::repository::{Rule, RuleMatcher};
    let dir = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let state = crate::app::state::AppState::open(dir.path().to_path_buf(), runtime).unwrap();
    let estonia = uri::parse(VLESS, "sub").unwrap();
    let germany = uri::parse(
        "vless://00000000-0000-4000-8000-000000000002@de.example:443?security=tls&sni=de.example#DE",
        "sub",
    )
    .unwrap();
    {
        let mut repo = state.repository.write().await;
        repo.nodes = vec![estonia.clone(), germany.clone()];
        repo.selected_server_id = Some(estonia.id.clone());
        repo.routing_mode = "rules".into();
        state.store.save(&repo).unwrap();
    }
    mutate(
        &state,
        Mutation::ApplyPreset {
            preset_id: "russia-optimized".into(),
        },
    )
    .await
    .unwrap();
    mutate(
        &state,
        Mutation::SaveRules {
            rules: vec![Rule {
                id: "manual-ag".into(),
                name: "Antigravity.exe".into(),
                matcher: RuleMatcher::Application,
                server_id: germany.id.clone(),
                enabled: true,
                preset_id: None,
                is_domain: false,
            }],
        },
    )
    .await
    .unwrap();
    let repo = state.repository.read().await;
    assert_eq!(repo.rules[0].id, "manual-ag");
    assert_eq!(repo.rules[0].server_id, germany.id);
}

#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
async fn bundled_xray_routes_manual_and_per_service_server_overrides_before_presets() {
    use crate::services::catalog_service::generate_preset_rules;
    use crate::storage::repository::{Rule, RuleMatcher};
    use tokio::io::AsyncWriteExt;

    let estonia = uri::parse(VLESS, "sub").unwrap();
    let germany = uri::parse(
        "vless://00000000-0000-4000-8000-000000000002@de.example:443?security=tls&sni=de.example#DE",
        "sub",
    )
    .unwrap();
    let mut rules = generate_preset_rules("russia-optimized", "subscription").unwrap();
    for rule in &mut rules {
        if rule.name == "youtube" {
            rule.server_id = germany.id.clone();
        }
    }
    rules.push(Rule {
        id: "manual-ai".into(),
        name: "gemini.google.com".into(),
        matcher: RuleMatcher::Domain,
        server_id: germany.id.clone(),
        enabled: true,
        preset_id: None,
        is_domain: true,
    });
    let repo = Repository {
        nodes: vec![estonia.clone(), germany.clone()],
        routing_mode: "rules".into(),
        rules,
        ..Default::default()
    };

    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let data = tempfile::tempdir().unwrap();
    let core = bundle::prepare(&runtime, data.path()).unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut config =
        serde_json::to_value(config::build(&repo, &estonia.id, 10808, 10809, false).unwrap())
            .unwrap();
    config["log"] = serde_json::json!({"loglevel":"info"});
    config["inbounds"] = serde_json::json!([{"tag":"diagnostic","protocol":"http","listen":"127.0.0.1","port":port}]);
    config["dns"] = serde_json::json!({"hosts":{
        "www.youtube.com":"77.88.55.77",
        "gemini.google.com":"203.0.113.30",
        "discord.com":"203.0.113.31",
        "yandex.ru":"77.88.55.77"
    }});
    config["outbounds"] = serde_json::json!([
        {"tag":"proxy","protocol":"blackhole"},
        {"tag":germany.id,"protocol":"blackhole"},
        {"tag":"direct","protocol":"blackhole"},
        {"tag":"block","protocol":"blackhole"},
        {"tag":"dns","protocol":"blackhole"}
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
                panic!("Xray exited early ({status}):\n{logs}");
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(ready.is_ok());
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).unwrap())
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .unwrap();
    let cases = [
        ("gemini.google.com", germany.id.as_str()),
        ("www.youtube.com", germany.id.as_str()),
        ("discord.com", "proxy"),
        ("yandex.ru", "direct"),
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
            "No expected route for {host} -> {target}; Xray logs:\n{logs}"
        );
    }
}
