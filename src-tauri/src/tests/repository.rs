use super::*;

#[test]
fn encrypted_repository_roundtrip() {
    let directory = tempfile::tempdir().unwrap();
    let store = RepositoryStore::new(directory.path()).unwrap();
    let mut repo = Repository::default();
    repo.sources
        .insert("sub".into(), "https://example.com/private-token".into());
    store.save(&repo).unwrap();
    assert_eq!(store.load().unwrap().sources, repo.sources);
    let bytes = std::fs::read(directory.path().join("repository.dpapi")).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("private-token"));
    let encrypted = OsSecretStore.protect(b"secret").unwrap();
    assert_eq!(OsSecretStore.unprotect(&encrypted).unwrap(), b"secret");
}
#[tokio::test]
async fn bundled_core_validation() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let path = bundle::prepare(&runtime, directory.path()).unwrap();
    let version = crate::engine::xray::command(&path)
        .arg("version")
        .output()
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&version.stdout).contains(bundle::VERSION));
    let node = uri::parse(VLESS, "sub").unwrap();
    let repo = Repository {
        nodes: vec![node.clone()],
        ..Default::default()
    };
    let bytes =
        serde_json::to_vec(&config::build(&repo, &node.id, 10808, 10809, false).unwrap()).unwrap();
    crate::engine::xray::validate(&path, &bytes).await.unwrap();
    #[cfg(windows)]
    {
        let standby = config::build_standby(&repo, &node.id, 10808, 10809).unwrap();
        let value = serde_json::to_value(&standby).unwrap();
        let tun = value["inbounds"]
            .as_array()
            .unwrap()
            .iter()
            .find(|inbound| inbound["protocol"] == "tun")
            .unwrap();
        assert!(tun["settings"].get("autoSystemRoutingTable").is_none());
        crate::engine::xray::validate(&path, &serde_json::to_vec(&standby).unwrap())
            .await
            .unwrap();
    }
    assert!(crate::engine::xray::validate(&path, b"{invalid")
        .await
        .is_err());
    let advanced = [
        "hysteria2://test-password@example.com:443?sni=example.com".to_owned(),
        "vmess://eyJ2IjoiMiIsImFkZCI6ImV4YW1wbGUuY29tIiwicG9ydCI6NDQzLCJpZCI6IjAwMDAwMDAwLTAwMDAtNDAwMC04MDAwLTAwMDAwMDAwMDAwMSIsIm5ldCI6ImtjcCIsInRscyI6Im5vbmUifQ==".to_owned(),
        serde_json::json!({"protocol":"wireguard","settings":{"secretKey":"AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=","address":["10.0.0.2/32"],"peers":[{"endpoint":"example.com:51820","publicKey":"AgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgI=","allowedIPs":["0.0.0.0/0"]}]}}).to_string(),
    ];
    for input in advanced {
        let node = parser::parse(&input, "advanced").unwrap().nodes.remove(0);
        let outbound = config::outbound(&node, "proxy").unwrap();
        let roundtrip = parser::parse(&outbound.to_string(), "advanced")
            .unwrap()
            .nodes
            .remove(0);
        assert_eq!(roundtrip.protocol, node.protocol);
        let repo = Repository {
            nodes: vec![node.clone()],
            ..Default::default()
        };
        let bytes =
            serde_json::to_vec(&config::build(&repo, &node.id, 10808, 10809, false).unwrap())
                .unwrap();
        crate::engine::xray::validate(&path, &bytes).await.unwrap();
    }
}

#[cfg(any(windows, target_os = "macos"))]
#[tokio::test]
async fn core_readiness_does_not_wait_for_external_ip() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let path = bundle::prepare(&runtime, directory.path()).unwrap();
    let (proxy_port, metrics_port) = crate::engine::xray::ports().unwrap();
    let bytes = serde_json::to_vec(&serde_json::json!({
        "log": { "loglevel": "none" },
        "inbounds": [{
            "listen": "127.0.0.1",
            "port": proxy_port,
            "protocol": "socks",
            "settings": { "udp": true }
        }],
        "outbounds": [{ "protocol": "freedom", "tag": "direct" }]
    }))
    .unwrap();
    let mut samples = Vec::new();
    for _ in 0..9 {
        let started = std::time::Instant::now();
        let mut session = crate::engine::xray::XraySession::default();
        crate::engine::xray::start(&path, &mut session, &bytes, proxy_port, metrics_port)
            .await
            .unwrap();
        samples.push(started.elapsed().as_millis());
        crate::engine::xray::stop(&mut session).await.unwrap();
    }
    samples.sort_unstable();
    eprintln!(
        "Local Xray process + SOCKS readiness: median={} ms, p95={} ms (n=9)",
        samples[4], samples[8]
    );
    assert!(samples[8] < 3000);
}

#[test]
fn keeps_untranslated_settings_and_rejects_oversized_inputs() {
    let node = uri::parse(VLESS, "sub").unwrap();
    let mut value = config::outbound(&node, "proxy").unwrap();
    value["streamSettings"]["wsSettings"]["headers"]["Authorization"] =
        serde_json::json!("private");
    let kept = parser::parse(&value.to_string(), "sub")
        .unwrap()
        .nodes
        .remove(0);
    assert_eq!(
        config::outbound(&kept, "proxy").unwrap()["streamSettings"]["wsSettings"]["headers"]
            ["Authorization"],
        "private"
    );
    assert!(parser::parse(&"a".repeat(parser::MAX_BYTES + 1), "sub").is_err());
    assert!(parser::parse(&format!("{VLESS}\n").repeat(parser::MAX_NODES + 1), "sub").is_err());
    assert!(parser::parse("proxies:\n - type: trojan\n   password: secret\n   server: example.com\n   port: 443\n   ws-opts: {max-early-data: 2048}","sub").is_ok());
}
