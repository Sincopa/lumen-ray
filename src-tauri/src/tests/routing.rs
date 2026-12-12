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
fn vpn_applications_do_not_override_russian_direct_presets() {
    use crate::services::catalog_service::generate_preset_rules;
    use crate::storage::repository::{Rule, RuleMatcher};
    let node = uri::parse(VLESS, "sub").unwrap();
    let app = |id: &str, server_id: &str| Rule {
        id: id.into(),
        name: format!("{id}.exe"),
        matcher: RuleMatcher::Application,
        server_id: server_id.into(),
        enabled: true,
        preset_id: None,
        is_domain: false,
    };
    let mut repo = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    repo.rules = vec![app("chrome", "subscription"), app("torrent", "direct")];
    repo.rules
        .extend(generate_preset_rules("russia-optimized", "subscription").unwrap());
    let config =
        serde_json::to_value(config::build(&repo, &node.id, 10808, 10809, true).unwrap()).unwrap();
    let rules = config["routing"]["rules"].as_array().unwrap();
    let position = |f: &dyn Fn(&serde_json::Value) -> bool| rules.iter().position(f).unwrap();
    let process =
        |name: &'static str| move |r: &serde_json::Value| r["process"][0].as_str() == Some(name);
    let chrome = position(&process("chrome.exe"));
    let torrent = position(&process("torrent.exe"));
    let category_ru = position(&|r| r["domain"][0] == "geosite:category-ru");
    let geoip_ru = position(&|r| r["ip"][0] == "geoip:ru");
    assert!(category_ru < chrome && geoip_ru < chrome);
    assert!(torrent < category_ru, "direct applications stay absolute");
    assert_eq!(rules[chrome]["outboundTag"], "proxy");
    let catch_all = rules.last().unwrap();
    assert_eq!(catch_all["ip"], serde_json::json!(["0.0.0.0/0", "::/0"]));
    assert_eq!(catch_all["outboundTag"], "direct");
    assert!(position(&process("Discord.exe")) < chrome);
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
