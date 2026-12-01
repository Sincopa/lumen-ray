//! Routing decisions the core prints at the `info` log level. Automatic routing
//! (`services::auto_routing`) reads them to learn which sites the computer
//! opens and which path each one takes. Lines are parsed in memory only:
//! nothing here is logged or saved. In TUN mode on Windows the core runs in the
//! elevated tunnel helper, which passes the parsed events to Lumen as `encode`d
//! records over its log pipe.

/// One routing fact from a core output line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreEvent {
    /// A session entered through a SOCKS inbound: Lumen's own checks (`probe`),
    /// not traffic of the computer.
    Probe { session: u64 },
    /// The router chose where a session goes. `outbound` is `None` when no rule
    /// matched and the first outbound (the VPN) took it.
    Route {
        session: u64,
        host: String,
        port: u16,
        outbound: Option<String>,
    },
    /// The outbound could not carry a session.
    Failed { session: u64 },
}

/// The event in one core output line: `<date> <time> [Info] [<session>] <rest>`.
pub fn parse(line: &[u8]) -> Option<CoreEvent> {
    let line = std::str::from_utf8(line).ok()?.trim_end();
    let start = line.find("[Info] [").map(|at| at + 8)?;
    let (session, rest) = line[start..].split_once("] ")?;
    let session = session.parse().ok()?;
    if rest.starts_with("proxy/socks:") {
        return Some(CoreEvent::Probe { session });
    }
    if let Some(detour) = rest.strip_prefix("app/dispatcher: taking detour [") {
        let (outbound, target) = detour.split_once("] for [")?;
        let (host, port) = destination(target.strip_suffix(']')?)?;
        return Some(CoreEvent::Route {
            session,
            host,
            port,
            outbound: Some(outbound.to_owned()),
        });
    }
    if let Some(target) = rest.strip_prefix("app/dispatcher: default route for ") {
        let (host, port) = destination(target)?;
        return Some(CoreEvent::Route {
            session,
            host,
            port,
            outbound: None,
        });
    }
    (rest.starts_with("app/proxyman/outbound:")
        && rest.contains("failed to process outbound traffic"))
    .then_some(CoreEvent::Failed { session })
}

/// One event as a line of the tunnel helper's log pipe. In TUN mode the core
/// runs in the elevated helper, while automatic routing runs in Lumen:
/// `P <session>`, `F <session>`, `R <session> <port> <outbound or -> <host>`.
/// Only Windows runs the core in a helper.
#[cfg(any(windows, test))]
pub fn encode(event: &CoreEvent) -> Option<String> {
    let token = |value: &str| {
        !value.is_empty()
            && value.len() <= MAX_TOKEN
            && !value.chars().any(|c| c.is_whitespace() || c.is_control())
    };
    Some(match event {
        CoreEvent::Probe { session } => format!("P {session}"),
        CoreEvent::Failed { session } => format!("F {session}"),
        CoreEvent::Route {
            session,
            host,
            port,
            outbound,
        } => {
            let outbound = match outbound.as_deref() {
                Some(NO_OUTBOUND) => return None,
                Some(tag) => tag,
                None => NO_OUTBOUND,
            };
            if !token(host) || !token(outbound) {
                return None;
            }
            format!("R {session} {port} {outbound} {host}")
        }
    })
}

/// The event `encode` wrote, or `None` for anything else.
#[cfg(any(windows, test))]
pub fn decode(record: &str) -> Option<CoreEvent> {
    let mut fields = record.split(' ');
    let kind = fields.next()?;
    let session = fields.next()?.parse().ok()?;
    let event = match kind {
        "P" => CoreEvent::Probe { session },
        "F" => CoreEvent::Failed { session },
        "R" => {
            let port = fields.next()?.parse().ok()?;
            let outbound = fields.next()?;
            let host = fields.next()?;
            if host.is_empty() || outbound.is_empty() || host.len() > MAX_TOKEN {
                return None;
            }
            CoreEvent::Route {
                session,
                host: host.to_owned(),
                port,
                outbound: (outbound != NO_OUTBOUND).then(|| outbound.to_owned()),
            }
        }
        _ => return None,
    };
    fields.next().is_none().then_some(event)
}

/// `Route::outbound` of a default route in an encoded event.
#[cfg(any(windows, test))]
const NO_OUTBOUND: &str = "-";
/// Longest host name or outbound tag an encoded event carries.
#[cfg(any(windows, test))]
const MAX_TOKEN: usize = 253;

