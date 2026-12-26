use super::*;

#[test]
fn candidates_keep_document_order_across_partial_settlements() {
    use crate::{Statement, market::Market};
    let mut market = Market::default();
    market.add(0, &Statement { gives: vec!["x", "y"], ..Default::default() });
    let other = market.number("other");
    let reach = market.reach_of(&[0]);
    let mut d = Demand::default();
    for i in 0..512 {
        d.add(i, "ann", &[], if matches!(i, 2 | 7 | 23) { &[0, 1] } else { std::slice::from_ref(&other) });
    }
    d.settle((0..512).filter(|&i| i != 11).map(|i| (i, Outcome::Solved(vec![i as u32]), 3)));
    d.add(512, "bob", &[], &[0]);
    assert_eq!(d.open(None, |_| 0), [11, 512]);
    assert_eq!(d.candidates(&reach).unwrap(), [2, 7, 11, 23, 512]);
    d.change(7, RETRACTED, "ann");
    d.change(0, ADDED, "ann");
    assert_eq!(d.open(Some(&reach), |_| 4), [7, 11, 512]);
    assert_eq!(d.open(Some(&reach), |_| 3), [2, 7, 11, 23, 512]);
    d.settle([(11, Outcome::Lacks([other].into_iter().collect()), 0), (512, Outcome::TooDear(vec![0]), 0)]);
    assert!(d.open(None, |_| 0).is_empty());
    assert!(d.lacks(11, &[other]) && d.is_too_dear(512));
    d.change(0, JUDGED, "ann");
    assert_eq!(d.open(Some(&reach), |_| 0), [2, 7, 23]);
    for _ in 0..6 {
        d.settle((0..511).map(|i| (i, Outcome::Solved(vec![1, 2, 3]), 3)));
        assert!(d.buys(10).eq([1, 2, 3]));
        assert!(d.buys(512).eq([0]));
    }
    assert!(d.plans.len() < 4 * 511 * 3);
}

#[test]
fn owner_chains_match_reverse_scans_across_block_edges() {
    const BLOCK: usize = 4096;
    let mut demand = Demand::default();
    assert_eq!(demand.of("ann").next(), None);
    let other = "bob";
    let mut expected = Vec::new();
    for i in 0..=2 * BLOCK {
        let who = if i % BLOCK < 2 || i % BLOCK == BLOCK - 1 { "ann" } else { other };
        demand.add(i as u32, who, &[], &[]);
        if who == "ann" {
            expected.push(i);
            assert!(demand.of("ann").eq(expected.iter().copied().rev()));
        }
    }
    assert_eq!(demand.of(other).count(), demand.len() - expected.len());
    assert_eq!(demand.of("missing").next(), None);
}

#[test]
fn shared_lists_keep_exact_ranges_and_distinct_owners() {
    use crate::{Statement, market::Market};
    let mut market = Market::default();
    market.add(0, &Statement { gives: vec!["x", "y"], ..Default::default() });
    for i in 2..258 {
        assert_eq!(market.number(&format!("g{i}")), i);
    }
    let reach = market.reach_of(&[0]);
    let mut d = Demand::default();
    let wide: Vec<u32> = (2..258).collect();
    for i in 0..8192 {
        d.add(i, "pool", &[], &wide);
    }
    assert_eq!((d.things.len(), d.requests.len()), (514, 0));
    assert_eq!(d.wanted[2].mask, 1);
    assert!(d.same_list(4096, &[], &wide));
    for i in 0..5 {
        d.add(8200 + i, if i % 2 == 0 { "ann" } else { "bob" }, &[2], &[0, 1]);
    }
    d.add(8300, "ann", &[2, 0], &[1]);
    d.add(8301, "bob", &[], &[]);
    d.add(8302, "bob", &[], &[1, 0]);
    assert!(d.need(8191).1.eq(wide));
    assert!(d.same_list(8195, &[2][..], &[0, 1][..]));
    assert!(d.same_list(8197, &[2, 0][..], &[1][..]));
    assert!(d.same_list(8198, &[][..], &[][..]));
    assert!(d.need(8199).1.eq([1, 0]));
    d.settle((0..8200).map(|i| (i, Outcome::Solved(vec![i as u32]), 3)));
    assert_eq!(d.candidates(&reach).unwrap(), [8192, 8193, 8194, 8195, 8196, 8197, 8199]);
    d.change(0, JUDGED, "ann");
    assert_eq!(d.open(Some(&reach), |_| 0), [8192, 8194, 8196, 8197]);
    for i in 0..1000 {
        d.add(8400 + i, "bob", &[], &[1, 0]);
    }
    assert!(d.candidates(&reach).is_none());
}

