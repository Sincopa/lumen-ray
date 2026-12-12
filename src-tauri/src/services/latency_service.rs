use crate::{app::state::AppState, domain::errors::Result};
use std::time::{Duration, Instant};

static PROBES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

pub async fn ping(state: &AppState, id: String) -> Result<serde_json::Value> {
    let (value, lead) = ping_inner(state, &id).await?;
    if let Some(lead) = lead {
        if let Err(error) = super::catalog_service::set_balancer_lead(state, &id, &lead).await {
            log::warn!(
                "Could not save the auto server's lead member: {}",
                error.code
            );
        }
    }
    state
        .latencies
        .write()
        .await
        .insert(id.clone(), value.clone());
    if state
        .repository
        .read()
        .await
        .nodes
        .iter()
        .any(|node| node.id == id)
    {
        state
            .server_quality
            .write()
            .await
            .entry(id)
            .or_default()
            .record(value.as_u64());
    }
    Ok(value)
}
async fn ping_inner(state: &AppState, id: &str) -> Result<(serde_json::Value, Option<String>)> {
    #[cfg(any(windows, target_os = "macos", target_os = "android"))]
    {
        let Some(core) = isolated_core(state, id, true).await else {
            return Ok((serde_json::json!("timeout"), None));
        };
        let ping_url = state.repository.read().await.settings.ping_url.clone();
        let members = core.members.clone();
        let ports: Vec<u16> = if members.is_empty() {
            vec![core.proxy_port]
        } else {
            members.iter().map(|(_, port)| *port).collect()
        };
        let elapsed = timings(&ports, ping_url.trim()).await;
        core.stop().await;
        let lead = if members.is_empty() {
            None
        } else {
            let current = state
                .repository
                .read()
                .await
                .balancer_leads
                .get(id)
                .cloned();
            let timed: Vec<(String, Option<u64>)> = members
                .into_iter()
                .map(|(tag, _)| tag)
                .zip(elapsed.iter().copied())
                .collect();
            crate::xray::config::next_lead(current.as_deref(), &timed)
                .filter(|lead| current.as_ref() != Some(lead))
        };
        let value = match elapsed.into_iter().flatten().min() {
            Some(elapsed) => serde_json::json!(elapsed),
            None => serde_json::json!("timeout"),
        };
        Ok((value, lead))
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "android")))]
    {
        let _ = (state, id);
        Ok((serde_json::json!("timeout"), None))
    }
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) struct IsolatedCore {
    pub proxy_port: u16,
    pub members: Vec<(String, u16)>,
    child: crate::platform::process::CoreProcess,
    _permit: tokio::sync::SemaphorePermit<'static>,
}

#[cfg(any(windows, target_os = "macos"))]
impl IsolatedCore {
    pub async fn stop(mut self) {
        let _ = self.child.kill().await;
    }
}

#[cfg(target_os = "android")]
pub(crate) struct IsolatedCore {
    pub proxy_port: u16,
    pub members: Vec<(String, u16)>,
    probe: i64,
    _permit: tokio::sync::SemaphorePermit<'static>,
}

#[cfg(target_os = "android")]
impl IsolatedCore {
    pub async fn stop(self) {
        crate::platform::android::stop_probe(self.probe).await;
    }
}

