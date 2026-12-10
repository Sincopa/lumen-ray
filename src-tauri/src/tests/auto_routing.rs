//! Automatic routing in the generated Xray config and in the rule order.

use crate::{
    services::auto_routing::PRESET,
    storage::repository::{Repository, Rule, RuleMatcher},
    subscription::uri,
    xray::config,
};

fn rule(id: &str, name: &str, server: &str, preset: Option<&str>) -> Rule {
    Rule {
        id: id.into(),
        name: name.into(),
        matcher: RuleMatcher::Domain,
        server_id: server.into(),
        enabled: true,
        preset_id: preset.map(str::to_owned),
        is_domain: true,
    }
}

fn routing_rules(repo: &Repository, id: &str) -> Vec<serde_json::Value> {
    let value = serde_json::to_value(config::build(repo, id, 10808, 10809, true).unwrap()).unwrap();
    value["routing"]["rules"].as_array().unwrap().clone()
}

fn position(rules: &[serde_json::Value], domain: &str) -> Option<usize> {
    rules
        .iter()
        .position(|r| r["domain"] == serde_json::json!([domain]))
}

#[test]
fn automatic_direct_rules_apply_in_global_mode_too() {
    let node = uri::parse(super::VLESS, "sub").unwrap();
    let repo = Repository {
        nodes: vec![node.clone()],
        routing_mode: "global".into(),
        rules: vec![
            rule("auto-bank", "bank.example", "direct", Some(PRESET)),
            rule("manual", "manual.example", "direct", None),
        ],
        ..Default::default()
    };
    let rules = routing_rules(&repo, &node.id);
    let bank = position(&rules, "domain:bank.example").expect("automatic rule compiled");
    assert_eq!(rules[bank]["outboundTag"], "direct");
    assert!(bank < rules.len() - 1, "the catch-all stays last");
    assert_eq!(
        position(&rules, "domain:manual.example"),
        None,
        "global mode still ignores manual rules"
    );
}

#[cfg(not(target_os = "android"))]
#[test]
fn automatic_routing_reads_routes_and_checks_the_direct_path_through_the_core() {
    let node = uri::parse(super::VLESS, "sub").unwrap();
    let mut repo = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        ..Default::default()
    };
    repo.settings.auto_routing = true;
    let value =
        serde_json::to_value(config::build(&repo, &node.id, 10808, 10809, true).unwrap()).unwrap();
    assert_eq!(value["log"]["loglevel"], "info");
    let inbound = value["inbounds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|inbound| inbound["tag"] == "probe-direct")
        .expect("direct check inbound");
    assert_eq!(inbound["listen"], "127.0.0.1");
    assert_eq!(inbound["port"], 10812);
    assert_eq!(inbound["protocol"], "socks");
    let rules = value["routing"]["rules"].as_array().unwrap();
    let direct = rules
        .iter()
        .position(|r| r["inboundTag"] == serde_json::json!(["probe-direct"]))
        .expect("direct check route");
    assert_eq!(rules[direct]["outboundTag"], "direct");
    let first_site = rules
        .iter()
        .position(|r| r.get("domain").is_some() || r.get("ip").is_some())
        .unwrap();
    assert!(
        direct < first_site,
        "the check route precedes every site rule"
    );

    repo.settings.auto_routing = false;
    let value =
        serde_json::to_value(config::build(&repo, &node.id, 10808, 10809, true).unwrap()).unwrap();
    assert_eq!(value["log"]["loglevel"], "warning");
    assert!(!value.to_string().contains("probe-direct"));
}

#[test]
fn automatic_rules_follow_manual_rules_and_precede_presets() {
    let mut preset = rule(
        "russia-optimized-geosite-category-ru",
        "category-ru",
        "direct",
        Some("russia-optimized"),
    );
    preset.matcher = RuleMatcher::Geosite;
    preset.is_domain = false;
    let rules = vec![
        rule("auto-a", "a.example", "subscription", Some(PRESET)),
        preset,
        rule("manual", "m.example", "direct", None),
    ];
    let ordered: Vec<&str> = crate::services::catalog_service::ordered_rules(&rules)
        .into_iter()
        .map(|r| r.id.as_str())
        .collect();
    assert_eq!(
        ordered,
        ["manual", "auto-a", "russia-optimized-geosite-category-ru"]
    );
}

