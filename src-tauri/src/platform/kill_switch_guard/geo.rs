use super::*;

fn in_v4_subnet(ip: Ipv4Addr, (net, prefix): (Ipv4Addr, u8)) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix))
    };
    (u32::from(ip) & mask) == (u32::from(net) & mask)
}

pub fn tunnel_ipv4() -> Option<Ipv4Addr> {
    let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
    let mut size: u32 = 16 * 1024;
    let mut buffer = vec![0u8; size as usize];
    for _ in 0..3 {
        let status = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                flags,
                std::ptr::null_mut(),
                buffer.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH,
                &mut size,
            )
        };
        if status == ERROR_BUFFER_OVERFLOW {
            buffer.resize(size as usize, 0);
            continue;
        }
        if status != NO_ERROR {
            return None;
        }
        let mut current = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !current.is_null() {
            let adapter = unsafe { &*current };
            if adapter.OperStatus == IfOperStatusUp {
                let mut unicast = adapter.FirstUnicastAddress;
                while !unicast.is_null() {
                    let addr = unsafe { &*unicast };
                    if !addr.Address.lpSockaddr.is_null() {
                        let sa = unsafe { &*addr.Address.lpSockaddr };
                        if sa.sa_family == AF_INET {
                            let sin = unsafe { &*(addr.Address.lpSockaddr as *const SOCKADDR_IN) };
                            let ip =
                                Ipv4Addr::from(u32::from_be(unsafe { sin.sin_addr.S_un.S_addr }));
                            if in_v4_subnet(ip, TUNNEL_V4) {
                                return Some(ip);
                            }
                        }
                    }
                    unicast = addr.Next;
                }
            }
            current = adapter.Next;
        }
        return None;
    }
    None
}

pub fn parse_cloudflare_trace(body: &str) -> Option<String> {
    for line in body.lines() {
        if let Some(value) = line.strip_prefix("loc=") {
            let code = value.trim().to_ascii_uppercase();
            if code.len() == 2 && code.bytes().all(|b| b.is_ascii_alphabetic()) {
                return Some(code);
            }
        }
    }
    None
}

/// Bind the country check to the tunnel so a direct connection cannot supply the verdict.
pub(super) fn build_tunnel_client(local_ip: Ipv4Addr) -> Option<reqwest::Client> {
    reqwest::Client::builder()
        .local_address(IpAddr::V4(local_ip))
        .timeout(GEO_TIMEOUT)
        .pool_max_idle_per_host(0)
        .no_proxy()
        .build()
        .ok()
}

pub(super) async fn fetch_exit_country(client: &reqwest::Client) -> Option<String> {
    let response = client.get(CLOUDFLARE_TRACE_URL).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.text().await.ok()?;
    parse_cloudflare_trace(&body)
}

/// A missing first country sample yields `Checking`. Once the sample is
/// stale, a previous allow decision can no longer authorize traffic.
pub(super) fn evaluate_verdict(
    active: bool,
    tunnel_up: bool,
    geo_check: bool,
    blocked_countries: &[String],
    country: Option<&str>,
    geo_stale: bool,
) -> Verdict {
    if !active {
        return Verdict::Off;
    }
    if !tunnel_up {
        return Verdict::Blocked;
    }
    if !geo_check {
        return Verdict::Allowed;
    }
    if geo_stale {
        return Verdict::Blocked;
    }
    match country {
        Some(code) => {
            if blocked_countries
                .iter()
                .any(|blocked| blocked.eq_ignore_ascii_case(code))
            {
                Verdict::Blocked
            } else {
                Verdict::Allowed
            }
        }
        None => Verdict::Checking,
    }
}