#[cfg(target_os = "android")]
pub(crate) async fn isolated_core(
    state: &AppState,
    id: &str,
    members: bool,
) -> Option<IsolatedCore> {
    let permit = PROBES.acquire().await.ok()?;
    let mut repo = state.repository.read().await.clone();
    repo.rules.clear();
    repo.routing_mode = "global".into();
    repo.discord_voice_routes.clear();
    repo.settings.dns_policy.enabled = false;
    if repo.settings.dns_server == "system" {
        repo.settings.dns_server = crate::storage::repository::Settings::default().dns_server;
    }
    let assets = crate::xray::geo::assets_for_core(&state.core.read().await);
    let _startup = crate::engine::CORE_STARTUP.lock().await;
    let tags = if members {
        member_tags(&repo, id)
    } else {
        Vec::new()
    };
    for _ in 0..2 {
        let (proxy, metrics) = crate::engine::xray::ports().ok()?;
        let member_ports = probe_ports(tags.len(), &core_ports(proxy, metrics))?;
        let config = crate::xray::config::build(&repo, id, proxy, metrics, false).ok()?;
        let mut config = serde_json::to_value(config).ok()?;
        if let Some(inbounds) = config
            .get_mut("inbounds")
            .and_then(serde_json::Value::as_array_mut)
        {
            inbounds.retain(|inbound| inbound["tag"] == "probe");
        }
        let members = paired(&tags, &member_ports);
        crate::xray::config::add_member_probes(&mut config, &members);
        let bytes = serde_json::to_vec(&config).ok()?;
        if let Some(probe) =
            crate::platform::android::start_probe(&bytes, &assets.to_string_lossy()).await
        {
            return Some(IsolatedCore {
                proxy_port: proxy,
                members,
                probe,
                _permit: permit,
            });
        }
    }
    None
}

#[cfg(any(windows, target_os = "macos"))]
pub(crate) async fn isolated_core(
    state: &AppState,
    id: &str,
    members: bool,
) -> Option<IsolatedCore> {
    let permit = PROBES.acquire().await.ok()?;
    let mut repo = state.repository.read().await.clone();
    repo.rules.clear();
    repo.routing_mode = "global".into();
    repo.discord_voice_routes.clear();
    repo.settings.dns_policy.enabled = false;
    repo.settings.auto_routing = false;
    if repo.settings.dns_server == "system" {
        repo.settings.dns_server = crate::storage::repository::Settings::default().dns_server;
    }
    let tags = if members {
        member_tags(&repo, id)
    } else {
        Vec::new()
    };
    let startup = crate::engine::CORE_STARTUP.lock().await;
    let (proxy, metrics) = crate::engine::xray::ports().ok()?;
    let member_ports = probe_ports(tags.len(), &core_ports(proxy, metrics))?;
    let config = crate::xray::config::build(&repo, id, proxy, metrics, false).ok()?;
    let mut config = serde_json::to_value(config).ok()?;
    if let Some(inbounds) = config
        .get_mut("inbounds")
        .and_then(serde_json::Value::as_array_mut)
    {
        inbounds.retain(|inbound| inbound["tag"] == "probe");
    }
    let members = paired(&tags, &member_ports);
    crate::xray::config::add_member_probes(&mut config, &members);
    #[cfg(windows)]
    {
        if crate::platform::network::tunnel_ready() {
            if let Some(interface) = crate::platform::network::physical_interface() {
                crate::xray::config::bind_outbounds(&mut config, &interface);
            }
        }
    }
    let bytes = serde_json::to_vec(&config).ok()?;
    let core = state.core.read().await.clone();
    let mut child = crate::platform::process::CoreProcess::spawn(&core, &bytes)
        .await
        .ok()?;

    let mut ready = false;
    let mut waiting: Vec<u16> = std::iter::once(proxy)
        .chain(member_ports.iter().copied())
        .collect();
    for _ in 0..20 {
        if child.try_wait().map(|w| w.is_some()).unwrap_or(true) {
            break;
        }
        while let Some(&port) = waiting.first() {
            if tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
                .await
                .is_err()
            {
                break;
            }
            waiting.remove(0);
        }
        if waiting.is_empty() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    drop(startup);
    if !ready {
        let _ = child.kill().await;
        return None;
    }
    Some(IsolatedCore {
        proxy_port: proxy,
        members,
        child,
        _permit: permit,
    })
}

#[cfg(any(windows, target_os = "macos", target_os = "android"))]
fn member_tags(repo: &crate::storage::repository::Repository, id: &str) -> Vec<String> {
    repo.nodes
        .iter()
        .find(|node| node.id == id)
        .and_then(|node| node.balancer.as_ref())
        .map(crate::xray::config::balancer_members)
        .unwrap_or_default()
}

#[cfg(any(windows, target_os = "macos", target_os = "android"))]
fn paired(tags: &[String], ports: &[u16]) -> Vec<(String, u16)> {
    tags.iter().cloned().zip(ports.iter().copied()).collect()
}

#[cfg(any(windows, target_os = "macos", target_os = "android"))]
fn core_ports(proxy: u16, metrics: u16) -> [u16; 4] {
    [
        proxy,
        metrics,
        metrics.saturating_add(1),
        metrics.saturating_add(2),
    ]
}

#[cfg(any(windows, target_os = "macos", target_os = "android"))]
pub(crate) fn probe_ports(count: usize, taken: &[u16]) -> Option<Vec<u16>> {
    let mut held = Vec::with_capacity(count + taken.len());
    let mut ports = Vec::with_capacity(count);
    while ports.len() < count {
        if held.len() >= count + taken.len() + 16 {
            return None;
        }
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).ok()?;
        let port = listener.local_addr().ok()?.port();
        if !taken.contains(&port) {
            ports.push(port);
        }
        held.push(listener);
    }
    Some(ports)
}

