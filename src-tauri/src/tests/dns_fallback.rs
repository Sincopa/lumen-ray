//! A name the direct resolver cannot answer is asked again through the VPN.

use crate::{storage::repository::Repository, subscription::uri, xray::config};
use serde_json::{json, Value};

fn config_for(repo: &Repository, id: &str) -> Value {
    serde_json::to_value(config::build(repo, id, 10808, 10809, true).unwrap()).unwrap()
}

fn repo_with(dns_server: &str, routing_mode: &str) -> (Repository, String) {
    let node = uri::parse(super::VLESS, "sub").unwrap();
    let id = node.id.clone();
    let mut repo = Repository {
        nodes: vec![node],
        routing_mode: routing_mode.into(),
        ..Default::default()
    };
    repo.settings.dns_server = dns_server.into();
    (repo, id)
}

fn rule_index(rules: &[Value], inbound: &str) -> Option<usize> {
    rules
        .iter()
        .position(|rule| rule["inboundTag"] == json!([inbound]))
}

#[test]
fn a_site_the_direct_resolver_fails_on_resolves_through_the_vpn() {
    let (repo, id) = repo_with("1.1.1.1", "rules");
    let value = config_for(&repo, &id);
    let servers = value["dns"]["servers"].as_array().unwrap();
    assert_eq!(
        servers[0], "tcp://1.1.1.1",
        "the direct resolver is asked first"
    );
    assert_eq!(
        servers.last().unwrap(),
        &json!({"address":"tcp://1.1.1.1","tag":"dns-vpn"}),
        "the same resolver is asked again through the VPN"
    );
    let rules = value["routing"]["rules"].as_array().unwrap();
    assert_eq!(rules[0]["inboundTag"], json!(["dns-query"]));
    assert_eq!(rules[0]["outboundTag"], "direct");
    let fallback = rule_index(rules, "dns-vpn").expect("fallback route");
    assert_eq!(rules[fallback]["outboundTag"], "proxy");
    let own = rules
        .iter()
        .position(|rule| rule["process"] == json!(["self/"]))
        .unwrap();
    assert!(
        fallback < own,
        "the core's own traffic rule must not take it"
    );
}

#[test]
fn a_local_resolver_falls_back_to_a_public_one_through_the_vpn() {
    let (repo, id) = repo_with("192.168.0.1", "rules");
    let value = config_for(&repo, &id);
    let servers = value["dns"]["servers"].as_array().unwrap();
    assert_eq!(servers[0], "192.168.0.1");
    assert_eq!(
        servers.last().unwrap(),
        &json!({"address":"tcp://1.1.1.1","tag":"dns-vpn"}),
        "a home router is not reachable through the VPN"
    );
}

#[test]
fn the_fallback_does_not_change_when_the_routing_mode_does() {
    let (rules_repo, id) = repo_with("1.1.1.1", "rules");
    let (global_repo, _) = repo_with("1.1.1.1", "global");
    let rules = config_for(&rules_repo, &id);
    let global = config_for(&global_repo, &id);
    assert_eq!(rules["dns"], global["dns"], "a mode switch stays live");
    let global_rules = global["routing"]["rules"].as_array().unwrap();
    let fallback = rule_index(global_rules, "dns-vpn").expect("fallback route");
    assert_eq!(global_rules[fallback]["outboundTag"], "proxy");
}

#[test]
fn the_dns_policy_keeps_its_own_resolvers() {
    let (mut repo, id) = repo_with("1.1.1.1", "rules");
    repo.settings.dns_policy.enabled = true;
    let value = config_for(&repo, &id);
    assert!(value["dns"]["servers"]
        .as_array()
        .unwrap()
        .iter()
        .all(|server| server["tag"] != "dns-vpn"));
    assert_eq!(
        rule_index(value["routing"]["rules"].as_array().unwrap(), "dns-vpn"),
        None
    );
}
