//! Automatic routing: a site that does not open on its current path moves to
//! the other one. A site that fails directly goes through the VPN; a site that
//! fails through the VPN (it refuses foreign addresses) goes direct.
//!
//! The core reports every connection with its sniffed domain and outbound at
//! the `info` log level (`xray::connections`). Each new site is checked once on
//! the path it took, and only a failure is checked on the other path. A rule is
//! added only when the other path works better, so a site that is down
//! everywhere keeps its route. The rule covers the site with every subdomain,
//! or the whole service (all YouTube domains, say) when the geosite database
//! lists the site under a service of its own.
//!
//! Destinations stay in memory. Only a rule that was added is saved, as any
//! rule the user adds; logs never name a site.

use crate::storage::repository::{Repository, Rule, RuleMatcher};
use crate::xray::connections::CoreEvent;
use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

/// `Rule::preset_id` of rules this module adds.
pub const PRESET: &str = "auto";

/// Where traffic of a site leaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    Direct,
    Vpn,
}

/// How a site answered one check, from worst to best.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    /// No answer: reset, timeout, certificate of a block page, frozen transfer.
    Unreachable,
    /// The server answered and refused this path (403 or 451).
    Refused,
    Works,
}

impl Outcome {
    /// Any HTTP answer means the path reaches the server. 403 and 451 are how
    /// sites refuse a country or a VPN address.
    pub fn from_status(status: u16) -> Self {
        if matches!(status, 403 | 451) {
            Self::Refused
        } else {
            Self::Works
        }
    }
}

/// Whether the other path should carry a site after both were checked.
pub fn should_switch(current: Outcome, other: Outcome) -> bool {
    current != Outcome::Works && other > current
}

/// Names that resolve on the local network, never through a public resolver.
const LOCAL_SUFFIXES: &[&str] = &[
    ".local",
    ".lan",
    ".home.arpa",
    ".internal",
    ".localhost",
    ".localdomain",
];

/// A domain name of a public site: not an address, a single label or a local name.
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

/// Registrable domains whose subdomains belong to unrelated customers of a
/// CDN or a cloud, and that the Public Suffix List does not split itself.
/// A rule for one of them names the exact host.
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

/// Value of the Domain rule that covers `host`: its registrable domain with
/// every subdomain, or `full:host` on infrastructure that many unrelated sites
/// share.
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

/// Whether a Domain rule value (`example.com`, `domain:`, `full:`, `keyword:`,
/// `*.`) matches `host`. Address rules never match a name.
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

/// A geosite category that lists one service, with its plain domain entries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Category {
    pub name: String,
    /// `domain:` entries; a `full:` entry is kept with that prefix.
    pub domains: Vec<String>,
}

/// The smallest service category of a geosite database that lists `host`.
/// Region, aggregate and blocking lists are never used.
pub fn service_category(geosite: &[u8], host: &str) -> Option<Category> {
    use crate::xray::geo_compact::next_field;
    // (entries, name, category payload) of the best match so far.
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

/// Domain and full entries of a category message, as `Category::domains`.
/// Keyword and regex entries are left out.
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

/// A category larger than this is a list of many services, not one service.
const MAX_SERVICE_DOMAINS: usize = 1500;
/// Geosite domain types: a domain with its subdomains, and one exact name.
const TYPE_DOMAIN: u64 = 2;
const TYPE_FULL: u64 = 3;

/// Region, aggregate and blocking lists route far more than the site that
/// failed, so automatic routing never adds them.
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

/// Type and value of a geosite domain entry; attributes are skipped.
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

/// What a new automatic rule matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A Domain rule value from `site_rule`.
    Site(String),
    /// A geosite category.
    Service(String),
}

/// Add an automatic rule unless the user removed the same one before or it
/// already exists. Returns whether the rules changed.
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

/// Automatic rules kept at most; a full list stops adding.
const MAX_RULES: usize = 2000;
/// Removed automatic rules remembered at most; the oldest go first.
const MAX_IGNORED: usize = 4096;

pub fn is_automatic(rule: &Rule) -> bool {
    rule.preset_id.as_deref() == Some(PRESET)
}

