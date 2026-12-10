use crate::{
    domain::{
        errors::{BackendError, Result},
        node::{NodeIndex, Protocol, VpnNode},
    },
    storage::repository::Repository,
};
use serde::Serialize;
use serde_json::{json, Value};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct XrayConfig {
    log: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    api: Option<Value>,
    inbounds: Vec<Value>,
    outbounds: Vec<Value>,
    routing: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    dns: Option<Value>,
    stats: Value,
    policy: Value,
    metrics: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    observatory: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    burst_observatory: Option<Value>,
}

#[cfg(windows)]
pub fn build_standby(
    repo: &Repository,
    selected: &str,
    proxy_port: u16,
    metrics_port: u16,
) -> Result<XrayConfig> {
    let mut config = build(repo, selected, proxy_port, metrics_port, true)?;
    let tun = config
        .inbounds
        .iter_mut()
        .find(|inbound| inbound["protocol"] == "tun")
        .ok_or_else(BackendError::invalid)?;
    tun["settings"]
        .as_object_mut()
        .ok_or_else(BackendError::invalid)?
        .remove("autoSystemRoutingTable");
    enable_api(&mut config, metrics_port)?;
    Ok(config)
}

/// Local-only control API used to replace routing and add outbounds without a restart.
pub fn enable_api(config: &mut XrayConfig, metrics_port: u16) -> Result<()> {
    let api_port = metrics_port
        .checked_add(2)
        .ok_or_else(BackendError::invalid)?;
    config.api = Some(
        json!({"tag":"lumen-api","listen":format!("127.0.0.1:{api_port}"),"services":["RoutingService","HandlerService"]}),
    );
    Ok(())
}

/// Routing replacement plus node outbounds that the running core does not have yet.
#[cfg(any(windows, target_os = "macos"))]
pub struct LiveRoutingPlan {
    pub patch: Value,
    pub added_outbounds: Vec<Value>,
}

/// Xray replaces the complete rule set atomically through RoutingService.
/// Inbounds, DNS, and the router strategy must stay identical. A rule that
/// points at a server which is not loaded yet adds that outbound first.
#[cfg(any(windows, target_os = "macos"))]
pub fn live_routing_plan(
    repo_before: &Repository,
    repo_after: &Repository,
    selected: &str,
    tun: bool,
) -> Result<Option<LiveRoutingPlan>> {
    let before = build(repo_before, selected, 10808, 10809, tun)?;
    let after = build(repo_after, selected, 10808, 10809, tun)?;
    if before.inbounds != after.inbounds
        || before.dns != after.dns
        || before.observatory != after.observatory
        || before.burst_observatory != after.burst_observatory
        || before.routing["domainStrategy"] != after.routing["domainStrategy"]
        || before.routing["balancers"] != after.routing["balancers"]
    {
        return Ok(None);
    }
    let mut added_outbounds = Vec::new();
    for outbound in &after.outbounds {
        if before.outbounds.contains(outbound) {
            continue;
        }
        let tag = outbound["tag"].as_str().unwrap_or("");
        // The same tag with a new body is a credential or transport change.
        // Built-in tags are part of the process, not a rule target.
        if tag.is_empty()
            || matches!(tag, "proxy" | "direct" | "block" | "dns")
            || before
                .outbounds
                .iter()
                .any(|existing| existing["tag"].as_str() == Some(tag))
        {
            return Ok(None);
        }
        added_outbounds.push(outbound.clone());
    }
    Ok(Some(LiveRoutingPlan {
        patch: json!({"routing": after.routing}),
        added_outbounds,
    }))
}