#[test]
fn posting_windows_expand_only_matching_runs() {
    use crate::{Statement, market::Market};
    let mut m = Market::default();
    m.add(0, &Statement { gives: vec!["rare"], ..Default::default() });
    let common = m.number("common");
    let reach = m.reach_of(&[0]);
    let mut d = Demand::default();
    let hits = [1, 2, 3, 31, 32, 33, 34, 35, 64, 65, 97, 4095, 4096, 4126, 4127, 8191];
    for i in 0..8192 {
        let has = if matches!(i, 2 | 33 | 34 | 4096) { &[][..] } else { &[common][..] };
        let wants = if hits.contains(&i) { &[common, 0][..] } else { &[common][..] };
        d.add(i as u32, "agent", has, wants);
    }
    d.settle((0..d.len()).map(|i| (i, Outcome::Solved(vec![0]), 3)));
    assert_eq!(d.candidates(&reach).unwrap(), hits);
    d.change(0, ADDED, "seller");
    assert_eq!(d.open(Some(&reach), |_| 2), hits);
    let mut wide = Demand::default();
    for i in 0..4096 {
        wide.add(i, "agent", &[i], &[0, 1, 2, 3]);
    }
    assert_eq!(wide.requests.len(), (4096 / 32 - 1) * 4 * 2);
}

#[test]
fn demand_ids_round_trip_width_changes_and_splits() {
    let mut d = Demand::default();
    let mut rows = Vec::new();
    for (max, width) in [(255, 1), (256, 2), (65535, 2), (65536, 4), (0, 1), (u32::MAX, 4)] {
        for len in 1..=9 {
            let mut ids = vec![0; len];
            ids[0] = max;
            for split in 1..=len {
                let (has, wants) = ids.split_at(split);
                let start = d.things.len();
                d.add(d.len() as u32, "ann", has, wants);
                assert_eq!(d.things.len() - start, (1 + width * len).next_multiple_of(2));
                let stored = d.things.len();
                d.add(d.len() as u32, "bob", has, wants);
                assert_eq!(d.things.len(), stored);
                rows.push((has.to_vec(), wants.to_vec()));
            }
        }
    }
    d.add(d.len() as u32, "ann", &[], &[65536, 65535, 256, 255, 0]);
    d.add(d.len() as u32, "bob", &[], &[]);
    for (i, (has, wants)) in rows.iter().enumerate() {
        for at in [2 * i, 2 * i + 1] {
            let (a, b) = d.need(at);
            assert!(a.eq(has.iter().copied()));
            assert!(b.eq(wants.iter().copied()));
        }
    }
    assert!(d.need(d.len() - 2).1.eq([65536, 65535, 256, 255, 0]));
    assert!(d.same_list(d.len() - 1, &[], &[]));
}

#[test]
fn demand_counts_cross_the_dense_index_boundary() {
    let mut d = Demand::default();
    d.add(0, "costarring", &[], &[4095, 4096, 4096, 10000]);
    d.add(1, "liquid", &[], &[10000, 4095]);
    d.add(2, "costarring", &[], &[4095, 4096]);
    d.settle([
        (0, Outcome::Lacks([4095, 4096, 4096, 10000].into_iter().collect()), 0),
        (1, Outcome::Lacks([10000, 4095].into_iter().collect()), 0),
        (2, Outcome::Lacks([4095, 4096].into_iter().collect()), 0),
    ]);
    assert!(d.of("costarring").eq([2, 0]));
    assert!(d.of("liquid").eq([1]));
    let mut all = d.people(|_| true).0;
    all.sort_unstable();
    assert_eq!(all, [(4095, 2), (4096, 1), (10000, 2)]);
    let mut kept = d.people(|i| i != 0).0;
    kept.sort_unstable();
    assert_eq!(kept, [(4095, 2), (4096, 1), (10000, 1)]);
}

