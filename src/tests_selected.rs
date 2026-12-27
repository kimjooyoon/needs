use super::*;
use crate::priced_offers;

const PAIR: &str = "product pair by bob gives x y cost=4\n";
const CONVERT: &str = "product convert by cy takes x gives z cost=2\n";
const SOLO: &str = "product solo by sam gives x cost=3\n";

#[test]
fn selected_transition_respects_host_bound_conditions() {
    let doc = parse(&format!("{PAIR}{CONVERT}{SOLO}need n by ann wants y z\n")).unwrap();
    for minimum in [0, 3] {
        let plan = |bound: fn(&str) -> bool| {
            crate::priced_offers_scoped(
                &doc,
                "n",
                (&Held::default(), &Known::default()),
                |_| true,
                |_, _| None,
                (minimum, bound),
                |p, _, _| p.name.to_string(),
            )
            .unwrap()
            .lines
        };
        assert_eq!(plan(|item| item == "x")[1..], ["solo", "convert", "pair"]);
        assert_eq!(plan(|item| item == "z")[1..], ["solo", "convert", "pair"]);
        assert_eq!(plan(|item| item == "other")[1..], ["pair", "convert"]);
    }
}

#[test]
fn selected_sources_cannot_supply_a_bound_input_from_a_bundle_alone() {
    for goals in ["y z", "z y"] {
        for extra in [SOLO, ""] {
            for limit in [6, 9] {
                let doc = parse(&format!("{PAIR}{CONVERT}{extra}need n by ann wants {goals} cost<={limit}\n")).unwrap();
                let result = crate::priced_offers_scoped(
                    &doc,
                    "n",
                    (&Held::default(), &Known::default()),
                    |_| true,
                    |_, _| None,
                    (0, |item| item == "x"),
                    |p, _, _| p.name.to_string(),
                );
                if extra.is_empty() || limit < 9 {
                    assert!(result.is_err());
                } else {
                    let lines = result.unwrap().lines;
                    assert_eq!(lines.len(), 4);
                    assert!(
                        lines.iter().position(|s| s == "solo").unwrap()
                            < lines.iter().position(|s| s == "convert").unwrap()
                    );
                }
            }
        }
    }
}

#[test]
fn selected_sources_cover_intermediates_in_every_listing_and_goal_order() {
    for order in [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]] {
        for outputs in ["x y", "y x"] {
            let pair = PAIR.replace("x y", outputs);
            let catalog = order.map(|i| [pair.as_str(), CONVERT, SOLO][i]).concat();
            for targets in ["y z", "z y"] {
                for limit in ["", " cost<=5", " cost<=6", " cost<=8", " cost<=9", " cost<=20"] {
                    let text = format!("{catalog}need n by ann wants {targets}{limit}\n");
                    let doc = parse(&text).unwrap();
                    let result =
                        priced_offers(&doc, "n", &Held::default(), &Known::default(), |_| true, |_, _| None, 0);
                    if limit == " cost<=5" {
                        assert!(result.is_err(), "{text}");
                        continue;
                    }
                    let plan = result.unwrap();
                    assert_eq!(plan.lines[1..], ["offer n.pair ann 4 bob", "offer n.convert ann 2 cy"], "{text}");
                    if let Some(floor) = plan.stable_from {
                        let rerun = parse(&format!("{catalog}need n by ann wants {targets} cost<={floor}\n")).unwrap();
                        assert_eq!(
                            offers(&rerun, "n", &Held::default(), &Known::default(), |_| true, |_, _| None).unwrap(),
                            plan.lines
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn selected_sources_keep_dependencies_provenance_and_price_filters() {
    let data = format!("{PAIR}{CONVERT}{SOLO}need n by ann wants y z\n");
    let keep = |text: &str| {
        let doc = parse(text).unwrap();
        let plan = doc.get("n", |need, _| doc.plan(need).unwrap()).unwrap();
        assert_eq!(plan.steps, ["solo", "convert", "pair"], "{text}");
    };
    keep(&data.replace("bob gives", "bob takes z gives"));
    keep(&data.replace("bob gives", "bob takes x gives"));
    keep(&data.replace("wants", "from solo wants"));
    keep(&data.replace("cost=2", "cost=2 \"bound\""));
    keep(&data.replace("sam gives", "sam about pair gives"));
    keep(&data.replace("by sam", "by ann"));
    keep(&data.replace("cost=3", "cost=0"));
    let raw = data.replace("bob gives", "bob takes raw gives").replace("ann wants", "ann has raw wants");
    let doc = parse(&raw).unwrap();
    let held = Held { cost: 7, ..Held::default() };
    let plan = priced_offers(&doc, "n", &held, &Known::default(), |_| true, |_, _| None, 3).unwrap();
    assert_eq!(plan.lines[1..], ["offer n.pair ann 4 bob", "offer n.convert ann 3 cy"]);
    assert_eq!(plan.stable_from, Some(17));
    for ban in ["bob", "cy"] {
        assert!(offers(&doc, "n", &held, &Known::default(), |p| p.by != ban, |_, _| None).is_err());
    }
    let held = Held { cost: 3, gives: vec!["x".into()], ..Held::default() };
    let lines = offers(&doc, "n", &held, &Known::default(), |_| true, |_, _| None).unwrap();
    assert_eq!(lines.len(), 3);
    assert!(!lines.iter().any(|s| s.contains("solo")));
}

#[test]
fn selected_sources_leave_add_and_retract_costs_unchanged() {
    let path = std::env::temp_dir().join(format!("needs-selected-{}", std::process::id()));
    std::fs::write(&path, format!("{PAIR}{CONVERT}need n by ann wants y z cost<=9\n")).unwrap();
    let open = || Store::<Document>::with_keys(path.to_str().unwrap(), "none".into());
    let mut store = open();
    for edit in [SOLO.trim(), "retract solo by sam"] {
        let diff = store.suppose("diff", edit).unwrap();
        assert!(diff.changed().iter().all(|c| c.met[0] == c.met[1]));
        store.add(edit).unwrap();
        for doc in [store.read().unwrap(), open().read().unwrap()] {
            let plan = doc.get("n", |need, _| doc.plan(need).unwrap()).unwrap();
            assert_eq!(plan.steps, ["pair", "convert"]);
            assert_eq!(plan.cost, 6);
            assert_eq!(doc.gaps(20, 10).too_dear.len(), 0);
        }
    }
    std::fs::remove_file(path).unwrap();
}