#[test]
fn web_verification_follows_the_vpn_and_keeps_manual_overrides() {
    let node = uri::parse(super::VLESS, "sub").unwrap();
    let mut site = rule("spaceship", "spaceship", "subscription", Some(PRESET));
    site.matcher = RuleMatcher::Geosite;
    let mut repo = Repository {
        nodes: vec![node.clone()],
        routing_mode: "rules".into(),
        rules: vec![site],
        ..Default::default()
    };
    let rules = routing_rules(&repo, &node.id);
    let challenge = position(&rules, "domain:challenges.cloudflare.com")
        .expect("shared verification dependency");
    assert_eq!(rules[challenge]["outboundTag"], "proxy");
    repo.rules.push(rule(
        "override",
        "challenges.cloudflare.com",
        "direct",
        None,
    ));
    let rules = routing_rules(&repo, &node.id);
    assert_eq!(
        rules[position(&rules, "domain:challenges.cloudflare.com").unwrap()]["outboundTag"],
        "direct"
    );
    repo.rules.retain(|rule| rule.server_id == "direct");
    assert_eq!(
        routing_rules(&repo, &node.id)
            .iter()
            .filter(|r| r["domain"] == serde_json::json!(["domain:challenges.cloudflare.com"]))
            .count(),
        1
    );
}

#[test]
fn domain_inputs_normalize_urls_prefixes_ports_and_subdomains() {
    for input in [
        "spaceship.com",
        "*.Spaceship.com.",
        "domain:spaceship.com",
        "https://spaceship.com/en/domains/",
        "spaceship.com:443",
    ] {
        assert_eq!(config::domain_rule(input).unwrap(), "domain:spaceship.com");
    }
    assert!(config::domain_rule("https://user:pass@spaceship.com").is_err());
    assert!(config::domain_rule("bad host").is_err());
}

/// The real core accepts the configuration, names the outbound of every
/// connection at the `info` level, and the direct check inbound leaves directly
/// even where the VPN would carry the destination.
#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
async fn the_core_reports_routes_and_the_direct_check_skips_the_vpn() {
    use crate::xray::connections::{parse, CoreEvent};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let target = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_port = target.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = target.accept().await {
            tokio::spawn(async move {
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).await;
                let _ = stream
                    .write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            });
        }
    });

    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let core = crate::xray::bundle::prepare(&runtime, directory.path()).unwrap();
    let node = uri::parse(super::VLESS, "sub").unwrap();
    let mut repo = Repository {
        nodes: vec![node.clone()],
        routing_mode: "global".into(),
        ..Default::default()
    };
    repo.settings.auto_routing = true;
    // Without the LAN bypass, only the check route can send loopback direct.
    repo.settings.bypass_lan = false;
    let (proxy_port, metrics_port) = crate::engine::xray::ports().unwrap();
    let mut config = serde_json::to_value(
        config::build(&repo, &node.id, proxy_port, metrics_port, false).unwrap(),
    )
    .unwrap();
    crate::engine::xray::validate(&core, &serde_json::to_vec(&config).unwrap())
        .await
        .unwrap();
    // An inert VPN: a request that reaches the target went direct.
    for outbound in config["outbounds"].as_array_mut().unwrap() {
        if outbound["tag"] == "proxy" {
            *outbound = serde_json::json!({"tag":"proxy","protocol":"blackhole"});
        }
    }
    let output = tempfile::NamedTempFile::new().unwrap();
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
    let direct_port = metrics_port + 3;
    let logs = || std::fs::read_to_string(output.path()).unwrap_or_default();
    let ready = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while tokio::net::TcpStream::connect(("127.0.0.1", direct_port))
            .await
            .is_err()
        {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        ready.is_ok(),
        "the direct check inbound did not open:\n{}",
        logs()
    );

    let client = |port: u16| {
        reqwest::Client::builder()
            .no_proxy()
            .proxy(reqwest::Proxy::all(format!("socks5h://127.0.0.1:{port}")).unwrap())
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap()
    };
    let url = format!("http://127.0.0.1:{target_port}/");
    let direct = client(direct_port).get(&url).send().await;
    assert_eq!(
        direct.map(|r| r.status().as_u16()).ok(),
        Some(204),
        "{}",
        logs()
    );
    let vpn = client(proxy_port).get(&url).send().await;
    assert!(
        vpn.map_or(true, |r| !r.status().is_success()),
        "the probe inbound must take the VPN"
    );

    let mut events = Vec::new();
    for _ in 0..100 {
        events = logs()
            .lines()
            .filter_map(|line| parse(line.as_bytes()))
            .collect();
        if events
            .iter()
            .filter(|e| matches!(e, CoreEvent::Route { .. }))
            .count()
            >= 2
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    child.kill().await.unwrap();
    let routes: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            CoreEvent::Route {
                host,
                port,
                outbound,
                ..
            } if *port == target_port => Some((host.as_str(), outbound.as_deref())),
            _ => None,
        })
        .collect();
    assert!(
        routes.contains(&("127.0.0.1", Some("direct"))),
        "{routes:?}\n{}",
        logs()
    );
    assert!(
        routes.contains(&("127.0.0.1", Some("proxy"))),
        "{routes:?}\n{}",
        logs()
    );
    assert!(
        events.iter().any(|e| matches!(e, CoreEvent::Probe { .. })),
        "SOCKS sessions are Lumen's own checks"
    );
}
