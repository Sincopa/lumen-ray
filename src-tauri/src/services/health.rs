use crate::domain::errors::{BackendError, Result};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expect {
    Ip,
    Empty204,
    HttpsOk,
}

const ENDPOINTS: [(&str, Expect); 6] = [
    ("https://api.ipify.org", Expect::Ip),
    ("https://icanhazip.com", Expect::Ip),
    ("https://cp.cloudflare.com/generate_204", Expect::Empty204),
    ("http://cp.cloudflare.com/generate_204", Expect::Empty204),
    ("https://www.google.com/generate_204", Expect::Empty204),
    ("http://www.google.com/generate_204", Expect::Empty204),
];

fn custom_endpoint(ping_url: Option<&str>) -> Option<(String, Expect)> {
    let url = ping_url?.trim();
    if url.is_empty() || ENDPOINTS.iter().any(|(endpoint, _)| *endpoint == url) {
        return None;
    }
    let parsed = url::Url::parse(url).ok()?;
    parsed.host_str()?;
    let expect = if url.ends_with("/generate_204") && matches!(parsed.scheme(), "http" | "https") {
        Expect::Empty204
    } else if parsed.scheme() == "https" {
        Expect::HttpsOk
    } else {
        return None;
    };
    Some((url.to_owned(), expect))
}

fn accepted(status: u16, body: &str, expect: Expect) -> bool {
    match expect {
        Expect::Empty204 => status == 204 && body.trim().is_empty(),
        Expect::Ip => status == 200 && body.trim().parse::<std::net::IpAddr>().is_ok(),
        Expect::HttpsOk => (200..=299).contains(&status),
    }
}

pub async fn check_client(client: &reqwest::Client, ping_url: Option<&str>) -> Result<Option<String>> {
    check(client, true, ping_url).await
}

pub async fn resolve_ip(proxy_port: u16) -> Result<String> {
    check(&client(Some(proxy_port))?, false, None)
        .await?
        .ok_or_else(|| BackendError::new("IP_UNAVAILABLE", "Public address is unavailable"))
}

async fn check(
    client: &reqwest::Client,
    allow_empty: bool,
    ping_url: Option<&str>,
) -> Result<Option<String>> {
    let mut targets: Vec<(String, Expect)> = ENDPOINTS
        .iter()
        .filter(|(_, expect)| allow_empty || *expect == Expect::Ip)
        .map(|(endpoint, expect)| ((*endpoint).to_owned(), *expect))
        .collect();
    if allow_empty {
        if let Some(custom) = custom_endpoint(ping_url) {
            targets.push(custom);
        }
    }
    let mut requests = tokio::task::JoinSet::new();
    for (endpoint, expect) in targets {
        let client = client.clone();
        requests.spawn(async move {
            let response = client.get(&endpoint).send().await.ok()?;
            let status = response.status().as_u16();
            if expect == Expect::HttpsOk {
                return accepted(status, "", expect).then_some(None);
            }
            if response.content_length().is_some_and(|len| len > 256) {
                return None;
            }
            let mut response = response;
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await.ok()? {
                if body.len() + chunk.len() > 256 {
                    return None;
                }
                body.extend_from_slice(&chunk);
            }
            let body = std::str::from_utf8(&body).ok()?.trim();
            accepted(status, body, expect).then(|| {
                body.parse::<std::net::IpAddr>()
                    .ok()
                    .map(|ip| ip.to_string())
            })
        });
    }
    while let Some(result) = requests.join_next().await {
        if let Ok(Some(ip)) = result {
            requests.abort_all();
            return Ok(ip);
        }
    }
    Err(BackendError::new(
        "SERVER_UNREACHABLE",
        "Internet connectivity could not be verified",
    ))
}

pub fn client(proxy_port: Option<u16>) -> Result<reqwest::Client> {
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(8));
    if let Some(port) = proxy_port {
        builder =
            builder.proxy(crate::xray::probe::proxy(port).map_err(|_| BackendError::invalid())?);
    }
    builder.build().map_err(|_| {
        BackendError::new("NETWORK_ERROR", "Could not initialize network verification")
    })
}

fn requires_system_tun_check(tun: bool) -> bool {
    tun && !cfg!(target_os = "android")
}

fn requires_verify_system_check(tun: bool, rules_mode: bool) -> bool {
    requires_system_tun_check(tun) && !rules_mode
}