/// Patch-only view of `live_routing_plan`, used by tests and the debug smoke run.
#[cfg(any(
    all(windows, debug_assertions),
    all(test, any(windows, target_os = "macos"))
))]
pub fn live_routing_patch(
    repo_before: &Repository,
    repo_after: &Repository,
    selected: &str,
    tun: bool,
) -> Result<Option<Value>> {
    Ok(live_routing_plan(repo_before, repo_after, selected, tun)?.map(|plan| plan.patch))
}
pub fn outbound(node: &VpnNode, tag: &str) -> Result<Value> {
    node.validate()?;
    if let Some(provider) = &node.outbound {
        let mut outbound = provider.clone();
        outbound
            .as_object_mut()
            .ok_or_else(BackendError::invalid)?
            .insert("tag".into(), json!(tag));
        return Ok(outbound);
    }
    let protocol = match node.protocol {
        Protocol::Socks => "socks",
        Protocol::Http => "http",
        Protocol::Vless => "vless",
        Protocol::Vmess => "vmess",
        Protocol::Trojan => "trojan",
        Protocol::Shadowsocks => "shadowsocks",
        Protocol::Hysteria => "hysteria",
        Protocol::Wireguard => "wireguard",
    };
    let settings = match node.protocol {
        Protocol::Socks | Protocol::Http => {
            let mut server = json!({"address":node.address,"port":node.port});
            if !node.method.is_empty() {
                server["users"] = json!([{"user":node.method,"pass":node.credential}]);
            }
            json!({"servers":[server]})
        }
        Protocol::Wireguard => {
            serde_json::to_value(node.wireguard.as_ref().ok_or_else(BackendError::invalid)?)
                .map_err(|_| BackendError::invalid())?
        }
        Protocol::Hysteria => json!({"version":2,"address":node.address,"port":node.port}),
        Protocol::Vless => {
            json!({"vnext":[{"address":node.address,"port":node.port,"users":[{"id":node.credential,"encryption":"none","flow":node.flow}]}]})
        }
        Protocol::Vmess => {
            json!({"vnext":[{"address":node.address,"port":node.port,"users":[{"id":node.credential,"security":if node.method.is_empty(){"auto"}else{&node.method}}]}]})
        }
        Protocol::Trojan => {
            json!({"servers":[{"address":node.address,"port":node.port,"password":node.credential}]})
        }
        Protocol::Shadowsocks => {
            json!({"servers":[{"address":node.address,"port":node.port,"password":node.credential,"method":node.method}]})
        }
    };
    if node.protocol == Protocol::Wireguard {
        return Ok(json!({"tag":tag,"protocol":protocol,"settings":settings}));
    }
    let t = &node.transport;
    let s = &node.security;
    let mut stream = json!({"network":t.network,"security":s.kind});
    if s.kind == "tls" || s.kind == "reality" {
        let mut security = json!({"serverName":s.server_name,"fingerprint":if s.fingerprint.is_empty(){"chrome"}else{&s.fingerprint}});
        if !s.alpn.is_empty() {
            security["alpn"] = json!(s.alpn);
        }
        if s.kind == "reality" {
            security["password"] = json!(s.public_key);
            security["shortId"] = json!(s.short_id);
            security["spiderX"] = json!(s.spider_x);
        }
        stream[if s.kind == "tls" {
            "tlsSettings"
        } else {
            "realitySettings"
        }] = security;
    }
    match t.network.as_str() {
        "hysteria" => stream["hysteriaSettings"] = json!({"version":2,"auth":node.credential}),
        "kcp" | "mkcp" => {
            stream["kcpSettings"] = json!({"seed":t.seed,"header":{"type":if t.header_type.is_empty(){"none"}else{&t.header_type}}})
        }
        "ws" => stream["wsSettings"] = json!({"path":t.path,"headers":{"Host":t.host}}),
        "grpc" => {
            stream["grpcSettings"] =
                json!({"serviceName":t.service_name,"authority":t.host,"multiMode":t.mode=="multi"})
        }
        "httpupgrade" => stream["httpupgradeSettings"] = json!({"path":t.path,"host":t.host}),
        "xhttp" => {
            stream["xhttpSettings"] = json!({"path":t.path,"host":t.host,"mode":if t.mode.is_empty(){"auto"}else{&t.mode}})
        }
        _ => {}
    }
    Ok(json!({"tag":tag,"protocol":protocol,"settings":settings,"streamSettings":stream}))
}
/// Binds every server outbound to a network interface (`sockopt.interface`).
///
/// A per-server probe is a separate Xray process. With the tunnel up its
/// connections entered LumenTun, where sniffing replaces the destination with
/// the TLS server name. A REALITY server that borrows a foreign name (for
/// example `www.apple.com`) was then dialled at that site instead of the
/// server, and the probe reported a timeout. Bound to the physical adapter, a
/// probe leaves the PC directly, like Lumen's own sockets on Android.
#[cfg(any(windows, test))]
pub fn bind_outbounds(config: &mut Value, interface: &str) {
    let Some(outbounds) = config.get_mut("outbounds").and_then(Value::as_array_mut) else {
        return;
    };
    for outbound in outbounds {
        if !matches!(
            outbound["protocol"].as_str(),
            Some("vless" | "vmess" | "trojan" | "shadowsocks" | "hysteria" | "socks" | "http")
        ) {
            continue;
        }
        if !outbound["streamSettings"].is_object() {
            outbound["streamSettings"] = json!({});
        }
        if !outbound["streamSettings"]["sockopt"].is_object() {
            outbound["streamSettings"]["sockopt"] = json!({});
        }
        outbound["streamSettings"]["sockopt"]["interface"] = json!(interface);
    }
}
/// The most members of one auto server a latency probe measures.
pub const MAX_PROBED_MEMBERS: usize = 16;