/// Remember automatic rules the user removes, so they do not come back.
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

/// A site to check: the host that was opened and the path it took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub host: String,
    pub path: Path,
}

/// Probe results belong to a host. A working front page says nothing about an
/// API or login subdomain; saved rules still cover the whole registrable site.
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
    /// The site to check after `event`, if any. `skip` is true for sites a
    /// rule already decides (an automatic rule, or a manual site rule).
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
                // Matching rules costs more than the lookup: only for new sites.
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

    /// Record the result of a check of `host`: `worked` is false when neither
    /// path opened it.
    pub fn finished(&mut self, host: &str, now: Instant, worked: bool) {
        if eligible(host) {
            self.sites
                .insert(host.to_owned(), SiteState::Checked { at: now, worked });
        }
    }
}

/// Sites a rule already decides: automatic rules, and in Rules mode the site
/// rules of the user and the subscription, which come before automatic ones.
#[derive(Default)]
struct Coverage {
    sites: Vec<String>,
    /// Domain entries of each automatic geosite rule.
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

/// Whether a check follows a redirect from the site's `first` host to `next`
/// after `hops` redirects: a front page often redirects to its language or
/// `www` version, which is the page that shows whether transfers freeze.
pub fn follows_redirect(first: &str, next: &str, hops: usize) -> bool {
    hops < MAX_REDIRECTS && site_rule(first).is_some_and(|site| site_rule(next) == Some(site))
}

const MAX_REDIRECTS: usize = 3;

/// Whether a category entry from `service_category` matches `host`.
fn entry_covers(value: &str, host: &str) -> bool {
    match value.strip_prefix("full:") {
        Some(exact) => host == exact,
        None => domain_rule_covers(value, host),
    }
}

// ---------------------------------------------------------------------------
// Live part: core output in, checks out, rules applied to the running core.

use std::sync::atomic::{AtomicBool, Ordering};

/// The running session's event channel and its connection generation.
static FEED: std::sync::Mutex<Option<(u64, tokio::sync::mpsc::Sender<CoreEvent>)>> =
    std::sync::Mutex::new(None);
static WATCHING: AtomicBool = AtomicBool::new(false);

/// Called for every line the core prints. Costs an atomic load or two while
/// automatic routing is off. In TUN mode on Windows the core runs in the
/// elevated tunnel helper, where nothing watches: the helper relays the event
/// to Lumen over its log pipe, which hands it to `deliver`.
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

/// Hand an event of the running connection's core to automatic routing.
pub fn deliver(event: CoreEvent) {
    if !WATCHING.load(Ordering::Relaxed) {
        return;
    }
    if let Ok(feed) = FEED.lock() {
        if let Some((_, sender)) = feed.as_ref() {
            // A full queue drops the event: the site comes up again.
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

/// Checks running at once.
#[cfg(any(windows, target_os = "macos"))]
const PARALLEL_CHECKS: usize = 4;
/// Sites waiting for a check at most; more are dropped and come up again.
#[cfg(any(windows, target_os = "macos"))]
const MAX_QUEUE: usize = 512;
/// How often the rules that decide sites are read again.
#[cfg(any(windows, target_os = "macos"))]
const COVERAGE_TTL: Duration = Duration::from_secs(5);

/// Watch the connection `generation` until it ends. `proxy_port` is the
/// `probe` inbound (the VPN), `direct_port` the `probe-direct` inbound.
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

/// The rules that decide sites now. Domain lists of automatic geosite rules
/// are kept from the previous read and looked up once for new ones.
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
        // A category the database no longer has, or a database that cannot be
        // read, counts as empty: the file is not read again every few seconds.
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

/// Presets that ship with Lumen rank after automatic rules (see
/// `catalog_service::ordered_rules`), so they do not decide a site.
#[cfg(any(windows, target_os = "macos"))]
fn is_builtin_preset(rule: &Rule) -> bool {
    matches!(
        rule.preset_id.as_deref(),
        Some("russia-optimized" | "bypass-blocking" | "russia-direct")
    )
}

/// What one check decided for a site.
#[cfg(any(windows, target_os = "macos"))]
enum Decision {
    /// The route stays: the site opened on it (`worked`), or on neither path.
    Keep { worked: bool },
    /// The other path opens the site better.
    Switch(Path),
}

#[cfg(any(windows, target_os = "macos"))]
struct Clients {
    vpn: reqwest::Client,
    direct: reqwest::Client,
    /// Settings > ping URL: answers through any working VPN.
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
                        // The redirect itself is the answer.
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
    /// Whether the VPN carries traffic at all. A dead VPN makes every site
    /// look as if it refused the VPN.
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

/// Check a site on its path, twice if it fails, then on the other path.
#[cfg(any(windows, target_os = "macos"))]
async fn decide(clients: &Clients, candidate: &Candidate) -> Decision {
    let here = clients.on(candidate.path);
    let mut current = check(here, &candidate.host).await;
    if current != Outcome::Works {
        // One lost packet is not a block.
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

/// Browser-like request headers: some sites refuse an unknown client outright.
#[cfg(any(windows, target_os = "macos"))]
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
/// Bytes of the answer read: a block that freezes transfers after the
/// handshake lets the first ~16 KB through.
#[cfg(any(windows, target_os = "macos"))]
const BODY_LIMIT: usize = 64 * 1024;

/// One HTTPS request to the site's front page.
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
        // A certificate that does not match is a block page.
        _ => return Outcome::Unreachable,
    };
    let outcome = Outcome::from_status(response.status().as_u16());
    let mut read = 0usize;
    while read < BODY_LIMIT {
        match tokio::time::timeout(Duration::from_secs(6), response.chunk()).await {
            Ok(Ok(Some(chunk))) => read += chunk.len(),
            Ok(Ok(None)) => break,
            // A reset or a frozen transfer after the headers.
            Ok(Err(_)) | Err(_) => return Outcome::Unreachable,
        }
    }
    outcome
}

/// Add the rule that moves the site of `host` to `path` and apply it to the
/// running core. Returns whether a rule was added.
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

/// Domain entries of the geosite category `name`, as `service_category`
/// returns them.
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

/// A site that opened is checked again after this long.
const CHECK_AGAIN: Duration = Duration::from_secs(12 * 3600);
/// A site that opened on neither path is checked again after this long.
const RETRY_FAILED: Duration = Duration::from_secs(3600);
/// A failed connection to a site that opened before is news after this long.
const RECHECK_ON_FAILURE: Duration = Duration::from_secs(300);
/// Sessions, Lumen's own sessions and sites remembered at most.
const MAX_TRACKED: usize = 4096;

#[cfg(test)]
mod tests {
    use super::*;

    fn route(session: u64, host: &str, outbound: Option<&str>) -> CoreEvent {
        CoreEvent::Route {
            session,
            host: host.into(),
            port: 443,
            outbound: outbound.map(str::to_owned),
        }
    }

    fn never(_: &str) -> bool {
        false
    }

    #[test]
    fn refusal_statuses_rank_below_a_working_answer() {
        assert_eq!(Outcome::from_status(403), Outcome::Refused);
        assert_eq!(Outcome::from_status(451), Outcome::Refused);
        for status in [200, 204, 301, 302, 404, 500, 503] {
            assert_eq!(Outcome::from_status(status), Outcome::Works);
        }
    }

    #[test]
    fn switches_only_to_a_path_that_answers_better() {
        use Outcome::*;
        assert!(should_switch(Unreachable, Works));
        assert!(should_switch(Unreachable, Refused));
        assert!(should_switch(Refused, Works));
        for (current, other) in [
            (Works, Works),
            (Works, Unreachable),
            (Unreachable, Unreachable),
            (Refused, Refused),
            (Refused, Unreachable),
        ] {
            assert!(!should_switch(current, other), "{current:?} -> {other:?}");
        }
    }

    #[test]
    fn only_public_domain_names_are_checked() {
        for host in [
            "example.com",
            "rr3---sn-a.googlevideo.com",
            "xn--80ak6aa92e.com",
        ] {
            assert!(eligible(host), "{host}");
        }
        for host in [
            "",
            "localhost",
            "printer",
            "192.168.1.1",
            "2001:db8::1",
            "nas.local",
            "router.lan",
            "box.home.arpa",
            "bad host.com",
        ] {
            assert!(!eligible(host), "{host}");
        }
    }

    #[test]
    fn a_site_rule_covers_every_subdomain_of_the_registrable_domain() {
        assert_eq!(site_rule("www.example.com").as_deref(), Some("example.com"));
        assert_eq!(site_rule("example.com").as_deref(), Some("example.com"));
        assert_eq!(
            site_rule("a.b.example.co.uk").as_deref(),
            Some("example.co.uk")
        );
        assert_eq!(
            site_rule("rr3---sn-abc.googlevideo.com").as_deref(),
            Some("googlevideo.com")
        );
        assert_eq!(site_rule("192.168.1.1"), None);
    }

    #[test]
    fn a_site_rule_never_covers_other_tenants_of_shared_hosting() {
        for (host, neighbour) in [
            ("user.github.io", "other.github.io"),
            ("d111.cloudfront.net", "d222.cloudfront.net"),
            ("a1.akamaized.net", "a2.akamaized.net"),
            ("app.herokuapp.com", "evil.herokuapp.com"),
            (
                "bucket.storage.googleapis.com",
                "other.storage.googleapis.com",
            ),
        ] {
            let rule = site_rule(host).unwrap();
            assert!(domain_rule_covers(&rule, host), "{rule} misses {host}");
            assert!(
                !domain_rule_covers(&rule, neighbour),
                "{rule} also covers {neighbour}"
            );
        }
    }

    #[test]
    fn domain_rule_values_match_like_the_core() {
        assert!(domain_rule_covers("example.com", "example.com"));
        assert!(domain_rule_covers("example.com", "a.example.com"));
        assert!(domain_rule_covers("domain:example.com", "a.example.com"));
        assert!(domain_rule_covers("*.example.com", "a.example.com"));
        assert!(!domain_rule_covers("example.com", "badexample.com"));
        assert!(domain_rule_covers("full:a.example.com", "a.example.com"));
        assert!(!domain_rule_covers("full:a.example.com", "b.a.example.com"));
        assert!(domain_rule_covers("keyword:tube", "youtube.com"));
        assert!(!domain_rule_covers("203.0.113.0/24", "example.com"));
        assert!(domain_rule_covers("Example.COM", "a.example.com"));
        assert!(domain_rule_covers(
            "https://example.com:443/login",
            "a.example.com"
        ));
    }

    fn put_varint(out: &mut Vec<u8>, mut value: u64) {
        while value >= 0x80 {
            out.push((value as u8) | 0x80);
            value >>= 7;
        }
        out.push(value as u8);
    }

    fn bytes_field(number: u64, payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        put_varint(&mut out, number << 3 | 2);
        put_varint(&mut out, payload.len() as u64);
        out.extend_from_slice(payload);
        out
    }

    /// Domain types of the geosite format: 0 keyword, 1 regex, 2 domain, 3 full.
    fn entry(kind: u64, value: &str) -> Vec<u8> {
        let mut out = Vec::new();
        put_varint(&mut out, 1 << 3);
        put_varint(&mut out, kind);
        out.extend(bytes_field(2, value.as_bytes()));
        out
    }

    fn site(name: &str, entries: &[Vec<u8>]) -> Vec<u8> {
        let mut body = bytes_field(1, name.as_bytes());
        for entry in entries {
            body.extend(bytes_field(2, entry));
        }
        bytes_field(1, &body)
    }

    fn database() -> Vec<u8> {
        let mut google = vec![entry(2, "googlevideo.com"), entry(2, "google.com")];
        google.extend((0..20).map(|n| entry(2, &format!("google{n}.example"))));
        let huge: Vec<_> = (0..2000)
            .map(|n| entry(2, &format!("site{n}.example")))
            .chain([entry(2, "lonely.example")])
            .collect();
        [
            site("CATEGORY-MEDIA", &[entry(2, "googlevideo.com")]),
            site("GOOGLE", &google),
            site(
                "YOUTUBE",
                &[
                    entry(2, "youtube.com"),
                    entry(2, "googlevideo.com"),
                    entry(3, "youtu.be"),
                    entry(0, "tube"),
                ],
            ),
            site("ANTIFILTER", &[entry(2, "blocked.example")]),
            site("BIGLIST", &huge),
        ]
        .concat()
    }

    #[test]
    fn picks_the_smallest_service_that_lists_the_site() {
        let category = service_category(&database(), "rr1---sn-x.googlevideo.com").unwrap();
        assert_eq!(category.name, "youtube");
        assert_eq!(
            category.domains,
            ["youtube.com", "googlevideo.com", "full:youtu.be"]
        );
        assert_eq!(
            service_category(&database(), "youtu.be").unwrap().name,
            "youtube"
        );
        assert_eq!(
            service_category(&database(), "mail.google.com")
                .unwrap()
                .name,
            "google"
        );
    }

    #[test]
    fn never_picks_a_region_blocking_or_oversized_list() {
        let data = database();
        assert_eq!(service_category(&data, "blocked.example"), None);
        assert_eq!(service_category(&data, "lonely.example"), None);
        assert_eq!(service_category(&data, "www.youtu.be"), None);
        assert_eq!(service_category(&data, "notube.example"), None);
        assert_eq!(service_category(b"not a database", "youtube.com"), None);
    }

    #[test]
    fn redirects_are_followed_only_within_the_site() {
        assert!(follows_redirect("example.com", "www.example.com", 0));
        assert!(follows_redirect("www.example.com", "example.com", 2));
        assert!(!follows_redirect("example.com", "www.example.com", 3));
        assert!(!follows_redirect("example.com", "login.other.example", 0));
        assert!(!follows_redirect("a1.akamaized.net", "a2.akamaized.net", 0));
    }

    #[test]
    fn a_saved_service_rule_covers_every_domain_of_its_category() {
        let data = database();
        assert_eq!(
            category_domains(&data, "youtube").unwrap(),
            ["youtube.com", "googlevideo.com", "full:youtu.be"]
        );
        assert_eq!(category_domains(&data, "missing"), None);
        let coverage = Coverage {
            sites: vec!["example.com".into()],
            services: HashMap::from([(
                "youtube".to_owned(),
                category_domains(&data, "youtube").unwrap(),
            )]),
        };
        for host in ["rr1.googlevideo.com", "youtu.be", "www.example.com"] {
            assert!(coverage.covers(host), "{host}");
        }
        for host in ["www.youtu.be", "notyoutube.com"] {
            assert!(!coverage.covers(host), "{host}");
        }
    }

    #[test]
    fn adds_a_rule_once_and_not_after_the_user_removed_it() {
        let mut repo = Repository::default();
        let target = Target::Site("example.com".into());
        assert!(add_rule(&mut repo, &target, Path::Vpn));
        assert!(!add_rule(&mut repo, &target, Path::Vpn));
        let rule = repo.rules.iter().find(|r| r.name == "example.com").unwrap();
        assert_eq!(rule.preset_id.as_deref(), Some(PRESET));
        assert_eq!(rule.server_id, "subscription");
        assert_eq!(rule.matcher, RuleMatcher::Domain);
        assert!(rule.enabled && rule.is_domain);

        let id = rule.id.clone();
        remember_removed(&mut repo, std::slice::from_ref(&id));
        repo.rules.retain(|r| r.id != id);
        assert!(!add_rule(&mut repo, &target, Path::Vpn));

        assert!(add_rule(
            &mut repo,
            &Target::Service("bank".into()),
            Path::Direct
        ));
        let rule = repo.rules.iter().find(|r| r.name == "bank").unwrap();
        assert_eq!(rule.server_id, "direct");
        assert_eq!(rule.matcher, RuleMatcher::Geosite);
        assert!(!rule.is_domain);
    }

    #[test]
    fn removing_a_manual_rule_is_not_remembered() {
        let mut repo = Repository::default();
        repo.rules.push(Rule {
            id: "mine".into(),
            name: "example.com".into(),
            matcher: RuleMatcher::Domain,
            server_id: "direct".into(),
            enabled: true,
            preset_id: None,
            is_domain: true,
        });
        remember_removed(&mut repo, &["mine".to_owned()]);
        repo.rules.clear();
        assert!(add_rule(
            &mut repo,
            &Target::Site("example.com".into()),
            Path::Vpn
        ));
    }

    #[test]
    fn checks_each_new_site_once_on_the_path_it_took() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        assert_eq!(
            tracker.observe(route(1, "a.example.com", Some("direct")), now, &never),
            Some(Candidate {
                host: "a.example.com".into(),
                path: Path::Direct
            })
        );
        // The same host is deduplicated while a check runs.
        assert_eq!(
            tracker.observe(route(2, "a.example.com", Some("direct")), now, &never),
            None
        );
        tracker.finished("a.example.com", now, true);
        let later = now + Duration::from_secs(60);
        assert_eq!(
            tracker.observe(route(3, "a.example.com", Some("direct")), later, &never),
            None
        );
        let tomorrow = now + Duration::from_secs(24 * 3600);
        assert!(tracker
            .observe(route(4, "a.example.com", Some("direct")), tomorrow, &never)
            .is_some());
    }

    #[test]
    fn a_working_front_page_does_not_skip_a_broken_login_subdomain() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        assert!(tracker
            .observe(route(1, "www.spaceship.com", Some("direct")), now, &never)
            .is_some());
        tracker.finished("www.spaceship.com", now, true);
        assert!(tracker
            .observe(route(2, "api.spaceship.com", Some("direct")), now, &never)
            .is_some());
        assert_eq!(
            site_rule("api.spaceship.com").as_deref(),
            Some("spaceship.com")
        );
    }

    #[test]
    fn the_vpn_is_any_outbound_but_direct_block_and_dns() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        assert_eq!(
            tracker
                .observe(route(1, "one.example", Some("proxy")), now, &never)
                .map(|c| c.path),
            Some(Path::Vpn)
        );
        assert_eq!(
            tracker
                .observe(route(2, "two.example", None), now, &never)
                .map(|c| c.path),
            Some(Path::Vpn)
        );
        assert_eq!(
            tracker.observe(route(3, "three.example", Some("block")), now, &never),
            None
        );
        assert_eq!(
            tracker.observe(route(4, "four.example", Some("dns")), now, &never),
            None
        );
    }

    #[test]
    fn ignores_lumens_own_checks_other_ports_addresses_and_decided_sites() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        tracker.observe(CoreEvent::Probe { session: 9 }, now, &never);
        assert_eq!(
            tracker.observe(route(9, "probe.example", Some("proxy")), now, &never),
            None
        );
        let http = CoreEvent::Route {
            session: 10,
            host: "plain.example".into(),
            port: 80,
            outbound: Some("direct".into()),
        };
        assert_eq!(tracker.observe(http, now, &never), None);
        assert_eq!(
            tracker.observe(route(11, "203.0.113.5", Some("direct")), now, &never),
            None
        );
        let decided = |host: &str| host.ends_with("decided.example");
        assert_eq!(
            tracker.observe(
                route(12, "www.decided.example", Some("direct")),
                now,
                &decided
            ),
            None
        );
    }

    #[test]
    fn a_failure_after_a_good_check_checks_the_site_again() {
        let mut tracker = Tracker::default();
        let now = Instant::now();
        tracker.observe(route(1, "a.example.com", Some("direct")), now, &never);
        tracker.finished("a.example.com", now, true);
        // A failure right after a good check is not news.
        tracker.observe(route(2, "a.example.com", Some("direct")), now, &never);
        assert_eq!(
            tracker.observe(CoreEvent::Failed { session: 2 }, now, &never),
            None
        );
        let later = now + Duration::from_secs(600);
        tracker.observe(route(3, "a.example.com", Some("direct")), later, &never);
        assert_eq!(
            tracker.observe(CoreEvent::Failed { session: 3 }, later, &never),
            Some(Candidate {
                host: "a.example.com".into(),
                path: Path::Direct
            })
        );
    }
}
