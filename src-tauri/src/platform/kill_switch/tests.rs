use super::*;

fn apps(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn checked(values: &[&str]) -> Result<Vec<String>> {
    validate(
        &apps(values),
        Some(Path::new(r"C:\Windows")),
        &[PathBuf::from(r"C:\Users\me\AppData\Local\Lumen\Lumen.exe")],
    )
}

#[test]
fn keeps_absolute_programs_once() {
    assert_eq!(
        checked(&[
            r"C:\Program Files\App\app.exe",
            r"c:\program files\app\APP.EXE",
            r" D:\Games\game.exe ",
        ])
        .unwrap(),
        apps(&[r"C:\Program Files\App\app.exe", r"D:\Games\game.exe"])
    );
}

#[test]
fn refuses_what_is_not_a_program_path() {
    for value in [
        "app.exe",
        r"Games\app.exe",
        r"C:\Program Files\App\app.dll",
        r"C:\Program Files\App",
        "",
        "C:\\Program Files\\App\\a\npp.exe",
    ] {
        assert!(checked(&[value]).is_err(), "{value:?}");
    }
}

#[test]
fn refuses_windows_lumen_and_the_core() {
    for value in [
        r"C:\Windows\System32\svchost.exe",
        r"\\?\C:\Windows\System32\svchost.exe",
        r"c:/windows/explorer.exe",
        r"C:\Program Files\..\Windows\System32\svchost.exe",
        r"C:\Users\me\AppData\Local\Lumen\lumen.exe",
        r"\\?\C:\Users\me\AppData\Local\Lumen\lumen.exe",
        r"C:\ProgramData\Lumen\core\26.9.9\xray.exe",
    ] {
        assert!(checked(&[value]).is_err(), "{value:?}");
    }
    assert!(checked(&[r"C:\WindowsApps\tool.exe"]).is_ok());
}

#[test]
fn bounds_the_list() {
    let many: Vec<String> = (0..=MAX_APPS)
        .map(|index| format!(r"C:\Apps\app{index}.exe"))
        .collect();
    assert!(validate(&many, None, &[]).is_err());
    assert!(validate(&many[..MAX_APPS], None, &[]).is_ok());
}

fn id(path: &str) -> AppId {
    path.encode_utf16()
        .chain(Some(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

#[test]
fn tails_ignore_the_volume() {
    assert_eq!(
        path_tail(r"D:\Games\Game.exe").as_deref(),
        Some(r"\games\game.exe")
    );
    assert_eq!(
        path_tail(r"\\?\d:/Games/Game.exe").as_deref(),
        Some(r"\games\game.exe")
    );
    assert_eq!(path_tail(r"\\server\share\game.exe"), None);
    assert_eq!(
        id_tail(&id(r"\device\harddiskvolume7\games\game.exe")).as_deref(),
        Some(r"\games\game.exe")
    );
    assert_eq!(id_tail(&id(r"\games\game.exe")), None);
    assert_eq!(id_tail(&[0x41]), None);
}

#[test]
fn a_missing_program_keeps_its_identity() {
    let previous = [
        id(r"\device\harddiskvolume7\games\game.exe"),
        id(r"\device\harddiskvolume4\apps\old.exe"),
    ];
    let resolve = |path: &str| {
        (path == r"C:\Apps\app.exe").then(|| id(r"\device\harddiskvolume4\apps\app.exe"))
    };
    let (ids, missing) = identities(
        &apps(&[r"C:\Apps\app.exe", r"D:\Games\game.exe", r"E:\New\new.exe"]),
        &previous,
        resolve,
    );
    assert_eq!(
        ids,
        vec![
            id(r"\device\harddiskvolume4\apps\app.exe"),
            id(r"\device\harddiskvolume7\games\game.exe"),
        ]
    );
    assert_eq!(missing, apps(&[r"D:\Games\game.exe", r"E:\New\new.exe"]));
    let (ids, _) = identities(&apps(&[]), &previous, resolve);
    assert!(ids.is_empty());
}

fn value(key: GUID) -> u128 {
    (u128::from(key.data1) << 96)
        | (u128::from(key.data2) << 80)
        | (u128::from(key.data3) << 64)
        | u128::from(u64::from_be_bytes(key.data4))
}

#[test]
fn filter_keys_are_distinct_and_stable() {
    let mut keys = Vec::new();
    for layer in 0..LAYERS.len() {
        for kind in 0..KINDS.len() {
            keys.push(value(filter_key(layer, kind)));
        }
    }
    keys.sort_unstable();
    keys.dedup();
    assert_eq!(keys.len(), LAYERS.len() * KINDS.len());
    assert_eq!(value(filter_key(0, 0)), FILTER_BASE);
    assert!(keys
        .iter()
        .all(|key| *key != value(PROVIDER) && *key != value(SUBLAYER)));
}

#[test]
fn masks_are_in_wfp_order() {
    let mask = v4_mask((Ipv4Addr::new(172, 16, 0, 0), 12));
    assert_eq!(mask.addr, 0xAC10_0000);
    assert_eq!(mask.mask, 0xFFF0_0000);
    assert_eq!(v4_mask((Ipv4Addr::BROADCAST, 32)).mask, u32::MAX);
    let mask = v6_mask(TUNNEL_V6);
    assert_eq!(mask.addr[..6], [0xfd, 0x42, 0x6c, 0x75, 0x6d, 0x65]);
    assert_eq!(mask.prefixLength, 126);
}

#[test]
fn ranges_follow_the_layer_family() {
    for (_, family) in LAYERS {
        for kind in KINDS {
            let (v4, v6) = ranges(kind, family);
            match family {
                Family::V4 => assert!(v6.is_empty()),
                Family::V6 => assert!(v4.is_empty()),
            }
            let has_ranges = !v4.is_empty() || !v6.is_empty();
            assert_eq!(has_ranges, matches!(kind, Kind::Local | Kind::Tunnel));
        }
    }
}

#[test]
fn tunnel_ranges_cover_the_tun_gateway() {
    let repo = crate::storage::repository::Repository {
        nodes: vec![crate::subscription::uri::parse("socks5://example.com:1080", "sub").unwrap()],
        ..Default::default()
    };
    let id = repo.nodes[0].id.clone();
    let config = crate::xray::config::build(&repo, &id, 10808, 10809, true).unwrap();
    let config = serde_json::to_value(config).unwrap();
    let tun = config["inbounds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|inbound| inbound["protocol"] == "tun")
        .unwrap();
    let gateways = tun["settings"]["gateway"].as_array().unwrap();
    assert_eq!(gateways.len(), 2);
    for gateway in gateways {
        let (address, prefix) = gateway.as_str().unwrap().split_once('/').unwrap();
        let prefix: u8 = prefix.parse().unwrap();
        match address.parse::<std::net::IpAddr>().unwrap() {
            std::net::IpAddr::V4(address) => {
                let range = v4_mask(TUNNEL_V4);
                assert_eq!(u32::from(address) & range.mask, range.addr);
                assert!(prefix >= TUNNEL_V4.1);
            }
            std::net::IpAddr::V6(address) => {
                let network = u128::from(TUNNEL_V6.0);
                let mask = u128::MAX << (128 - u32::from(TUNNEL_V6.1));
                assert_eq!(u128::from(address) & mask, network);
                assert!(prefix >= TUNNEL_V6.1);
            }
        }
    }
}

#[test]
fn replies_round_trip() {
    for reply in [
        Reply::Applied {
            missing: apps(&[r"C:\Gone\app.exe"]),
            active: Some(true),
            guard: GuardSnapshot {
                state: "blocked".into(),
                country: Some("RU".into()),
                frozen_count: 2,
                locked_count: 3,
            },
        },
        Reply::Status {
            active: None,
            guard: GuardSnapshot::default(),
        },
        Reply::Unlocked,
        Reply::Invalid,
        Reply::Failed,
    ] {
        let bytes = serde_json::to_vec(&reply).unwrap();
        assert_eq!(serde_json::from_slice::<Reply>(&bytes).unwrap(), reply);
    }
}

#[tokio::test]
async fn service_refuses_an_invalid_list() {
    use super::super::helper::{read_frame, write_frame};
    let client = Path::new(r"C:\Lumen\Lumen.exe");
    for list in [&["app.exe"][..], &[r"C:\Lumen\Lumen.exe"][..]] {
        let (mut lumen, mut service) = tokio::io::duplex(64 * 1024);
        let request = serde_json::to_vec(&Request::Apply {
            apps: apps(list),
            freeze_processes: true,
            block_launch: true,
            geo_check: true,
            blocked_countries: vec!["RU".into()],
        })
        .unwrap();
        write_frame(&mut lumen, &request).await.unwrap();
        serve(&mut service, client).await.unwrap();
        let reply = read_frame(&mut lumen).await.unwrap();
        assert_eq!(
            serde_json::from_slice::<Reply>(&reply).unwrap(),
            Reply::Invalid,
            "{list:?}"
        );
    }
}

#[tokio::test]
async fn service_answers_a_status_request() {
    use super::super::helper::{read_frame, write_frame};
    let (mut lumen, mut service) = tokio::io::duplex(64 * 1024);
    let request = serde_json::to_vec(&Request::Status).unwrap();
    write_frame(&mut lumen, &request).await.unwrap();
    serve(&mut service, Path::new(r"C:\Lumen\Lumen.exe"))
        .await
        .unwrap();
    let reply = read_frame(&mut lumen).await.unwrap();
    assert!(matches!(
        serde_json::from_slice::<Reply>(&reply).unwrap(),
        Reply::Status { .. }
    ));
}

#[test]
#[ignore]
fn kill_switch_blocks_a_listed_program() {
    let _restore = Restore::take();
    let physical = std::env::var("LUMEN_PHYSICAL_IP").ok();
    let folder = tempfile::tempdir().unwrap();
    let curl = folder.path().join("curl-kill-switch-test.exe");
    std::fs::copy(r"C:\Windows\System32\curl.exe", &curl).unwrap();
    let run = |url: &str, bind: Option<&str>| {
        let mut command = std::process::Command::new(&curl);
        command.args(["-sS", "-o", "NUL", "--max-time", "8", url]);
        if let Some(address) = bind {
            command.args(["--interface", address]);
        }
        command.status().unwrap().success()
    };
    let internet = "https://www.microsoft.com";
    assert!(run(internet, None), "curl works before the filters");
    if let Some(address) = physical.as_deref() {
        assert!(
            run(internet, Some(address)),
            "curl bypasses LumenTun before the filters"
        );
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for mut stream in listener.incoming().flatten() {
            let mut buffer = [0u8; 1024];
            let _ = stream.read(&mut buffer);
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    let path = curl.to_string_lossy().into_owned();
    let missing = apply(&[path.clone(), r"C:\Missing\gone.exe".into()]).unwrap();
    let default_route = run(internet, None);
    let bypass = physical
        .as_deref()
        .map(|address| run(internet, Some(address)));
    let loopback = run(&format!("http://127.0.0.1:{port}/"), None);
    let present = installed();
    let hidden = folder.path().join("curl-kill-switch-test.hidden");
    std::fs::rename(&curl, &hidden).unwrap();
    let gone = apply(std::slice::from_ref(&path));
    std::fs::rename(&hidden, &curl).unwrap();
    let returned = run(internet, physical.as_deref());
    clear().unwrap();
    let restored = run(internet, physical.as_deref());
    assert_eq!(missing, apps(&[r"C:\Missing\gone.exe"]));
    assert_eq!(present, Some(true));
    assert_eq!(gone.unwrap(), vec![path]);
    assert!(!returned, "the program came back unblocked");
    assert_eq!(installed(), Some(false));
    assert!(loopback, "the listed program lost loopback");
    match bypass {
        Some(bypass) => {
            assert!(default_route, "the listed program lost the tunnel");
            assert!(
                !bypass,
                "the listed program reached the internet past LumenTun"
            );
        }
        None => assert!(!default_route, "the listed program reached the internet"),
    }
    assert!(restored, "the program stayed blocked after clear");
}
