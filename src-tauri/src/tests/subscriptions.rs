use super::*;

#[test]
fn uri_variants_and_stable_identity() {
    let node = uri::parse(VLESS, "sub").unwrap();
    assert_eq!(node.transport.path, "/vpn");
    assert_eq!(
        node.id,
        uri::parse(&VLESS.replace("#Example", "#Renamed"), "sub")
            .unwrap()
            .id
    );
    assert_ne!(node.id, uri::parse(VLESS, "other").unwrap().id);
    for (query, network) in [
        ("type=xhttp&security=tls", "xhttp"),
        ("type=grpc&security=tls&serviceName=test", "grpc"),
        (
            "type=raw&security=reality&sni=example.com&pbk=test&sid=abcd&flow=xtls-rprx-vision",
            "raw",
        ),
    ] {
        let input = format!("vless://00000000-0000-4000-8000-000000000001@example.com:443?{query}");
        assert_eq!(
            uri::parse(&input, "sub").unwrap().transport.network,
            network
        );
    }
    assert!(uri::parse(&format!("{VLESS}&allowInsecure=1"), "sub").is_ok());
    assert!(uri::parse("trojan://password@example.com:443?allowInsecure=1", "sub").is_err());
    assert!(uri::parse("vless://id@example.com:0", "sub").is_err());
}
#[test]
fn protocols_and_base64() {
    use base64::Engine;
    let vmess=base64::engine::general_purpose::STANDARD.encode(r#"{"v":"2","ps":"test","add":"example.com","port":443,"id":"00000000-0000-4000-8000-000000000001","net":"ws","tls":"tls"}"#);
    assert!(uri::parse(&format!("vmess://{vmess}"), "sub").is_ok());
    assert_eq!(
        uri::parse("trojan://a%40b@example.com:443", "sub")
            .unwrap()
            .credential,
        "a@b"
    );
    let auth = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode("aes-256-gcm:password");
    assert_eq!(
        uri::parse(&format!("ss://{auth}@example.com:8388"), "sub")
            .unwrap()
            .method,
        "aes-256-gcm"
    );
    let list = format!("{VLESS}\n{VLESS}\nhysteria2://not-supported");
    let parsed = parser::parse(
        &base64::engine::general_purpose::STANDARD.encode(list),
        "sub",
    )
    .unwrap();
    assert_eq!(parsed.nodes.len(), 1);
    assert_eq!(parsed.diagnostics.len(), 1);
}
#[test]
fn accepts_plain_vless_subscriptions_from_public_servers() {
    use base64::Engine;

    let link = "vless://00000000-0000-4000-8000-000000000001@203.0.113.10:443?encryption=none&security=none&type=tcp#Plain-VLESS";
    let encoded = base64::engine::general_purpose::STANDARD.encode(link);
    let parsed = parser::parse(&encoded, "plain-vless").unwrap();

    assert_eq!(parsed.nodes.len(), 1);
    assert!(parsed.diagnostics.is_empty());
    assert_eq!(parsed.nodes[0].security.kind, "none");
    assert_eq!(parsed.nodes[0].transport.network, "tcp");
    assert!(config::outbound(&parsed.nodes[0], "proxy").is_ok());
}
#[test]
fn yaml_json_and_config_routing() {
    let yaml="proxies:\n  - name: test\n    type: trojan\n    server: example.com\n    port: 443\n    password: secret\n";
    let node = parser::parse(yaml, "sub").unwrap().nodes.remove(0);
    let outbound = config::outbound(&node, "test").unwrap();
    assert_eq!(
        parser::parse(&outbound.to_string(), "sub").unwrap().nodes[0].address,
        "example.com"
    );
    let repo = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    let generated =
        serde_json::to_value(config::build(&repo, &node.id, 1080, 1081, true).unwrap()).unwrap();
    assert_eq!(
        generated["routing"]["rules"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()["outboundTag"],
        "direct"
    );
    assert_eq!(
        generated["inbounds"][1]["settings"]["autoOutboundsInterface"],
        "auto"
    );
    assert_eq!(generated["metrics"]["listen"], "127.0.0.1:1081");
}
#[test]
fn probe_outbounds_bind_to_the_physical_interface() {
    let node = uri::parse(VLESS, "sub").unwrap();
    let repo = Repository {
        nodes: vec![node.clone()],
        ..Default::default()
    };
    let mut generated =
        serde_json::to_value(config::build(&repo, &node.id, 10808, 10809, false).unwrap()).unwrap();
    config::bind_outbounds(&mut generated, "Ethernet");
    let outbounds = generated["outbounds"].as_array().unwrap();
    let by_tag = |tag: &str| outbounds.iter().find(|o| o["tag"] == tag).unwrap();
    let stream = &by_tag("proxy")["streamSettings"];
    assert_eq!(stream["sockopt"]["interface"], "Ethernet");
    assert_eq!(stream["network"], "ws");
    assert_eq!(stream["wsSettings"]["path"], "/vpn");
    for tag in ["direct", "block", "dns"] {
        assert!(by_tag(tag)["streamSettings"].is_null());
    }
}
#[cfg(windows)]
#[test]
fn physical_interface_is_never_the_tunnel() {
    let name = crate::platform::network::physical_interface();
    eprintln!("Physical interface: {name:?}");
    assert!(name.is_none_or(|name| !name.is_empty() && !name.eq_ignore_ascii_case("LumenTun")));
}
#[test]
fn discord_uses_the_vpn_and_other_traffic_stays_direct() {
    use crate::services::catalog_service::generate_preset_rules;
    let node = uri::parse(VLESS, "sub").unwrap();
    let mut repo = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    repo.rules = generate_preset_rules("russia-optimized", "subscription").unwrap();
    let config =
        serde_json::to_value(config::build(&repo, &node.id, 10808, 10809, true).unwrap()).unwrap();
    let rules = config["routing"]["rules"].as_array().unwrap();
    let discord = rules
        .iter()
        .position(|rule| rule["process"][0] == "Discord.exe")
        .unwrap();
    let category_ru = rules
        .iter()
        .position(|rule| rule["domain"][0] == "geosite:category-ru")
        .unwrap();
    let geoip_ru = rules
        .iter()
        .position(|rule| rule["ip"][0] == "geoip:ru")
        .unwrap();
    assert!(discord < category_ru && discord < geoip_ru);
    assert_eq!(rules[discord]["outboundTag"], "proxy");
    assert!(rules
        .iter()
        .any(|rule| rule["domain"][0] == "geosite:discord" && rule["outboundTag"] == "proxy"));
    assert_eq!(rules.last().unwrap()["outboundTag"], "direct");
    assert!(rules.iter().all(|rule| rule["network"] != "udp"));
}
#[test]
fn discord_media_leaves_a_server_that_drops_it() {
    use crate::services::catalog_service::generate_preset_rules;
    let node = uri::parse(VLESS, "sub").unwrap();
    let fallback = uri::parse(
        "vless://00000000-0000-4000-8000-000000000002@fallback.example.com:443?type=tcp&security=tls&sni=fallback.example.com#Fallback",
        "sub",
    )
    .unwrap();
    let mut repo = Repository {
        nodes: vec![node.clone(), fallback.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    repo.rules = generate_preset_rules("russia-optimized", "subscription").unwrap();
    let config_of = |repo: &Repository| {
        serde_json::to_value(config::build(repo, &node.id, 10808, 10809, true).unwrap()).unwrap()
    };
    let is_voice =
        |rule: &&serde_json::Value| rule["network"] == "udp" && rule["process"].is_array();
    let voice_of = |config: &serde_json::Value| {
        config["routing"]["rules"]
            .as_array()
            .unwrap()
            .iter()
            .find(is_voice)
            .cloned()
    };
    assert!(voice_of(&config_of(&repo)).is_none());

    let before = repo.clone();
    repo.discord_voice_routes
        .insert(node.id.clone(), fallback.id.clone());
    let config = config_of(&repo);
    let rules = config["routing"]["rules"].as_array().unwrap();
    let voice = rules.iter().position(|rule| is_voice(&rule)).unwrap();
    let discord = rules
        .iter()
        .position(|rule| rule["process"][0] == "Discord.exe" && rule["network"].is_null())
        .unwrap();
    assert!(voice < discord);
    assert_eq!(rules[voice]["outboundTag"], fallback.id.as_str());
    assert_eq!(rules[voice]["port"], "19294-19344,50000-50100");
    for name in [
        "Discord.exe",
        "discord.exe",
        "DiscordPTB.exe",
        "DiscordCanary.exe",
    ] {
        assert!(rules[voice]["process"]
            .as_array()
            .unwrap()
            .iter()
            .any(|value| value == name));
    }
    assert!(config["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .any(|outbound| outbound["tag"] == fallback.id.as_str()));
    let probe = rules
        .iter()
        .position(|rule| rule["inboundTag"][0] == "probe")
        .unwrap();
    assert!(probe < voice);
    #[cfg(any(windows, target_os = "macos"))]
    {
        let plan = config::live_routing_plan(&before, &repo, &node.id, true)
            .unwrap()
            .unwrap();
        assert_eq!(plan.added_outbounds.len(), 1);
        assert_eq!(plan.added_outbounds[0]["tag"], fallback.id.as_str());
    }

    let mut direct = repo.clone();
    direct
        .discord_voice_routes
        .insert(node.id.clone(), "direct".into());
    assert_eq!(
        voice_of(&config_of(&direct)).unwrap()["outboundTag"],
        "direct"
    );

    let mut missing = repo.clone();
    missing
        .discord_voice_routes
        .insert(node.id.clone(), "gone".into());
    assert_eq!(
        voice_of(&config_of(&missing)).unwrap()["outboundTag"],
        "direct"
    );

    let mut global = repo.clone();
    global.routing_mode = "global".into();
    assert!(voice_of(&config_of(&global)).is_some());

    let mut other = repo.clone();
    other.discord_voice_routes = [("another-server".to_string(), "direct".to_string())].into();
    assert!(voice_of(&config_of(&other)).is_none());

    let mut blocked = repo.clone();
    blocked.rules.push(crate::storage::repository::Rule {
        id: "block-discord".into(),
        name: "C:\\Apps\\discord.exe".into(),
        matcher: crate::storage::repository::RuleMatcher::Application,
        server_id: "block".into(),
        enabled: true,
        preset_id: None,
        is_domain: false,
    });
    assert!(voice_of(&config_of(&blocked)).is_none());
}
#[test]
fn subscription_routing_from_clash_and_incy() {
    use base64::Engine;
    let yaml = r#"proxies:
  - name: Poland
    type: trojan
    server: example.com
    port: 443
    password: secret
rules:
  - GEOSITE,CATEGORY-RU,DIRECT
  - GEOIP,RU,DIRECT
  - PROCESS-NAME,Discord.exe,Poland
  - DOMAIN-SUFFIX,example.net,Poland
  - MATCH,Poland
"#;
    let parsed = parser::parse(yaml, "sub").unwrap();
    assert_eq!(parsed.nodes.len(), 1);
    let names: Vec<_> = parsed.rules.iter().map(|rule| rule.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["category-ru", "ru", "Discord.exe", "example.net", "match"]
    );
    assert_eq!(parsed.rules[0].server_id, "direct");
    assert_eq!(parsed.rules[2].server_id, parsed.nodes[0].id);
    assert_eq!(
        parsed.rules[4].matcher,
        crate::storage::repository::RuleMatcher::Final
    );
    assert_eq!(parsed.rules[4].server_id, parsed.nodes[0].id);

    let profile = r#"{"Name":"Example VPN","GlobalProxy":"true","DirectSites":["geosite:category-ru"],"DirectIp":["geoip:ru"],"BlockSites":["geosite:category-ads-all"],"ProxySites":["example.org"]}"#;
    let link = format!(
        "incy://routing/onadd/{}",
        base64::engine::general_purpose::STANDARD.encode(profile)
    );
    let body = format!("{VLESS}\n{link}");
    let parsed = parser::parse(&body, "provider").unwrap();
    assert_eq!(parsed.nodes.len(), 1);
    assert!(parsed.diagnostics.is_empty());
    assert!(parsed
        .rules
        .iter()
        .any(|rule| rule.name == "category-ru" && rule.server_id == "direct"));
    assert!(parsed
        .rules
        .iter()
        .any(|rule| rule.name == "category-ads-all" && rule.server_id == "block"));
    assert!(parsed.rules.iter().any(|rule| rule.name == "example.org"));
    assert_eq!(
        parsed.rules.last().unwrap().matcher,
        crate::storage::repository::RuleMatcher::Final
    );
    assert_eq!(parsed.rules.last().unwrap().server_id, "subscription");

    let off = format!("{VLESS}\nincy://routing/off");
    let parsed = parser::parse(&off, "provider").unwrap();
    assert!(parsed.routing_off);
    assert!(parsed.rules.is_empty());
}
