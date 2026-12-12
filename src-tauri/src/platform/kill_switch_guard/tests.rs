use super::*;

#[test]
fn failed_unlocks_remain_retryable() {
    let paths = vec!["first.exe".into(), "retry.exe".into(), "last.exe".into()];
    let failed = unlock_paths_with(&paths, |path| path != "retry.exe");
    assert_eq!(failed, vec!["retry.exe"]);
    assert!(unlock_paths_with(&failed, |_| true).is_empty());
}

#[tokio::test]
async fn stale_watchdog_work_cannot_publish_or_enforce() {
    let stale = {
        let rt = runtime().lock().unwrap_or_else(|e| e.into_inner());
        rt.revision.wrapping_sub(1)
    };
    assert_eq!(
        enforce(
            stale,
            GuardConfig::default(),
            Verdict::Blocked,
            Some("RU".into())
        )
        .await,
        Some(Duration::ZERO)
    );
}

#[test]
fn normalizes_country_codes() {
    let got = normalize_countries(&[
        " ru ".into(),
        "CN".into(),
        "ru".into(),
        "bad".into(),
        "12".into(),
        "by".into(),
    ]);
    assert_eq!(got, vec!["RU", "CN", "BY"]);
}

#[test]
fn parses_cloudflare_trace_country() {
    let body = "fl=123f45\nh=1.1.1.1\nip=1.2.3.4\nloc=NL\ntls=TLSv1.3\n";
    assert_eq!(parse_cloudflare_trace(body).as_deref(), Some("NL"));
    assert_eq!(parse_cloudflare_trace("fl=123\nloc=invalid\n"), None);
    assert_eq!(parse_cloudflare_trace("fl=123\n"), None);
}

#[test]
fn verdict_enforces_fail_closed_geo_and_tunnel() {
    let blocked = vec!["RU".into(), "CN".into()];
    assert_eq!(
        evaluate_verdict(false, false, true, &blocked, None, false),
        Verdict::Off
    );
    assert_eq!(
        evaluate_verdict(true, false, true, &blocked, Some("NL"), false),
        Verdict::Blocked
    );
    assert_eq!(
        evaluate_verdict(true, true, false, &blocked, None, false),
        Verdict::Allowed
    );
    assert_eq!(
        evaluate_verdict(true, true, true, &blocked, None, false),
        Verdict::Checking
    );
    assert_eq!(
        evaluate_verdict(true, true, true, &blocked, Some("RU"), false),
        Verdict::Blocked
    );
    assert_eq!(
        evaluate_verdict(true, true, true, &blocked, Some("NL"), false),
        Verdict::Allowed
    );
    assert_eq!(
        evaluate_verdict(true, true, true, &blocked, Some("NL"), true),
        Verdict::Blocked
    );
}

#[test]
fn adaptive_sleep_avoids_busy_polling() {
    let cfg = GuardConfig {
        apps: vec![r"C:\Apps\Example\example.exe".into()],
        freeze_processes: true,
        block_launch: true,
        geo_check: true,
        blocked_countries: vec!["RU".into()],
    };
    assert_eq!(next_sleep(Verdict::Off, &cfg), None);
    assert_eq!(next_sleep(Verdict::Allowed, &cfg), Some(GEO_TTL));
    assert_eq!(
        next_sleep(Verdict::Blocked, &cfg),
        Some(BLOCKED_LOCKED_INTERVAL)
    );

    let no_geo = GuardConfig {
        geo_check: false,
        block_launch: false,
        ..cfg
    };
    assert_eq!(
        next_sleep(Verdict::Allowed, &no_geo),
        Some(HEARTBEAT_INTERVAL)
    );
    assert_eq!(
        next_sleep(Verdict::Blocked, &no_geo),
        Some(BLOCKED_FREEZE_ONLY_INTERVAL)
    );
}

#[test]
fn guard_state_round_trips_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("guard.json");
    let state = GuardState {
        config: GuardConfig {
            apps: vec![r"C:\Apps\Example\example.exe".into()],
            freeze_processes: true,
            block_launch: true,
            geo_check: true,
            blocked_countries: vec!["RU".into(), "CN".into()],
        },
        locked_files: vec![r"C:\Apps\Example\example.exe".into()],
    };
    save_state_to(&file, &state);
    assert_eq!(load_state_from(&file), state);
}