/// Outbound tags an auto server can send traffic to, in subscription order.
///
/// Xray matches each selector as a tag prefix. When none matches, the balancer
/// has no candidates and the core falls back to its first outbound, which is
/// then the only member.
pub fn balancer_members(balancer: &crate::domain::node::BalancerOptions) -> Vec<String> {
    let tags = || {
        balancer
            .outbounds
            .iter()
            .filter_map(|outbound| outbound["tag"].as_str())
            .filter(|tag| !tag.is_empty())
    };
    let mut members: Vec<String> = Vec::new();
    for tag in tags().filter(|tag| {
        balancer
            .selector
            .iter()
            .any(|prefix| tag.starts_with(prefix.as_str()))
    }) {
        if !members.iter().any(|member| member == tag) {
            members.push(tag.to_owned());
        }
    }
    if members.is_empty() {
        members.extend(tags().take(1).map(str::to_owned));
    }
    members.truncate(MAX_PROBED_MEMBERS);
    members
}

/// Moves the outbound tagged `lead` to the front and keeps the others in order.
///
/// A balancer that has no health data yet (a core that just started, a burst
/// observatory that spreads its first round over a minute) returns no outbound,
/// and Xray falls back to the first one in the config. When that member was
/// down, the connection check after a server switch failed and Lumen went back
/// to the previous server, often one from another subscription.
fn lead_first(outbounds: &mut [Value], lead: &str) {
    if let Some(index) = outbounds
        .iter()
        .position(|outbound| outbound["tag"] == lead)
    {
        outbounds[..=index].rotate_right(1);
    }
}

/// The member an auto server should start on, from one timing of each member:
/// the current lead while it still answers, otherwise the fastest one that did.
/// When nothing answered (no network), the current lead stays.
pub fn next_lead(current: Option<&str>, timings: &[(String, Option<u64>)]) -> Option<String> {
    let answered = |tag: &str| {
        timings
            .iter()
            .any(|(member, elapsed)| member == tag && elapsed.is_some())
    };
    if let Some(current) = current.filter(|current| answered(current)) {
        return Some(current.to_owned());
    }
    timings
        .iter()
        .filter_map(|(member, elapsed)| elapsed.map(|elapsed| (elapsed, member)))
        .min_by_key(|(elapsed, _)| *elapsed)
        .map(|(_, member)| member.clone())
        .or_else(|| current.map(str::to_owned))
}

/// Adds one local SOCKS inbound per auto-server member, routed straight to that
/// member, so a single probe core can time every member.
///
/// The `probe` inbound goes through the balancer, which has no health data in a
/// core that has just started: Xray then uses the first outbound, whatever its
/// state. An auto server whose first member was down showed no ping at all,
/// although the balancer itself carried traffic over the others.
pub fn add_member_probes(config: &mut Value, members: &[(String, u16)]) {
    for (index, (member, port)) in members.iter().enumerate() {
        let tag = format!("probe-member-{index}");
        if let Some(inbounds) = config["inbounds"].as_array_mut() {
            inbounds.push(json!({"tag":tag,"listen":"127.0.0.1","port":port,"protocol":"socks","settings":super::probe::inbound_settings()}));
        }
        if let Some(rules) = config["routing"]["rules"].as_array_mut() {
            rules.insert(
                index,
                json!({"type":"field","inboundTag":[tag],"outboundTag":member}),
            );
        }
    }
}
/// Public resolvers that also answer DNS-over-TLS on port 853.
const DOT_RESOLVERS: &[&str] = &[
    "1.1.1.1",
    "1.0.0.1",
    "8.8.8.8",
    "8.8.4.4",
    "9.9.9.9",
    "94.140.14.14",
    "94.140.15.15",
    "77.88.8.8",
];

/// The resolver address the Android VPN announces to apps: the chosen DNS
/// server when it speaks DoT, Cloudflare otherwise. An address inside the
/// tunnel made Android's automatic Private DNS retry DoT hundreds of times a
/// second, each attempt a socket that kept Xray busy.
pub fn android_tunnel_dns(settings: &crate::storage::repository::Settings) -> String {
    let chosen = settings.dns_server.trim();
    if DOT_RESOLVERS.contains(&chosen) {
        chosen.to_string()
    } else {
        "1.1.1.1".to_string()
    }
}

