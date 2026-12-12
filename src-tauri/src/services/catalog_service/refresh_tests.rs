use super::*;

fn reference_reconcile(
    old: &[crate::domain::node::VpnNode],
    incoming: &mut [crate::domain::node::VpnNode],
) -> (usize, usize, usize) {
    let mut claimed = std::collections::HashSet::new();
    let (mut added, mut updated) = (0, 0);
    for node in incoming {
        let same_id = old
            .iter()
            .find(|previous| previous.id == node.id && !claimed.contains(&previous.id));
        let matches: Vec<_> = old
            .iter()
            .filter(|previous| {
                !claimed.contains(&previous.id)
                    && previous.address == node.address
                    && previous.port == node.port
                    && previous.protocol == node.protocol
                    && previous.name == node.name
            })
            .collect();
        let previous = same_id.or_else(|| (matches.len() == 1).then(|| matches[0]));
        if let Some(previous) = previous {
            node.id = previous.id.clone();
            updated += usize::from(previous != node);
            claimed.insert(previous.id.clone());
        } else {
            added += 1;
        }
    }
    (added, updated, old.len().saturating_sub(claimed.len()))
}

#[test]
fn indexed_refresh_matches_previous_algorithm_on_collisions_and_reordering() {
    let old: Vec<_> = (0..12)
        .map(|i| {
            crate::subscription::uri::parse(
                &format!(
                    "trojan://password-{i}@host-{}.example:443#Server-{}",
                    i / 3,
                    i / 3
                ),
                "sub",
            )
            .unwrap()
        })
        .collect();
    for duplicate_ids in [false, true] {
        let mut old = old.clone();
        if duplicate_ids {
            old[1].id = old[0].id.clone();
        }
        for rotation in 0..old.len() {
            let mut incoming = old.clone();
            incoming.rotate_left(rotation);
            incoming.truncate(9);
            for (i, node) in incoming.iter_mut().enumerate() {
                if i % 2 == 0 {
                    node.credential = "rotated-password".into();
                    node.identify().unwrap();
                }
            }
            incoming.push(old[0].clone());
            incoming
                .push(crate::subscription::uri::parse("socks5://new.example:1080", "sub").unwrap());
            let mut expected = incoming.clone();
            let counts = reference_reconcile(&old, &mut expected);
            let change = reconcile_nodes(&old, &mut incoming, "sub");
            assert!(incoming == expected);
            assert_eq!((change.added, change.updated, change.removed), counts);
        }
    }
}

#[test]
#[ignore = "Performance diagnostic; compares a 4096-server refresh with the previous algorithm"]
fn indexed_refresh_benchmark() {
    let template = crate::subscription::uri::parse("socks5://example.org:1080", "sub").unwrap();
    let old: Vec<_> = (0..4096)
        .map(|i| {
            let mut node = template.clone();
            node.id = i.to_string();
            node.address = format!("server-{i}.example");
            node
        })
        .collect();
    let mut incoming = old.clone();
    incoming.reverse();
    let mut expected = incoming.clone();
    let before = std::time::Instant::now();
    let counts = reference_reconcile(&old, &mut expected);
    let baseline = before.elapsed();
    let before = std::time::Instant::now();
    let change = reconcile_nodes(&old, &mut incoming, "sub");
    let optimized = before.elapsed();
    assert!(incoming == expected);
    assert_eq!((change.added, change.updated, change.removed), counts);
    println!("4096-server refresh: previous={baseline:?}, indexed={optimized:?}");
}
#[test]
fn credential_rotation_preserves_selection_and_reports_change() {
    let old =
        crate::subscription::uri::parse("trojan://old-password@example.org:443#Server", "sub")
            .unwrap();
    let new =
        crate::subscription::uri::parse("trojan://new-password@example.org:443#Server", "sub")
            .unwrap();
    let mut incoming = vec![new];
    let change = reconcile_nodes(std::slice::from_ref(&old), &mut incoming, "sub");
    assert_eq!(incoming[0].id, old.id);
    assert_eq!((change.added, change.updated, change.removed), (0, 1, 0));
    let change = reconcile_nodes(&incoming.clone(), &mut incoming, "sub");
    assert_eq!((change.added, change.updated, change.removed), (0, 0, 0));
}
