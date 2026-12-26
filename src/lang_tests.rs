use super::*;

#[test]
fn sparse_changes_match_fresh_plans() {
    use lines::Document as _;
    let mut text: String = (0..256).map(|i| format!("need n{i} by ann wants other\n")).collect();
    text += "need a by ann wants x y\nneed b by bob wants y cost<=3\n";
    let mut doc = Document::new(Text::Memory(text.clone()));
    let mut at = 0;
    for line in text.lines() {
        doc.add(at, line).unwrap();
        at += line.len() as u64 + 1;
    }
    doc.prepare("gaps").unwrap();
    for line in [
        "product p by cy takes x gives y cost=2",
        "product loop by cy takes y gives x cost=1",
        "product source by cy gives x cost=2",
        "complaint bad by ann about p level=executed",
        "retract bad by ann",
        "retract source by cy",
        "product alt by cy gives y cost=1",
        "retract p by cy",
    ] {
        let at = text.len() as u64;
        text += &format!("{line}\n");
        *doc.text() = Text::Memory(text.clone());
        doc.add(at, line).unwrap();
        doc.prepare("gaps").unwrap();
        let mut fresh = Document::new(Text::Memory(text.clone()));
        let mut offset = 0;
        for statement in text.lines() {
            fresh.add(offset, statement).unwrap();
            offset += statement.len() as u64 + 1;
        }
        fresh.prepare("gaps").unwrap();
        for i in 0..doc.demand.len() {
            assert_eq!(doc.demand.known(i), fresh.demand.known(i), "{i} after {line}");
        }
    }
}

#[test]
fn wide_listings_match_full_parsing_including_fallbacks() {
    use lines::Document as _;
    let names = (0..64).map(|i| format!("재료{i}")).collect::<Vec<_>>();
    let all = names.join(" ");
    let data = format!(
        "product base by worker gives one cost=1\nproduct small by worker gives {} cost=2\nproduct full by 공급자 takes 재료1 재료1 gives {all} 재료1 cost=0 # description\nproduct wide by bob takes {all} gives one two cost=3\nproduct note by bob gives {all} cost=3 \"description\"\nproduct later gives {all} by bob cost=4\nproduct free by bob gives {all}\nproduct meta by bob from base about wide gives {all} cost=4 liked=2 cost<=5\nproduct gone by bob gives {all} cost=8\nretract gone by bob\n",
        names[..63].join(" ")
    );
    let mut doc = Document::new(Text::Memory(data.clone()));
    Text::Memory(data.clone()).lines(0..u64::MAX, |at, line| doc.add(at, line).unwrap()).unwrap();
    assert_eq!(doc.wide.len(), 3);
    let mut start = 0;
    for line in data.lines().take(9) {
        let mut expected = parse_line(line).unwrap().unwrap();
        expected.retracted = expected.name == "gone";
        doc.get(expected.name, |s, at| {
            assert_eq!(start, at);
            assert_eq!(s, &expected);
        })
        .unwrap();
        expected.retracted = false;
        doc.product(doc.market.product(start), |s| assert_eq!(s, &expected)).unwrap();
        start += line.len() as u64 + 1;
    }
}

#[test]
fn gap_totals_follow_appends_and_rebuild_after_invalidations() {
    use lines::Document as _;
    let mut doc = Document::new(Text::Memory(String::new()));
    let mut text = String::new();
    let mut apply = |batch: &str, kept: bool| {
        let mut at = text.len() as u64;
        text.push_str(batch);
        *doc.text() = Text::Memory(text.clone());
        for line in batch.lines() {
            doc.add(at, line).unwrap();
            at += line.len() as u64 + 1;
        }
        doc.prepare("gaps").unwrap();
        assert_eq!(doc.totals.get().is_some(), kept);
        let mut fresh = Document::new(Text::Memory(text.clone()));
        Text::Memory(text.clone()).lines(0..u64::MAX, |at, line| fresh.add(at, line).unwrap()).unwrap();
        fresh.prepare("gaps").unwrap();
        let summary = |d: &Document| {
            let g = d.gaps(100, 10);
            (
                g.missing_count,
                g.too_dear_count,
                g.missing.into_iter().map(|m| (m.thing, m.people, m.needs)).collect::<Vec<_>>(),
                g.too_dear,
            )
        };
        assert_eq!(summary(&doc), summary(&fresh));
        assert_eq!(doc.gaps(0, 0).missing_count, fresh.gaps(0, 0).missing_count);
    };
    apply("product p by m gives paid cost=5\nneed a by ann wants x y\n", false);
    apply(
        "need b by ann wants y z\nneed c by bob wants z\nneed d by bob wants z x\nneed e by cy wants paid cost<=1\n",
        true,
    );
    apply("retract b by ann\n", false);
    apply("need f by ann wants z x\n", true);
    apply("product q by m gives z cost=1\n", false);
    apply("retract q by m\n", false);
    apply("retract e by cy\n", false);
    let batch = |n: usize, prefix: &str| {
        (0..n).map(|i| format!("need {prefix}{i} by {prefix}agent{i} wants x z\n")).collect::<String>()
    };
    apply(&batch(64, "small"), true);
    apply(&batch(65, "large"), false);
    apply("retract small9 by smallagent9\nretract large63 by largeagent63\n", false);
    apply("need next by largeagent63 wants z\n", true);
}

#[test]
fn gap_updates_bound_owner_history_and_sparse_storage() {
    use lines::Document as _;
    let mut doc = Document::new(Text::Memory(String::new()));
    let mut append = |line: &str| {
        let Text::Memory(text) = doc.text() else { unreachable!() };
        let at = text.len();
        text.push_str(line);
        text.push('\n');
        doc.add(at as u64, line).unwrap();
        doc.prepare("gaps").unwrap();
        let kept = doc.totals.get().is_some();
        let n = doc.gaps(0, 0).missing_count;
        (kept, n, doc.totals.get().is_some())
    };
    let goals = (0..MAX_GAP_IDS).map(|i| format!("g{i}")).collect::<Vec<_>>().join(" ");
    assert_eq!(append(&format!("need a by ann wants {goals}")), (false, MAX_GAP_IDS, true));
    assert_eq!(append(&format!("need b by ann wants {goals}")), (false, MAX_GAP_IDS, true));
    assert_eq!(append("need c by cy wants extra"), (false, MAX_GAP_IDS + 1, false));
}
