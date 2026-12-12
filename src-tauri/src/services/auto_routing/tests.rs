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
