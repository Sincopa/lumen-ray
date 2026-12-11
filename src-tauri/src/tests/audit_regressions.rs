use super::*;
use crate::services::catalog_service::{
    generate_preset_rules, migrate_geo_tags, upgrade_russia_optimized,
};
use crate::storage::repository::{Rule, RuleMatcher};

#[test]
fn remote_source_detection_matches_the_subscription_downloader() {
    use crate::subscription::fetcher::subscription_url;
    for source in [
        "https://example.com/sub",
        "\"https://example.com/sub\"",
        "'https://example.com/sub'",
        "<https://example.com/sub>",
        "\u{feff}https://example.com/sub",
        "example.com/sub",
    ] {
        assert_eq!(
            subscription_url(source).unwrap().unwrap().as_str(),
            "https://example.com/sub"
        );
    }
    for source in [
        VLESS,
        "{\"outbounds\": []}",
        "proxies:\n - name: example.com/sub",
    ] {
        assert!(subscription_url(source).unwrap().is_none());
    }
}

#[tokio::test]
async fn proxy_only_import_never_downloads_normalized_urls_while_disconnected() {
    let directory = tempfile::tempdir().unwrap();
    let runtime = crate::runtime::RuntimePaths::new(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("runtime"),
    );
    let state = crate::app::state::AppState::open(directory.path().to_path_buf(), runtime).unwrap();
    state
        .repository
        .write()
        .await
        .settings
        .subscription_transport = "proxy".into();
    for source in [
        "http://127.0.0.1:1/sub",
        "\"http://127.0.0.1:1/sub\"",
        "<http://127.0.0.1:1/sub>",
        "\u{feff}http://127.0.0.1:1/sub",
        "127.0.0.1:1/sub",
    ] {
        let error =
            crate::services::catalog_service::prepare_import(&state, source.into(), None, None)
                .await
                .err()
                .expect("proxy transport requires an active connection");
        assert_eq!(error.code, "NOT_CONNECTED", "{source}");
    }
}

#[test]
fn startup_migrations_preserve_deleted_and_disabled_current_preset_rows() {
    for preset in ["russia-optimized", "bypass-blocking", "russia-direct"] {
        let mut rows = generate_preset_rules(preset, "subscription").unwrap();
        // In particular, delete the rows that used to be mistaken for version markers.
        rows.retain(|rule| {
            !matches!(
                rule.name.as_str(),
                "Discord.exe" | "youtube" | "discord" | "ru-blocked" | "ru-available-only-inside"
            )
        });
        for row in &mut rows {
            row.enabled = false;
        }
        let mut repo = Repository {
            rules: rows.clone(),
            ..Default::default()
        };
        assert!(!upgrade_russia_optimized(&mut repo));
        assert!(!migrate_geo_tags(&mut repo));
        assert_eq!(repo.rules, rows);
    }
}

#[test]
fn legacy_catch_all_preset_is_still_upgraded_once() {
    let mut repo = Repository {
        rules: vec![Rule {
            id: "legacy-final".into(),
            name: "MATCH".into(),
            matcher: RuleMatcher::Final,
            server_id: "old-exit".into(),
            enabled: true,
            preset_id: Some("russia-optimized".into()),
            is_domain: false,
        }],
        ..Default::default()
    };
    assert!(upgrade_russia_optimized(&mut repo));
    assert!(!repo
        .rules
        .iter()
        .any(|rule| rule.matcher == RuleMatcher::Final));
    assert!(repo
        .rules
        .iter()
        .any(|rule| rule.name == "youtube" && rule.server_id == "old-exit"));
    let migrated = repo.rules.clone();
    assert!(!upgrade_russia_optimized(&mut repo));
    assert_eq!(repo.rules, migrated);
}