pub fn build(
    repo: &Repository,
    selected: &str,
    proxy_port: u16,
    metrics_port: u16,
    tun: bool,
) -> Result<XrayConfig> {
    let node = repo
        .nodes
        .iter()
        .find(|n| n.id == selected)
        .ok_or_else(|| BackendError::new("INVALID_SERVER", "Select an available server"))?;

    let (mut outbounds, balancer_tag, observatory, burst_observatory) =
        if let Some(balancer) = &node.balancer {
            let mut obs = balancer.outbounds.clone();
            if let Some(lead) = repo.balancer_leads.get(selected) {
                lead_first(&mut obs, lead);
            }
            obs.push(json!({"tag":"direct","protocol":"freedom"}));
            obs.push(json!({"tag":"block","protocol":"blackhole"}));
            (
                obs,
                Some(balancer.tag.clone()),
                balancer.observatory.clone(),
                balancer.burst_observatory.clone(),
            )
        } else {
            (
                vec![
                    outbound(node, "proxy")?,
                    json!({"tag":"direct","protocol":"freedom"}),
                    json!({"tag":"block","protocol":"blackhole"}),
                ],
                None,
                None,
                None,
            )
        };

    let target_tag = balancer_tag.as_deref().unwrap_or("proxy");
    let target_field = if balancer_tag.is_some() {
        "balancerTag"
    } else {
        "outboundTag"
    };

    let mut rules = vec![json!({"type":"field","inboundTag":["probe"], target_field: target_tag})];
    // Automatic routing checks a site on both paths. Lumen's own requests follow
    // the rules inside the tunnel, so the direct check has an inbound of its own.
    let auto_routing = repo.settings.auto_routing && !cfg!(target_os = "android");
    if auto_routing {
        rules.push(json!({"type":"field","inboundTag":["probe-direct"],"outboundTag":"direct"}));
    }
    // Android's automatic Private DNS opens DNS-over-TLS to the VPN's resolver.
    // That resolver is a real DoT server, reached like Xray's own DNS: direct in
    // Rules mode, through the VPN otherwise. Plain port 53 is still hijacked below.
    if cfg!(target_os = "android") && tun {
        let resolver = android_tunnel_dns(&repo.settings);
        rules.push(if repo.routing_mode == "rules" {
            json!({"type":"field","ip":[resolver],"port":"853","network":"tcp","outboundTag":"direct"})
        } else {
            json!({"type":"field","ip":[resolver],"port":"853","network":"tcp",target_field:target_tag})
        });
    }
    // Android keeps Lumen's own package outside the VPN instead (VpnService), and
    // Android apps cannot read /proc/net to match processes.
    if !cfg!(target_os = "android") {
        rules.push(json!({"type":"field","process":["self/"],"outboundTag":"direct"}));
    }
    // DNS, inbounds, outbounds and the router strategy must not depend on the
    // routing mode: switching All/Rules then only replaces rules through the API
    // in both TUN and system-proxy modes, without restarting the core.
    let dns_servers = if repo.settings.dns_policy.enabled {
        vec![repo.settings.dns_policy.bootstrap.clone()]
    } else if repo.settings.dns_server == "system" {
        #[cfg(any(windows, target_os = "macos"))]
        {
            crate::platform::network::system_dns()?
        }
        // Xray resolves through the system resolver of the physical network:
        // Lumen's own package is outside the VPN.
        #[cfg(target_os = "android")]
        {
            vec!["localhost".to_string()]
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
        {
            return Err(BackendError::new(
                "PLATFORM_UNSUPPORTED",
                "System DNS requires Windows",
            ));
        }
    } else {
        vec![repo.settings.dns_server.clone()]
    };
    // System/private resolvers stay reachable on the physical network. Explicit public
    // resolvers use the selected VPN, including balancers. This tag precedes self/LAN.
    let dns = if repo.settings.dns_policy.enabled {
        Some(super::dns_policy::build(
            repo,
            target_field,
            target_tag,
            &mut rules,
        )?)
    } else {
        let local = repo.settings.dns_server == "system"
            || dns_servers.iter().any(|s| {
                s.parse::<std::net::IpAddr>().is_ok_and(|ip| match ip {
                    std::net::IpAddr::V4(ip) => {
                        ip.is_private() || ip.is_loopback() || ip.is_link_local()
                    }
                    std::net::IpAddr::V6(ip) => {
                        ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
                    }
                })
            });
        // In Rules mode the resolver is reached directly. Through the VPN, one stalled
        // server took every lookup with it, so direct sites went down as well. The
        // sniffed domain still goes to the VPN for proxied traffic, so a poisoned
        // direct answer does not decide where a blocked site connects.
        rules.insert(
            0,
            if local || repo.routing_mode == "rules" {
                json!({"type":"field","inboundTag":["dns-query"],"outboundTag":"direct"})
            } else {
                json!({"type":"field","inboundTag":["dns-query"],target_field:target_tag})
            },
        );
        // A local resolver is always reached directly, so it keeps plain UDP: many
        // home routers do not answer DNS over TCP. Public resolvers keep TCP, which
        // also survives the VPN path in global mode.
        let mut servers: Vec<Value> = dns_servers
            .iter()
            .map(|s| {
                Value::String(if local {
                    s.clone()
                } else if s.contains(':') {
                    format!("tcp://[{s}]")
                } else {
                    format!("tcp://{s}")
                })
            })
            .collect();
        // A name the direct resolver cannot answer (SERVFAIL, as for Proton's
        // domains from Russia) left the site without an address: the browser never
        // connected, so no rule and no automatic check could send it through the
        // VPN. The core asks the next server when one fails, so the question goes
        // once more through the VPN. A home router is not reachable
        // there, so a local resolver falls back to a public one. The list does not
        // depend on the routing mode, which stays a live switch.
        let fallback = match servers.first() {
            Some(Value::String(public)) if !local => public.clone(),
            _ => VPN_FALLBACK_RESOLVER.to_string(),
        };
        servers.push(json!({"address":fallback,"tag":"dns-vpn"}));
        rules.insert(
            1,
            json!({"type":"field","inboundTag":["dns-vpn"],target_field:target_tag}),
        );
        Some(json!({"tag":"dns-query","servers":servers}))
    };
    // Hijack A/AAAA before LAN bypass, including queries originally sent to a local router.
    outbounds.push(json!({"tag":"dns","protocol":"dns"}));
    // Android announces a resolver address inside the tunnel, which only this
    // rule answers.
    if repo.routing_mode == "rules"
        || (tun && (repo.settings.dns_policy.enabled || cfg!(target_os = "android")))
    {
        rules.push(json!({"type":"field","port":"53","outboundTag":"dns"}));
    }
    if repo.settings.bypass_lan {
        rules.push(json!({"type":"field","ip":["127.0.0.0/8","10.0.0.0/8","172.16.0.0/12","192.168.0.0/16","169.254.0.0/16","::1/128","fc00::/7","fe80::/10"],"outboundTag":"direct"}));
    }
    // Programs on the kill switch must never be sent to `direct` by Rules mode,
    // automatic routing, or Discord voice fallback.
    if cfg!(windows) && repo.kill_switch.enabled && !repo.kill_switch.apps.is_empty() {
        let mut names = Vec::new();
        let all_paths = repo
            .kill_switch
            .apps
            .iter()
            .chain(repo.kill_switch.filtered.iter().flatten());
        for path in all_paths {
            if let Some(file) = std::path::Path::new(path)
                .file_name()
                .and_then(|n| n.to_str())
            {
                for variant in process_names(file) {
                    if !names.contains(&variant) {
                        names.push(variant);
                    }
                }
            }
        }
        if !names.is_empty() {
            let mut rule = json!({"type":"field","process":names});
            if let Some(balancer) = &balancer_tag {
                rule["balancerTag"] = json!(balancer);
            } else {
                rule["outboundTag"] = json!(target_tag);
            }
            rules.push(rule);
        }
    }
    // Some exits carry TCP and ordinary UDP but drop Discord's voice servers, and
    // a Discord call then sits on "No Route". The connect-time check records such
    // a server with another server that does carry Discord media, or `direct`
    // when none does. Direct is the last resort: Russian ISPs cut a screen share
    // within about a minute there, while low-rate voice survives. Discord's
    // signalling, chat and downloads keep the selected server either way.
    // Network and port are matched before the process.
    if let Some(route) = repo
        .discord_voice_routes
        .get(selected)
        .filter(|_| !discord_blocked(repo))
    {
        let fallback = (route != "direct")
            .then(|| repo.nodes.iter().find(|node| node.id == *route))
            .flatten()
            .filter(|node| node.id != selected && node.balancer.is_none())
            .and_then(|node| outbound(node, &node.id).ok().map(|ob| (node, ob)));
        let tag = match fallback {
            Some((node, ob)) => {
                if !outbounds.iter().any(|existing| existing["tag"] == node.id) {
                    outbounds.push(ob);
                }
                node.id.clone()
            }
            None => "direct".to_string(),
        };
        let mut voice =
            json!({"type":"field","network":"udp","port":DISCORD_VOICE_PORTS,"outboundTag":tag});
        // Android has no process matching; these ports are Discord's media range.
        if !cfg!(target_os = "android") {
            voice["process"] = json!(process_names(DISCORD_PROCESSES));
        }
        rules.push(voice);
    }
    let mut nodes = None;
    let mut outbound_tags: Option<std::collections::HashSet<String>> = None;
    let mut catch_all: Option<String> = None;
    let mut web_verification: Option<Value> = None;
    for rule in crate::services::catalog_service::ordered_rules(&repo.rules) {
        let target = if ["direct", "block"].contains(&rule.server_id.as_str()) {
            rule.server_id.clone()
        } else if rule.server_id == "subscription"
            || rule.server_id == selected
            || rule.server_id.is_empty()
        {
            target_tag.to_string()
        } else if let Some(target) = nodes
            .get_or_insert_with(|| NodeIndex::new(&repo.nodes))
            .target(&rule.server_id)
        {
            if target.balancer.is_none() {
                let tags = outbound_tags.get_or_insert_with(|| {
                    outbounds
                        .iter()
                        .filter_map(|outbound| outbound["tag"].as_str().map(str::to_owned))
                        .collect()
                });
                if !tags.contains(&target.id) {
                    if let Ok(ob) = outbound(target, &target.id) {
                        tags.insert(target.id.clone());
                        outbounds.push(ob);
                    }
                }
            }
            target.id.clone()
        } else {
            target_tag.to_string()
        };
        // Keep an outbound available when its rule is temporarily disabled,
        // so re-enabling it only replaces routing rules through the live API.
        // Global mode keeps automatic rules: a site that refuses the VPN goes direct.
        if !rule.enabled
            || (repo.routing_mode != "rules" && !crate::services::auto_routing::is_automatic(rule))
        {
            continue;
        }
        if rule.name.is_empty() || rule.name.len() > 1024 || rule.name.chars().any(char::is_control)
        {
            return Err(BackendError::new("INVALID_RULE", "Invalid routing rule"));
        }
        let is_balancer_target = balancer_tag.as_deref() == Some(target.as_str());
        let mut compiled = if is_balancer_target {
            json!({"type":"field","balancerTag":target.clone()})
        } else {
            json!({"type":"field","outboundTag":target.clone()})
        };
        match rule.matcher {
            crate::storage::repository::RuleMatcher::Domain => {
                let value = rule.name.trim();
                if let Some(keyword) = value.strip_prefix("keyword:") {
                    if keyword.is_empty()
                        || keyword.len() > 128
                        || keyword.chars().any(|c| {
                            !(c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
                        })
                    {
                        return Err(BackendError::new("INVALID_RULE", "Invalid routing rule"));
                    }
                    compiled["domain"] = json!([format!("keyword:{keyword}")]);
                } else if let Some(host) = value.strip_prefix("full:") {
                    let exact = domain_rule(host)?;
                    let host = exact.strip_prefix("domain:").unwrap_or(host);
                    compiled["domain"] = json!([format!("full:{host}")]);
                } else if let Some((address, prefix)) = value.split_once('/') {
                    if let Ok(ip) = address.parse::<std::net::IpAddr>() {
                        let prefix: u8 = prefix.parse().map_err(|_| {
                            BackendError::new("INVALID_RULE", "Invalid network prefix")
                        })?;
                        if prefix > if ip.is_ipv4() { 32 } else { 128 } {
                            return Err(BackendError::new(
                                "INVALID_RULE",
                                "Invalid network prefix",
                            ));
                        }
                        compiled["ip"] = json!([value]);
                    } else {
                        compiled["domain"] = json!([domain_rule(value)?]);
                    }
                } else if value.parse::<std::net::IpAddr>().is_ok() {
                    compiled["ip"] = json!([value]);
                } else {
                    compiled["domain"] = json!([domain_rule(value)?]);
                }
            }
            // On Android, application rules become the VpnService app lists.
            crate::storage::repository::RuleMatcher::Application if cfg!(target_os = "android") => {
                continue;
            }
            crate::storage::repository::RuleMatcher::Application => {
                compiled["process"] = json!(process_names(&rule.name));
            }
            crate::storage::repository::RuleMatcher::Geosite => {
                let tag = crate::storage::repository::normalize_geo_tag(&rule.name, "geosite")?;
                compiled["domain"] = json!([format!("geosite:{tag}")]);
            }
            crate::storage::repository::RuleMatcher::Geoip => {
                let tag = crate::storage::repository::normalize_geo_tag(&rule.name, "geoip")?;
                compiled["ip"] = json!([format!("geoip:{tag}")]);
            }
            // A provider or preset MATCH must not turn Rules mode into a full tunnel:
            // unmatched traffic stays direct and only the listed services use the VPN.
            // A catch-all the user added replaces that default, so "everything through
            // one server except a few sites" works. It goes last, after every rule.
            crate::storage::repository::RuleMatcher::Final => {
                if rule.preset_id.is_none() && catch_all.is_none() {
                    catch_all = Some(target);
                }
                continue;
            }
        }
        // A protected page and its Cloudflare challenge must use the same exit.
        // GeoSite service lists do not include this shared dependency. A direct
        // HTTPS check still gets HTTP 200 from it, so reachability-based automatic
        // routing cannot discover the IP mismatch. Explicit user rules stay ahead.
        if web_verification.is_none()
            && !matches!(target.as_str(), "direct" | "block")
            && matches!(
                rule.matcher,
                crate::storage::repository::RuleMatcher::Domain
                    | crate::storage::repository::RuleMatcher::Geosite
            )
        {
            web_verification = Some(
                json!({"type":"field", if is_balancer_target { "balancerTag" } else { "outboundTag" }: target, "domain":["domain:challenges.cloudflare.com"]}),
            );
        }
        rules.push(compiled);
    }
    if let Some(verification) = web_verification {
        rules.push(verification);
    }
    let default_target = if repo.routing_mode == "rules" {
        catch_all.unwrap_or_else(|| "direct".to_string())
    } else {
        target_tag.to_string()
    };
    let default_field = if balancer_tag.as_deref() == Some(default_target.as_str()) {
        "balancerTag"
    } else {
        "outboundTag"
    };
    if repo.routing_mode == "rules" {
        // IPIfNonMatch resolves a domain only when no rule matched it. A network
        // catch-all always matched, so GeoIP, ru-blocked and Telegram ranges and
        // manual addresses never saw a domain. An address catch-all leaves room for
        // that second pass. A name the direct resolver cannot answer falls through
        // to the first outbound (the VPN), which resolves it on the server.
        rules
            .push(json!({"type":"field","ip":["0.0.0.0/0","::/0"], default_field: default_target}));
    } else {
        rules.push(json!({"type":"field","network":"tcp,udp", default_field: default_target}));
    }
    if repo.settings.dns_policy.enabled {
        for outbound in &mut outbounds {
            if matches!(
                outbound["protocol"].as_str(),
                Some("vless" | "vmess" | "trojan" | "shadowsocks" | "hysteria")
            ) {
                if outbound.get("streamSettings").is_none() {
                    outbound["streamSettings"] = json!({});
                }
                if outbound["streamSettings"].get("sockopt").is_none() {
                    outbound["streamSettings"]["sockopt"] = json!({});
                }
                outbound["streamSettings"]["sockopt"]["domainStrategy"] = json!("UseIP");
            }
        }
    }
    let mut inbounds = vec![
        json!({"tag":"probe","listen":"127.0.0.1","port":proxy_port,"protocol":"socks","settings":super::probe::inbound_settings()}),
    ];
    if !tun {
        inbounds.push(json!({"tag":"system-proxy","listen":"127.0.0.1","port":metrics_port.checked_add(1).ok_or_else(BackendError::invalid)?,"protocol":"http","settings":{}}));
    }
    if auto_routing {
        inbounds.push(json!({"tag":"probe-direct","listen":"127.0.0.1","port":metrics_port.checked_add(3).ok_or_else(BackendError::invalid)?,"protocol":"socks","settings":{"auth":"noauth","udp":false}}));
    }
    if tun {
        // Capture IPv6 only when the physical network has it; see physical_ipv6_available.
        #[cfg(windows)]
        let routes = if crate::platform::network::physical_ipv6_available() {
            json!(["0.0.0.0/0", "::/0"])
        } else {
            json!(["0.0.0.0/0"])
        };
        #[cfg(not(windows))]
        let routes = json!(["0.0.0.0/0", "::/0"]);
        let ipv6 = routes.as_array().is_some_and(|routes| routes.len() > 1);
        // The sniffed domain replaces the destination address. The VPN server then
        // resolves blocked sites itself, so a stub or foreign-CDN answer from the
        // direct resolver cannot send them to a dead address. Direct traffic resolves
        // through Xray's own DNS (cached, direct in Rules mode) instead of looping the
        // Windows resolver back through the adapter.
        // On Android the VpnService owns the interface, its addresses, routes and
        // DNS; Xray only reads the descriptor it is given.
        let settings = if cfg!(target_os = "android") {
            json!({"name":"LumenTun","mtu":1500})
        } else {
            json!({"name":"LumenTun","mtu":1500,"gateway":["172.31.255.1/30","fd42:6c75:6d65::1/126"],"dns":dns_servers,"autoSystemRoutingTable":routes,"autoOutboundsInterface":"auto"})
        };
        inbounds.push(json!({"tag":"tun","protocol":"tun","settings":settings,"sniffing":{"enabled":true,"destOverride":["http","tls","quic"],"routeOnly":false,"domainsExcluded":[
            // Local names resolve through LLMNR/mDNS, not Xray's resolver: keep the
            // address so the LAN bypass applies.
            "regexp:^[^.]+$","regexp:(^|\\.)(local|lan|home\\.arpa|internal)$","courier.push.apple.com"]}}));
        for outbound in &mut outbounds {
            if outbound["tag"] == "direct" && outbound["protocol"] == "freedom" {
                outbound["settings"] =
                    json!({"domainStrategy": if ipv6 { "UseIPv4v6" } else { "UseIPv4" }});
            }
        }
    }

    // One router strategy in both routing modes lets rules change without
    // restarting the core. The global catch-all still selects the VPN.
    // Match the domain first. IPOnDemand resolved every site before the Russian
    // domain rule, so a .ru site on a foreign CDN was sent through the VPN.
    let mut routing = json!({"domainStrategy":"IPIfNonMatch","rules":rules});
    if let Some(balancer) = &node.balancer {
        routing["balancers"] = json!([{
            "tag": balancer.tag,
            "selector": balancer.selector,
            "strategy": balancer.strategy
        }]);
    }

    Ok(XrayConfig {
        // On Android the access log goes to logcat, one line per connection of every app.
        log: if cfg!(target_os = "android") {
            json!({"loglevel":"warning","access":"none"})
        } else if auto_routing {
            // The `info` level names the sniffed domain and the outbound of every
            // connection, which automatic routing reads (xray::connections).
            json!({"loglevel":"info"})
        } else {
            json!({"loglevel":"warning"})
        },
        api: None,
        inbounds,
        outbounds,
        routing,
        dns,
        stats: json!({}),
        policy: json!({"system":{"statsOutboundUplink":true,"statsOutboundDownlink":true}}),
        // Every Android app can reach loopback; traffic counters come from the
        // embedded core there instead.
        metrics: if cfg!(target_os = "android") {
            Value::Null
        } else {
            json!({"tag":"metrics","listen":format!("127.0.0.1:{metrics_port}")})
        },
        observatory,
        burst_observatory,
    })
}
/// Resolver asked through the VPN when a local resolver cannot answer a name.
const VPN_FALLBACK_RESOLVER: &str = "tcp://1.1.1.1";
/// Discord voice media: current servers listen on 19294-19344, older ones on 50000-50100.
const DISCORD_VOICE_PORTS: &str = "19294-19344,50000-50100";
const DISCORD_PROCESSES: &str = "Discord.exe,DiscordPTB.exe,DiscordCanary.exe";

/// A rule that blocks the Discord application must also keep its voice off the direct path.
fn discord_blocked(repo: &Repository) -> bool {
    repo.routing_mode == "rules"
        && repo.rules.iter().any(|rule| {
            rule.enabled
                && rule.server_id == "block"
                && rule.matcher == crate::storage::repository::RuleMatcher::Application
                && rule.name.split(',').any(|name| {
                    let name = name.trim().replace('\\', "/");
                    let file = name.rsplit('/').next().unwrap_or(&name);
                    // A macOS rule names the app bundle folder or the bare app name.
                    #[cfg(target_os = "macos")]
                    let file = {
                        let bundle = name.trim_end_matches('/');
                        let bundle = bundle.rsplit('/').next().unwrap_or(bundle);
                        let stem = bundle.strip_suffix(".app").unwrap_or(bundle);
                        if stem.contains('.') {
                            file.to_owned()
                        } else {
                            format!("{stem}.exe")
                        }
                    };
                    DISCORD_PROCESSES
                        .split(',')
                        .any(|discord| file.eq_ignore_ascii_case(discord))
                })
        })
}
/// Xray compares a process name case-sensitively with the executable on disk,
/// while Windows names are not: an `example.exe` rule must also match `Example.exe`.
/// Emit the spellings Windows applications use. Paths are matched as written.
pub(crate) fn process_names(value: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for entry in value.split(',') {
        let name = entry.trim().replace('\\', "/");
        if name.is_empty() {
            continue;
        }
        let mut variants = vec![name.clone()];
        if !name.contains('/') {
            let lower = name.to_lowercase();
            let mut chars = lower.chars();
            let title = chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default();
            variants.extend([lower, title, name.to_uppercase()]);
            // macOS has no .exe, and Chromium and Electron apps connect from "<App> Helper".
            #[cfg(target_os = "macos")]
            for variant in variants.clone() {
                let stem = variant
                    .strip_suffix(".exe")
                    .or_else(|| variant.strip_suffix(".EXE"))
                    .unwrap_or(&variant);
                variants.extend([stem.to_owned(), format!("{stem} Helper")]);
            }
        }
        for variant in variants {
            if !names.contains(&variant) {
                names.push(variant);
            }
        }
    }
    names
}
pub(crate) fn domain_rule(value: &str) -> Result<String> {
    let value = value.trim().to_lowercase();
    let value = value.strip_prefix("domain:").unwrap_or(&value);
    let value = value.strip_prefix("*.").unwrap_or(value);
    let url = url::Url::parse(
        &if value.starts_with("https://") || value.starts_with("http://") {
            value.to_owned()
        } else {
            format!("https://{value}")
        },
    )
    .map_err(|_| BackendError::new("INVALID_RULE", "Invalid domain"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(BackendError::new(
            "INVALID_RULE",
            "A domain cannot contain credentials",
        ));
    }
    let host = url
        .host_str()
        .ok_or_else(|| BackendError::new("INVALID_RULE", "Missing domain"))?
        .trim_end_matches('.');
    if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(BackendError::new("INVALID_RULE", "Invalid domain"));
    }
    Ok(format!("domain:{host}"))
}