/// Host and port of `tcp:example.com:443`, `udp:[2001:db8::1]:443`.
fn destination(target: &str) -> Option<(String, u16)> {
    let address = target
        .strip_prefix("tcp:")
        .or_else(|| target.strip_prefix("udp:"))?;
    let (host, port) = address.rsplit_once(':')?;
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host)
        .trim_end_matches('.');
    if host.is_empty() {
        return None;
    }
    Some((host.to_ascii_lowercase(), port.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::{decode, encode, parse, CoreEvent};

    #[test]
    fn reads_the_chosen_outbound_and_the_sniffed_domain() {
        let line = b"2026/12/01 22:39:54.723873 [Info] [3958559240] app/dispatcher: taking detour [direct] for [tcp:Example.COM:443]";
        assert_eq!(
            parse(line),
            Some(CoreEvent::Route {
                session: 3958559240,
                host: "example.com".into(),
                port: 443,
                outbound: Some("direct".into()),
            })
        );
    }

    #[test]
    fn reads_the_default_route_as_the_first_outbound() {
        let line = b"2026/12/01 22:39:55.024112 [Info] [1922480615] app/dispatcher: default route for udp:foo.test:443";
        assert_eq!(
            parse(line),
            Some(CoreEvent::Route {
                session: 1922480615,
                host: "foo.test".into(),
                port: 443,
                outbound: None,
            })
        );
    }

    #[test]
    fn marks_sessions_of_lumens_own_socks_inbound() {
        let line = b"2026/12/01 22:39:54.717159 [Info] [3958559240] proxy/socks: TCP Connect request to tcp:8.6.112.5:443";
        assert_eq!(
            parse(line),
            Some(CoreEvent::Probe {
                session: 3958559240
            })
        );
    }

    #[test]
    fn reads_an_outbound_failure() {
        let line = b"2026/12/01 22:39:56.060687 [Info] [1922480615] app/proxyman/outbound: app/proxyman/outbound: failed to process outbound traffic > proxy/freedom: failed to open connection to tcp:foo.test:443 > common/retry: all retry attempts failed";
        assert_eq!(
            parse(line),
            Some(CoreEvent::Failed {
                session: 1922480615
            })
        );
    }

    #[test]
    fn keeps_an_ipv6_destination_without_brackets() {
        let line = b"2026/12/01 22:39:54.723873 [Info] [7] app/dispatcher: taking detour [proxy] for [tcp:[2001:db8::1]:443]";
        assert_eq!(
            parse(line),
            Some(CoreEvent::Route {
                session: 7,
                host: "2001:db8::1".into(),
                port: 443,
                outbound: Some("proxy".into()),
            })
        );
    }

    #[test]
    fn events_cross_the_tunnel_helper_pipe_unchanged() {
        for event in [
            CoreEvent::Probe {
                session: 3958559240,
            },
            CoreEvent::Failed { session: 7 },
            CoreEvent::Route {
                session: 1,
                host: "mail.proton.me".into(),
                port: 443,
                outbound: Some("direct".into()),
            },
            CoreEvent::Route {
                session: 2,
                host: "2001:db8::1".into(),
                port: 443,
                outbound: None,
            },
        ] {
            let record = encode(&event).unwrap();
            assert!(!record.chars().any(char::is_control), "{record:?}");
            assert_eq!(decode(&record), Some(event));
        }
    }

    #[test]
    fn a_record_that_is_not_an_event_is_dropped() {
        let route = |host: &str, outbound: Option<&str>| CoreEvent::Route {
            session: 1,
            host: host.into(),
            port: 443,
            outbound: outbound.map(str::to_owned),
        };
        assert_eq!(encode(&route("bad host.example", Some("direct"))), None);
        assert_eq!(encode(&route("", Some("direct"))), None);
        assert_eq!(encode(&route("a.example", Some("two words"))), None);
        assert_eq!(encode(&route("a.example", Some("-"))), None);
        for record in [
            "",
            "X 1",
            "P",
            "P x",
            "P 1 2",
            "R 1 443 direct",
            "R 1 http direct a.example",
            "R 1 443 direct a.example extra",
            "R 1 443 direct ",
        ] {
            assert_eq!(decode(record), None, "{record:?}");
        }
    }

    #[test]
    fn ignores_other_lines() {
        for line in [
            &b"2026/12/01 22:39:54.723873 from tcp:127.0.0.1:56894 accepted tcp:8.6.112.5:443 [tun -> direct]"[..],
            b"2026/12/01 22:39:54.717682 [Info] [3958559240] app/dispatcher: sniffed domain: example.com",
            b"2026/12/01 22:39:53.358053 [Warning] core: Xray 26.9.9 started",
            b"[Info] [x] app/dispatcher: taking detour [direct] for [tcp:example.com:443]",
            b"[Info] [1] app/dispatcher: taking detour [direct] for [tcp:example.com:http]",
            b"\xff\xfe",
        ] {
            assert_eq!(parse(line), None);
        }
    }
}
