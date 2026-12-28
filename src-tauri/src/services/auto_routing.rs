use crate::storage::repository::{Repository, Rule, RuleMatcher};
use crate::xray::connections::CoreEvent;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

pub const PRESET: &str = "auto";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    Direct,
    Vpn,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    Unreachable,
    Refused,
    Works,
}

impl Outcome {
    pub fn from_status(status: u16) -> Self {
        if matches!(status, 403 | 451) {
            Self::Refused
        } else {
            Self::Works
        }
    }

    pub fn from_response(status: u16, final_url: &str) -> Self {
        if is_geo_blocked_url(final_url) {
            Self::Refused
        } else {
            Self::from_status(status)
        }
    }
}

pub fn is_geo_blocked_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    [
        "unavailable-in-region",
        "app-unavailable",
        "unsupported-country",
        "not-available-in-your-region",
        "geo-blocked",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

pub fn should_switch(current: Outcome, other: Outcome) -> bool {
    current != Outcome::Works && other > current
}

const LOCAL_SUFFIXES: &[&str] = &[
    ".local",
    ".lan",
    ".home.arpa",
    ".internal",
    ".localhost",
    ".localdomain",
];

pub fn eligible(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && host.parse::<std::net::IpAddr>().is_err()
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
        && !LOCAL_SUFFIXES
            .iter()
            .any(|suffix| host.ends_with(suffix) || host == &suffix[1..])
}

const SHARED_HOSTING: &[&str] = &[
    "akadns.net",
    "akamai.net",
    "akamaiedge.net",
    "akamaihd.net",
    "akamaized.net",
    "amazonaws.com",
    "azureedge.net",
    "azurefd.net",
    "b-cdn.net",
    "cdn77.org",
    "cloudflare.net",
    "cloudfront.net",
    "digitaloceanspaces.com",
    "edgecastcdn.net",
    "edgekey.net",
    "edgesuite.net",
    "fastly.net",
    "fastlylb.net",
    "gcdn.co",
    "googleapis.com",
    "googleusercontent.com",
    "kxcdn.com",
    "llnwd.net",
    "msedge.net",
    "trafficmanager.net",
    "windows.net",
    "yandexcloud.net",
];

pub fn site_rule(host: &str) -> Option<String> {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if !eligible(&host) {
        return None;
    }
    let registrable = psl::domain_str(&host).unwrap_or(&host);
    let shared = SHARED_HOSTING.iter().any(|shared| {
        registrable == *shared
            || registrable
                .strip_suffix(shared)
                .is_some_and(|rest| rest.ends_with('.'))
    });
    Some(if shared {
        format!("full:{host}")
    } else {
        registrable.to_owned()
    })
}

pub fn domain_rule_covers(value: &str, host: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    let host = host.to_ascii_lowercase();
    if let Some(keyword) = value.strip_prefix("keyword:") {
        return !keyword.is_empty() && host.contains(keyword);
    }
    if let Some(exact) = value.strip_prefix("full:") {
        return host == exact;
    }
    let Ok(normalized) = crate::xray::config::domain_rule(&value) else {
        return false;
    };
    let domain = normalized.trim_start_matches("domain:");
    if domain.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with('.'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Category {
    pub name: String,
    pub domains: Vec<String>,
}

pub fn service_category(geosite: &[u8], host: &str) -> Option<Category> {
    use crate::xray::geo_compact::next_field;
    let mut best: Option<(usize, &str, &[u8])> = None;
    let mut at = 0;
    while at < geosite.len() {
        let site = next_field(geosite, &mut at)?;
        if site.number != 1 {
            continue;
        }
        let mut name = None;
        let mut entries = 0usize;
        let mut lists = false;
        let mut inner = 0;
        while inner < site.payload.len() {
            let field = next_field(site.payload, &mut inner)?;
            match field.number {
                1 => name = std::str::from_utf8(field.payload).ok(),
                2 => {
                    entries += 1;
                    if !lists {
                        lists = matches!(domain_entry(field.payload), Some((kind, value)) if entry_matches(kind, value, host));
                    }
                }
                _ => {}
            }
        }
        let Some(name) = name else { continue };
        if lists
            && entries <= MAX_SERVICE_DOMAINS
            && is_service(name)
            && best.is_none_or(|(count, _, _)| entries < count)
        {
            best = Some((entries, name, site.payload));
        }
    }
    let (_, name, payload) = best?;
    Some(Category {
        name: name.to_ascii_lowercase(),
        domains: category_entries(payload)?,
    })
}

fn category_entries(payload: &[u8]) -> Option<Vec<String>> {
    let mut domains = Vec::new();
    let mut at = 0;
    while at < payload.len() {
        let field = crate::xray::geo_compact::next_field(payload, &mut at)?;
        if field.number != 2 {
            continue;
        }
        match domain_entry(field.payload) {
            Some((TYPE_DOMAIN, value)) => domains.push(value.to_ascii_lowercase()),
            Some((TYPE_FULL, value)) => {
                domains.push(format!("full:{}", value.to_ascii_lowercase()))
            }
            _ => {}
        }
    }
    Some(domains)
}

const MAX_SERVICE_DOMAINS: usize = 1500;
const TYPE_DOMAIN: u64 = 2;
const TYPE_FULL: u64 = 3;

fn is_service(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    const PREFIXES: &[&str] = &[
        "category-",
        "geolocation",
        "tld-",
        "ru-",
        "antifilter",
        "refilter",
        "private",
        "win-",
        "rkn",
    ];
    !(PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        || name.contains("block")
        || name.contains('!')
        || name.contains('@')
        || ["cn", "ads"].contains(&name.as_str()))
}

fn domain_entry(bytes: &[u8]) -> Option<(u64, &str)> {
    use crate::xray::geo_compact::{next_field, varint};
    let mut kind = 0;
    let mut value = None;
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        let key = varint(bytes, &mut at)?;
        match (key >> 3, key & 7) {
            (1, 0) => kind = varint(bytes, &mut at)?,
            (2, 2) => {
                let length = usize::try_from(varint(bytes, &mut at)?).ok()?;
                let end = at.checked_add(length).filter(|end| *end <= bytes.len())?;
                value = std::str::from_utf8(&bytes[at..end]).ok();
                at = end;
            }
            _ => {
                at = start;
                next_field(bytes, &mut at)?;
            }
        }
    }
    Some((kind, value?))
}

fn entry_matches(kind: u64, value: &str, host: &str) -> bool {
    match kind {
        TYPE_DOMAIN => domain_rule_covers(value, host),
        TYPE_FULL => host.eq_ignore_ascii_case(value),
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Site(String),
    Service(String),
}

pub fn add_rule(repo: &mut Repository, target: &Target, path: Path) -> bool {
    let (matcher, name) = match target {
        Target::Site(value) => (RuleMatcher::Domain, value.as_str()),
        Target::Service(category) => (RuleMatcher::Geosite, category.as_str()),
    };
    let automatic = || repo.rules.iter().filter(|r| is_automatic(r));
    if repo.auto_routing_ignored.iter().any(|value| value == name)
        || automatic().any(|r| r.matcher == matcher && r.name == name)
        || automatic().count() >= MAX_RULES
    {
        return false;
    }
    repo.rules.push(Rule {
        id: format!("{PRESET}-{}", uuid::Uuid::new_v4().simple()),
        name: name.to_owned(),
        matcher,
        server_id: match path {
            Path::Vpn => "subscription",
            Path::Direct => "direct",
        }
        .into(),
        enabled: true,
        preset_id: Some(PRESET.into()),
        is_domain: matcher == RuleMatcher::Domain,
    });
    repo.rules = super::catalog_service::ordered_rules(&repo.rules)
        .into_iter()
        .cloned()
        .collect();
    true
}

const MAX_RULES: usize = 2000;
const MAX_IGNORED: usize = 4096;

pub fn is_automatic(rule: &Rule) -> bool {
    rule.preset_id.as_deref() == Some(PRESET)
}

pub fn remember_removed(repo: &mut Repository, ids: &[String]) {
    for rule in repo
        .rules
        .iter()
        .filter(|r| is_automatic(r) && ids.contains(&r.id))
    {
        if !repo.auto_routing_ignored.contains(&rule.name) {
            repo.auto_routing_ignored.push(rule.name.clone());
        }
    }
    let excess = repo.auto_routing_ignored.len().saturating_sub(MAX_IGNORED);
    repo.auto_routing_ignored.drain(..excess);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub host: String,
    pub path: Path,
}

#[derive(Default)]
pub struct Tracker {
    probes: HashSet<u64>,
    sessions: HashMap<u64, (String, Path)>,
    sites: HashMap<String, SiteState>,
}

#[derive(Clone, Copy)]
enum SiteState {
    Checking,
    Checked { at: Instant, worked: bool },
}

impl Tracker {
    pub fn observe(
        &mut self,
        event: CoreEvent,
        now: Instant,
        skip: &dyn Fn(&str) -> bool,
    ) -> Option<Candidate> {
        match event {
            CoreEvent::Probe { session } => {
                if self.probes.len() >= MAX_TRACKED {
                    self.probes.clear();
                }
                self.probes.insert(session);
                None
            }
            CoreEvent::Route {
                session,
                host,
                port,
                outbound,
            } => {
                if self.probes.remove(&session) || port != 443 {
                    return None;
                }
                let path = match outbound.as_deref() {
                    Some("direct") => Path::Direct,
                    Some("block" | "dns") => return None,
                    _ => Path::Vpn,
                };
                site_rule(&host)?;
                let site = host.clone();
                if self.sessions.len() >= MAX_TRACKED {
                    self.sessions.clear();
                }
                self.sessions.insert(session, (host.clone(), path));
                let due = match self.sites.get(&site) {
                    None => true,
                    Some(SiteState::Checking) => false,
                    Some(SiteState::Checked { at, worked }) => {
                        now.saturating_duration_since(*at)
                            >= if *worked { CHECK_AGAIN } else { RETRY_FAILED }
                    }
                };
                (due && !skip(&host)).then(|| self.start(site, host, path))
            }
            CoreEvent::Failed { session } => {
                let (host, path) = self.sessions.remove(&session)?;
                site_rule(&host)?;
                let site = host.clone();
                if skip(&host) {
                    return None;
                }
                let due = matches!(
                    self.sites.get(&site),
                    Some(SiteState::Checked { at, worked: true })
                        if now.saturating_duration_since(*at) >= RECHECK_ON_FAILURE
                );
                due.then(|| self.start(site, host, path))
            }
        }
    }

    fn start(&mut self, site: String, host: String, path: Path) -> Candidate {
        if self.sites.len() >= MAX_TRACKED {
            self.sites
                .retain(|_, state| matches!(state, SiteState::Checking));
        }
        self.sites.insert(site, SiteState::Checking);
        Candidate { host, path }
    }

    pub fn finished(&mut self, host: &str, now: Instant, worked: bool) {
        if eligible(host) {
            self.sites
                .insert(host.to_owned(), SiteState::Checked { at: now, worked });
        }
    }
}

#[derive(Default)]
struct Coverage {
    sites: Vec<String>,
    services: HashMap<String, Vec<String>>,
}

impl Coverage {
    fn covers(&self, host: &str) -> bool {
        self.sites
            .iter()
            .any(|value| domain_rule_covers(value, host))
            || self
                .services
                .values()
                .flatten()
                .any(|value| entry_covers(value, host))
    }
}

pub fn follows_redirect(first: &str, next: &str, hops: usize) -> bool {
    hops < MAX_REDIRECTS && site_rule(first).is_some_and(|site| site_rule(next) == Some(site))
}

const MAX_REDIRECTS: usize = 3;

fn entry_covers(value: &str, host: &str) -> bool {
    match value.strip_prefix("full:") {
        Some(exact) => host == exact,
        None => domain_rule_covers(value, host),
    }
}

use std::sync::atomic::{AtomicBool, Ordering};

static FEED: std::sync::Mutex<Option<(u64, tokio::sync::mpsc::Sender<CoreEvent>)>> =
    std::sync::Mutex::new(None);
static WATCHING: AtomicBool = AtomicBool::new(false);

pub fn observe(line: &[u8]) {
    let watching = WATCHING.load(Ordering::Relaxed);
    #[cfg(windows)]
    let relaying = !watching && crate::platform::helper_log::relaying();
    #[cfg(not(windows))]
    let relaying = false;
    if !watching && !relaying {
        return;
    }
    let Some(event) = crate::xray::connections::parse(line) else {
        return;
    };
    if watching {
        deliver(event);
    } else {
        #[cfg(windows)]
        crate::platform::helper_log::relay(&event);
    }
}

pub fn deliver(event: CoreEvent) {
    if !WATCHING.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(feed) = FEED.lock() {
        if let Some((_, sender)) = feed.as_ref() {
            let _ = sender.try_send(event);
        }
    }
}

fn stop_watching(generation: u64) {
    if let Ok(mut feed) = FEED.lock() {
        if feed.as_ref().is_some_and(|(owner, _)| *owner == generation) {
            *feed = None;
            WATCHING.store(false, Ordering::Relaxed);
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
const PARALLEL_CHECKS: usize = 4;
#[cfg(any(windows, target_os = "macos"))]
const MAX_QUEUE: usize = 512;
#[cfg(any(windows, target_os = "macos"))]
const COVERAGE_TTL: Duration = Duration::from_secs(5);

#[cfg(any(windows, target_os = "macos"))]
pub fn start(
    state: std::sync::Arc<crate::app::state::AppState>,
    app: tauri::AppHandle,
    server_id: String,
    proxy_port: u16,
    direct_port: u16,
    generation: u64,
) {
    let (sender, mut events) = tokio::sync::mpsc::channel(1024);
    if let Ok(mut feed) = FEED.lock() {
        *feed = Some((generation, sender));
        WATCHING.store(true, Ordering::Relaxed);
    }
    tauri::async_runtime::spawn(async move {
        let current = || state.connection_generation.load(Ordering::Acquire) == generation;
        let ping_url = state.repository.read().await.settings.ping_url.clone();
        let Some(clients) = Clients::new(proxy_port, direct_port, ping_url) else {
            log::warn!("Automatic routing is off: the check clients could not start");
            stop_watching(generation);
            return;
        };
        let clients = std::sync::Arc::new(clients);
        let mut tracker = Tracker::default();
        let mut coverage = std::sync::Arc::new(Coverage::default());
        let mut coverage_at: Option<Instant> = None;
        let mut queue = std::collections::VecDeque::new();
        let mut checks = tokio::task::JoinSet::<(String, Decision)>::new();
        log::info!("Automatic routing watches the connection");
        loop {
            tokio::select! {
                event = events.recv() => {
                    let Some(event) = event else { break };
                    if !current() {
                        break;
                    }
                    if coverage_at.is_none_or(|at| at.elapsed() >= COVERAGE_TTL) {
                        coverage = std::sync::Arc::new(read_coverage(&state, &coverage).await);
                        coverage_at = Some(Instant::now());
                    }
                    let covered = coverage.clone();
                    if let Some(candidate) = tracker.observe(event, Instant::now(), &|host| covered.covers(host)) {
                        if queue.len() < MAX_QUEUE {
                            queue.push_back(candidate);
                        } else {
                            tracker.finished(&candidate.host, Instant::now(), false);
                        }
                    }
                }
                Some(result) = checks.join_next(), if !checks.is_empty() => {
                    let Ok((host, decision)) = result else { continue };
                    if !current() {
                        break;
                    }
                    match decision {
                        Decision::Keep { worked } => tracker.finished(&host, Instant::now(), worked),
                        Decision::Switch(path) => {
                            tracker.finished(&host, Instant::now(), true);
                            if switch(&state, &app, &server_id, generation, &host, path).await {
                                coverage_at = None;
                            }
                        }
                    }
                }
                _ = tokio::time::sleep(Duration::from_secs(30)) => {
                    if !current() {
                        break;
                    }
                }
            }
            while checks.len() < PARALLEL_CHECKS {
                let Some(candidate) = queue.pop_front() else {
                    break;
                };
                let clients = clients.clone();
                checks.spawn(async move {
                    let decision = decide(&clients, &candidate).await;
                    (candidate.host, decision)
                });
            }
        }
        checks.abort_all();
        stop_watching(generation);
        log::info!("Automatic routing stopped with its connection");
    });
}

#[cfg(any(windows, target_os = "macos"))]
async fn read_coverage(state: &crate::app::state::AppState, previous: &Coverage) -> Coverage {
    let (sites, services) = {
        let repo = state.repository.read().await;
        let rules_mode = repo.routing_mode == "rules";
        let sites: Vec<String> = repo
            .rules
            .iter()
            .filter(|r| r.enabled && r.matcher == RuleMatcher::Domain)
            .filter(|r| is_automatic(r) || (rules_mode && !is_builtin_preset(r)))
            .map(|r| r.name.clone())
            .collect();
        let services: Vec<String> = repo
            .rules
            .iter()
            .filter(|r| r.enabled && is_automatic(r) && r.matcher == RuleMatcher::Geosite)
            .map(|r| r.name.clone())
            .collect();
        (sites, services)
    };
    let mut known = HashMap::new();
    let mut missing = Vec::new();
    for name in services {
        match previous.services.get(&name) {
            Some(domains) => {
                known.insert(name, domains.clone());
            }
            None => missing.push(name),
        }
    }
    if !missing.is_empty() {
        let path = crate::xray::geo::assets_for_core(&state.core.read().await).join("geosite.dat");
        let found = tokio::task::spawn_blocking(move || {
            let data = std::fs::read(path).unwrap_or_default();
            missing
                .into_iter()
                .map(|name| {
                    let domains = category_domains(&data, &name).unwrap_or_default();
                    (name, domains)
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        known.extend(found);
    }
    Coverage {
        sites,
        services: known,
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn is_builtin_preset(rule: &Rule) -> bool {
    matches!(
        rule.preset_id.as_deref(),
        Some("russia-optimized" | "bypass-blocking" | "russia-direct")
    )
}

#[cfg(any(windows, target_os = "macos"))]
enum Decision {
    Keep { worked: bool },
    Switch(Path),
}

#[cfg(any(windows, target_os = "macos"))]
struct Clients {
    vpn: reqwest::Client,
    direct: reqwest::Client,
    ping_url: String,
}

#[cfg(any(windows, target_os = "macos"))]
impl Clients {
    fn new(proxy_port: u16, direct_port: u16, ping_url: String) -> Option<Self> {
        let build = |proxy: reqwest::Proxy| {
            reqwest::Client::builder()
                .no_proxy()
                .proxy(proxy)
                .redirect(reqwest::redirect::Policy::custom(|attempt| {
                    let first = attempt.previous().first().and_then(|url| url.host_str());
                    let next = attempt.url().host_str();
                    let hops = attempt.previous().len().saturating_sub(1);
                    match (first, next) {
                        (Some(first), Some(next)) if follows_redirect(first, next, hops) => {
                            attempt.follow()
                        }
                        _ => attempt.stop(),
                    }
                }))
                .connect_timeout(Duration::from_secs(6))
                .pool_max_idle_per_host(0)
                .build()
                .ok()
        };
        Some(Self {
            vpn: build(crate::xray::probe::proxy(proxy_port).ok()?)?,
            direct: build(reqwest::Proxy::all(format!("socks5h://127.0.0.1:{direct_port}")).ok()?)?,
            ping_url,
        })
    }
    async fn vpn_alive(&self) -> bool {
        let request = self.vpn.get(&self.ping_url).send();
        matches!(
            tokio::time::timeout(Duration::from_secs(8), request).await,
            Ok(Ok(response)) if !response.status().is_server_error()
        )
    }
    fn on(&self, path: Path) -> &reqwest::Client {
        match path {
            Path::Vpn => &self.vpn,
            Path::Direct => &self.direct,
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
fn other(path: Path) -> Path {
    match path {
        Path::Vpn => Path::Direct,
        Path::Direct => Path::Vpn,
    }
}

#[cfg(any(windows, target_os = "macos"))]
async fn decide(clients: &Clients, candidate: &Candidate) -> Decision {
    let here = clients.on(candidate.path);
    let mut current = check(here, &candidate.host).await;
    if current != Outcome::Works {
        tokio::time::sleep(Duration::from_secs(1)).await;
        current = current.max(check(here, &candidate.host).await);
    }
    if current == Outcome::Works {
        return Decision::Keep { worked: true };
    }
    let there = other(candidate.path);
    let better = check(clients.on(there), &candidate.host).await;
    if !should_switch(current, better)
        || (candidate.path == Path::Vpn && !clients.vpn_alive().await)
    {
        return Decision::Keep { worked: false };
    }
    Decision::Switch(there)
}

#[cfg(any(windows, target_os = "macos"))]
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
#[cfg(any(windows, target_os = "macos"))]
const BODY_LIMIT: usize = 64 * 1024;

#[cfg(any(windows, target_os = "macos"))]
async fn check(client: &reqwest::Client, host: &str) -> Outcome {
    let request = client
        .get(format!("https://{host}/"))
        .header(reqwest::header::USER_AGENT, USER_AGENT)
        .header(
            reqwest::header::ACCEPT,
            "text/html,application/xhtml+xml,*/*;q=0.8",
        )
        .send();
    let mut response = match tokio::time::timeout(Duration::from_secs(10), request).await {
        Ok(Ok(response)) => response,
        _ => return Outcome::Unreachable,
    };
    let outcome = Outcome::from_response(response.status().as_u16(), response.url().as_str());
    let mut read = 0usize;
    while read < BODY_LIMIT {
        match tokio::time::timeout(Duration::from_secs(6), response.chunk()).await {
            Ok(Ok(Some(chunk))) => read += chunk.len(),
            Ok(Ok(None)) => break,
            Ok(Err(_)) | Err(_) => return Outcome::Unreachable,
        }
    }
    outcome
}

#[cfg(any(windows, target_os = "macos"))]
async fn switch(
    state: &std::sync::Arc<crate::app::state::AppState>,
    app: &tauri::AppHandle,
    server_id: &str,
    generation: u64,
    host: &str,
    path: Path,
) -> bool {
    use tauri::Emitter;
    let Some(site) = site_rule(host) else {
        return false;
    };
    let geosite = crate::xray::geo::assets_for_core(&state.core.read().await).join("geosite.dat");
    let lookup = host.to_owned();
    let service = tokio::task::spawn_blocking(move || {
        service_category(&std::fs::read(geosite).ok()?, &lookup)
    })
    .await
    .ok()
    .flatten();
    let target = match service {
        Some(category) => Target::Service(category.name),
        None => Target::Site(site),
    };
    let _transaction = state.updates.lock().await;
    if state.connection_generation.load(Ordering::Acquire) != generation {
        return false;
    }
    let change = match super::catalog_service::add_auto_rule(state, &target, path).await {
        Ok(change) => change,
        Err(error) => {
            log::warn!("Automatic rule was not saved: {}", error.code);
            return false;
        }
    };
    let Some((before, after)) = change else {
        return false;
    };
    log::info!(
        "Automatic routing: a {} now {}",
        match target {
            Target::Service(_) => "service",
            Target::Site(_) => "site",
        },
        match path {
            Path::Vpn => "uses the VPN",
            Path::Direct => "goes direct",
        }
    );
    match super::vpn_service::apply_live_rules(state, server_id, &before, &after).await {
        Ok(crate::engine::LiveRoutingStatus::Applied) => {}
        Ok(_) => log::warn!("Automatic rule is saved and applies on the next connection"),
        Err(error) => log::warn!(
            "Automatic rule is saved but was not applied: {}",
            error.code
        ),
    }
    let catalog = super::catalog_service::snapshot(&after, &*state.latencies.read().await);
    let _ = app.emit("catalog://changed", catalog);
    true
}

fn category_domains(geosite: &[u8], name: &str) -> Option<Vec<String>> {
    use crate::xray::geo_compact::next_field;
    let mut at = 0;
    while at < geosite.len() {
        let site = next_field(geosite, &mut at)?;
        if site.number != 1 {
            continue;
        }
        let mut inner = 0;
        while inner < site.payload.len() {
            let field = next_field(site.payload, &mut inner)?;
            if field.number == 1 {
                if std::str::from_utf8(field.payload)
                    .is_ok_and(|value| value.eq_ignore_ascii_case(name))
                {
                    return category_entries(site.payload);
                }
                break;
            }
        }
    }
    None
}

const CHECK_AGAIN: Duration = Duration::from_secs(12 * 3600);
const RETRY_FAILED: Duration = Duration::from_secs(3600);
const RECHECK_ON_FAILURE: Duration = Duration::from_secs(300);
const MAX_TRACKED: usize = 4096;

#[cfg(test)]
mod tests;