#[test]
fn owner_survives_plan_changes() {
    for id in [0, 1, 65536, u32::MAX / TAGS] {
        let mut n = Need { owner_and_outcome: id * TAGS, previous: END, ..Need::zeroed() };
        for tag in (0..TAGS).rev() {
            n.set_plan(tag, 42);
            assert_eq!((n.owner(), n.outcome(), n.previous, n.plan), (id, tag, END, 42));
        }
    }
    let mut d = Demand::default();
    for i in 0..6 {
        d.add(i, if i % 2 == 0 { "costarring" } else { "liquid" }, &[], &[1, 2]);
    }
    for _ in 0..5 {
        d.settle((0..6).map(|i| (i, Outcome::Lacks([1, 2].into_iter().collect()), 0)));
        d.settle((0..6).map(|i| (i, Outcome::Solved(vec![3]), 0)));
        assert!(d.of("liquid").eq([5, 3, 1]));
        assert!(d.of("costarring").eq([4, 2, 0]));
        for i in 0..6 {
            assert_eq!(d.needs[i].owner(), i as u32 % 2);
            assert!(d.buys(i).eq([3]));
        }
    }
}

#[test]
fn shared_plans_survive_partial_replacement_and_compaction() {
    let mut d = Demand::default();
    for i in 0..512 {
        d.add(i, if i % 2 == 0 { "a" } else { "b" }, &[], &[0, 1]);
    }
    d.settle((0..512).map(|i| (i, Outcome::Lacks([0, 1].into_iter().collect()), 0)));
    assert_eq!(d.plans.len(), 4);
    assert_eq!(d.people(|_| true).0, [(0, 2), (1, 2)]);
    d.settle([
        (0, Outcome::Lacks([0].into_iter().collect()), 0),
        (1, Outcome::Solved(vec![]), 1),
        (2, Outcome::TooDear(vec![1, 0]), 2),
        (3, Outcome::Solved(vec![1, 0]), 3),
    ]);
    assert_eq!(d.people(|i| i < 4).0, [(0, 1)]);
    assert_eq!(d.needs[2].plan, d.needs[3].plan);
    for i in 0..32 {
        d.settle([(4, Outcome::Lacks([i; 64].into_iter().collect()), 0)]);
        assert!(d.lacks(5, &[0, 1]));
        assert!(d.lacks(4, &[i; 64]));
        assert!(d.buys(1).next().is_none());
        assert!(d.is_too_dear(2) && d.is_solved(3));
        assert!(d.buys(2).eq([1, 0]) && d.buys(3).eq([1, 0]));
    }
    d.compact_plans();
    assert_eq!(d.plans.len(), 74);
    assert_eq!(d.plans[d.needs[5].plan as usize], 507);
    assert_eq!(d.plans[d.needs[3].plan as usize], 2);
}

#[test]
fn only_one_run_can_limit_gap_samples() {
    let mut d = Demand::default();
    for i in 0..2048 {
        let wants: &[u32] = if i == 0 {
            &[1, 2][..]
        } else if i == 3 {
            &[2]
        } else if i >= 2044 {
            &[1, 3]
        } else {
            &[0]
        };
        d.add(i, "a", &[], wants);
    }
    assert_eq!(d.only_run(0), None);
    assert_eq!(d.only_run(1), None);
    assert_eq!(d.only_run(2), None);
    assert_eq!(d.only_run(3), Some(2044..2048));
    assert_eq!(d.only_run(4), None);
}