pub async fn verify(
    proxy_port: u16,
    tun: bool,
    rules_mode: bool,
    ping_url: Option<&str>,
) -> Result<Option<String>> {
    let proxy = client(Some(proxy_port))?;
    #[cfg(windows)]
    if tun {
        crate::platform::network::verify_tunnel_routes()?;
    }
    if !requires_verify_system_check(tun, rules_mode) {
        let ip = check_client(&proxy, ping_url).await?;
        #[cfg(windows)]
        if tun {
            crate::platform::network::verify_tunnel_routes()?;
        }
        return Ok(ip);
    }
    let system = client(None)?;
    let system_check = async {
        match check_client(&system, ping_url).await {
            Ok(ip) => Ok(ip),
            Err(_) => Err(system_path_error(&system).await),
        }
    };
    let ip = required_paths(check_client(&proxy, ping_url), system_check).await?;
    #[cfg(windows)]
    crate::platform::network::verify_tunnel_routes()?;
    Ok(ip)
}

async fn required_paths(
    proxy: impl std::future::Future<Output = Result<Option<String>>>,
    system: impl std::future::Future<Output = Result<Option<String>>>,
) -> Result<Option<String>> {
    let (ip, _) = tokio::try_join!(proxy, system)?;
    Ok(ip)
}

async fn system_path_error(system: &reqwest::Client) -> BackendError {
    let by_address = system.get("http://1.1.1.1/cdn-cgi/trace").send();
    let lookup = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::lookup_host("cp.cloudflare.com:80"),
    );
    let (by_address, lookup) = tokio::join!(by_address, lookup);
    let resolved =
        lookup.is_ok_and(|result| result.is_ok_and(|mut addresses| addresses.next().is_some()));
    let error = system_path_failure(by_address.is_ok(), resolved);
    log::warn!("TUN system path check failed: {}", error.message);
    error
}

fn system_path_failure(traffic_ok: bool, dns_ok: bool) -> BackendError {
    match (traffic_ok, dns_ok) {
        (false, _) => BackendError::new(
            "TUN_TRAFFIC_BLOCKED",
            "Connections through LumenTun do not leave the computer",
        ),
        (true, false) => BackendError::new(
            "TUN_DNS_FAILED",
            "Connections through LumenTun work, but Windows name resolution does not",
        ),
        (true, true) => BackendError::new(
            "TUN_NETWORK_UNREACHABLE",
            "Connections and name resolution work, but HTTPS checks through LumenTun fail",
        ),
    }
}

pub struct PathProbe {
    pub routes: Result<()>,
    pub proxy: Result<Option<String>>,
    pub system: Result<Option<String>>,
}