#[cfg(any(windows, target_os = "macos", target_os = "android"))]
async fn timings(ports: &[u16], custom_url: &str) -> Vec<Option<u64>> {
    let mut probes = tokio::task::JoinSet::new();
    for (index, &port) in ports.iter().enumerate() {
        let url = custom_url.to_owned();
        probes.spawn(async move { (index, probe_target(port, &url).await) });
    }
    let mut elapsed = vec![None; ports.len()];
    while let Some(result) = probes.join_next().await {
        if let Ok((index, value)) = result {
            elapsed[index] = value;
        }
    }
    elapsed
}

const PROBE_BUDGET: Duration = Duration::from_secs(if cfg!(target_os = "android") { 8 } else { 5 });
const PROBE_SAMPLES: usize = 2;

async fn probe_target(proxy_port: u16, custom_url: &str) -> Option<u64> {
    let proxy = crate::xray::probe::proxy(proxy_port).ok()?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .proxy(proxy)
        .redirect(reqwest::redirect::Policy::none())
        .tcp_nodelay(true)
        .pool_max_idle_per_host(1)
        .timeout(PROBE_BUDGET)
        .build()
        .ok()?;
    let deadline = tokio::time::Instant::now() + PROBE_BUDGET;

    for endpoint in std::iter::once(custom_url)
        .filter(|url| !url.is_empty())
        .chain([
            "https://www.google.com/generate_204",
            "https://cp.cloudflare.com/generate_204",
        ])
    {
        let cold_deadline = if cfg!(target_os = "android") {
            deadline.min(tokio::time::Instant::now() + PROBE_BUDGET / 2)
        } else {
            deadline
        };
        let Ok(Some(cold)) =
            tokio::time::timeout_at(cold_deadline, request(&client, endpoint)).await
        else {
            if tokio::time::Instant::now() >= deadline {
                return None;
            }
            continue;
        };

        let mut best = None;
        for _ in 0..PROBE_SAMPLES {
            let pause = tokio::time::sleep(Duration::from_millis(100));
            if tokio::time::timeout_at(deadline, pause).await.is_err() {
                break;
            }
            match tokio::time::timeout_at(deadline, request(&client, endpoint)).await {
                Ok(Some(elapsed)) => best = Some(best.map_or(elapsed, |b: u64| b.min(elapsed))),
                Ok(None) => {}
                Err(_) => break,
            }
        }
        return Some(best.unwrap_or(cold).max(1));
    }
    None
}

async fn request(client: &reqwest::Client, endpoint: &str) -> Option<u64> {
    let start = Instant::now();
    let res = client.get(endpoint).send().await.ok()?;
    let elapsed = start.elapsed().as_millis() as u64;
    let status = res.status().as_u16();
    let ok = if endpoint.ends_with("/generate_204") {
        status == 204
    } else {
        (200..=299).contains(&status)
    };
    let _ = res.bytes().await;
    ok.then_some(elapsed)
}