pub async fn probe(proxy_port: u16, tun: bool, ping_url: Option<&str>) -> PathProbe {
    #[cfg(windows)]
    let routes_before = if tun {
        crate::platform::network::verify_tunnel_routes()
    } else {
        Ok(())
    };
    #[cfg(not(windows))]
    let routes_before: Result<()> = Ok(());
    let proxy = async {
        match client(Some(proxy_port)) {
            Ok(proxy) => check_client(&proxy, ping_url).await,
            Err(error) => Err(error),
        }
    };
    let system = async {
        if !requires_system_tun_check(tun) {
            return Ok(None);
        }
        match client(None) {
            Ok(system) => check_client(&system, ping_url).await,
            Err(error) => Err(error),
        }
    };
    let (proxy, system) = tokio::join!(proxy, system);
    #[cfg(windows)]
    let routes = routes_before.and_then(|()| {
        if tun {
            crate::platform::network::verify_tunnel_routes()
        } else {
            Ok(())
        }
    });
    #[cfg(not(windows))]
    let routes = routes_before;
    PathProbe {
        routes,
        proxy,
        system,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Healthy,
    Routes,
    Upstream,
    Broken,
}

pub fn classify(routes_ok: bool, proxy_ok: bool, system_ok: bool, rules_mode: bool) -> Verdict {
    if !routes_ok {
        Verdict::Routes
    } else if proxy_ok && (system_ok || rules_mode) {
        Verdict::Healthy
    } else if rules_mode && system_ok {
        Verdict::Upstream
    } else {
        Verdict::Broken
    }
}

pub fn retryable(code: &str) -> bool {
    matches!(
        code,
        "SERVER_UNREACHABLE"
            | "TUN_NETWORK_UNREACHABLE"
            | "TUN_TRAFFIC_BLOCKED"
            | "TUN_DNS_FAILED"
            | "CORE_CRASHED"
            | "CORE_START_FAILED"
            | "TUN_ADAPTER_TIMEOUT"
            | "DNS_UNAVAILABLE"
            | "NETWORK_CHANGED"
    )
}

pub fn allow_recovery(
    attempts: &mut std::collections::VecDeque<std::time::Instant>,
    now: std::time::Instant,
) -> bool {
    while attempts
        .front()
        .is_some_and(|at| now.duration_since(*at) > Duration::from_secs(600))
    {
        attempts.pop_front();
    }
    if attempts.len() >= 5 {
        return false;
    }
    attempts.push_back(now);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn required_paths_fail_fast_without_waiting_for_a_stalled_check() {
        let proxy = async { Err(BackendError::new("SERVER_UNREACHABLE", "fixture")) };
        let system = std::future::pending();
        let error = tokio::time::timeout(Duration::from_secs(1), required_paths(proxy, system))
            .await
            .unwrap()
            .unwrap_err();
        assert_eq!(error.code, "SERVER_UNREACHABLE");
    }

    #[tokio::test]
    async fn required_paths_still_require_the_system_path_after_proxy_success() {
        let proxy = async { Ok(Some("192.0.2.1".into())) };
        let system = async { Err(BackendError::new("TUN_TRAFFIC_BLOCKED", "fixture")) };
        assert_eq!(
            required_paths(proxy, system).await.unwrap_err().code,
            "TUN_TRAFFIC_BLOCKED"
        );
    }
    #[test]
    fn system_path_failure_names_the_failed_stage() {
        assert_eq!(system_path_failure(false, true).code, "TUN_TRAFFIC_BLOCKED");
        assert_eq!(
            system_path_failure(false, false).code,
            "TUN_TRAFFIC_BLOCKED"
        );
        assert_eq!(system_path_failure(true, false).code, "TUN_DNS_FAILED");
        assert_eq!(
            system_path_failure(true, true).code,
            "TUN_NETWORK_UNREACHABLE"
        );
        for code in ["TUN_TRAFFIC_BLOCKED", "TUN_DNS_FAILED"] {
            assert!(retryable(code));
        }
    }
    #[test]
    fn rapid_success_then_crash_still_exhausts_recovery_budget() {
        let now = std::time::Instant::now();
        let mut attempts = Default::default();
        for _ in 0..5 {
            assert!(allow_recovery(&mut attempts, now));
        }
        assert!(!allow_recovery(
            &mut attempts,
            now + Duration::from_secs(60)
        ));
        assert!(allow_recovery(
            &mut attempts,
            now + Duration::from_secs(601)
        ));
    }
    #[test]
    fn rejects_captive_portals_redirects_and_malformed_ip() {
        assert!(!accepted(200, "<html>login</html>", Expect::Ip));
        assert!(!accepted(302, "", Expect::Empty204));
        assert!(!accepted(200, "", Expect::Empty204));
        assert!(accepted(204, "", Expect::Empty204));
        assert!(accepted(200, "2001:db8::1\n", Expect::Ip));
        assert!(accepted(200, "192.0.2.1", Expect::Ip));
        assert!(accepted(200, "", Expect::HttpsOk));
        assert!(!accepted(302, "", Expect::HttpsOk));
        assert!(!accepted(403, "", Expect::HttpsOk));
    }
    #[test]
    fn custom_endpoint_accepts_204_and_https_and_skips_duplicates_or_plain_http_pages() {
        assert_eq!(
            custom_endpoint(Some("http://www.google.com/generate_204")),
            None
        );
        assert_eq!(
            custom_endpoint(Some("http://example.org/generate_204")),
            Some(("http://example.org/generate_204".into(), Expect::Empty204))
        );
        assert_eq!(
            custom_endpoint(Some("https://example.org/health")),
            Some(("https://example.org/health".into(), Expect::HttpsOk))
        );
        assert_eq!(custom_endpoint(Some("http://example.org/health")), None);
        assert_eq!(custom_endpoint(Some("")), None);
        assert_eq!(custom_endpoint(None), None);
    }
    #[test]
    fn only_a_broken_path_counts_toward_releasing_the_tunnel() {
        assert_eq!(classify(true, true, true, true), Verdict::Healthy);
        assert_eq!(classify(true, true, true, false), Verdict::Healthy);
        assert_eq!(classify(true, false, true, true), Verdict::Upstream);
        assert_eq!(classify(true, false, true, false), Verdict::Broken);
        assert_eq!(classify(true, true, false, true), Verdict::Healthy);
        assert_eq!(classify(true, true, false, false), Verdict::Broken);
        assert_eq!(classify(true, false, false, true), Verdict::Broken);
        assert_eq!(classify(false, true, true, true), Verdict::Routes);
    }
    #[test]
    fn permanent_errors_and_permission_refusal_do_not_retry() {
        for code in [
            "PERMISSION_DENIED",
            "INVALID_CONFIG",
            "ROUTING_CONFLICT",
            "CANCELLED",
            "STORAGE_FAILED",
        ] {
            assert!(!retryable(code));
        }
        assert!(retryable("SERVER_UNREACHABLE"));
    }
    #[test]
    fn android_and_rules_mode_skip_system_tun_verify() {
        assert!(!requires_system_tun_check(false));
        assert_eq!(
            requires_system_tun_check(true),
            !cfg!(target_os = "android")
        );
        assert!(!requires_verify_system_check(true, true));
        assert_eq!(
            requires_verify_system_check(true, false),
            !cfg!(target_os = "android")
        );
    }
}
