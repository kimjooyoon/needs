use super::*;

#[test]
fn sibling_offers_reenter_in_price_order_after_rejection() {
    let mut text = String::from(
        "product source by s gives x cost=2\nproduct direct by d gives y cost=5\nproduct back by b takes y gives x cost=1\nproduct side by z takes x gives z w cost=2\n",
    );
    for i in 0..256 {
        text.push_str(&format!("product p{i} by m takes x gives y cost={}\n", 1 + i % 4));
    }
    text.push_str("need n by ann wants y z\n");
    let doc = parse(&text).unwrap();
    let choose = |allow: &str| {
        let seen = std::cell::RefCell::new(Vec::new());
        let plan = doc
            .get("n", |n, _| {
                doc.plan_with(
                    n,
                    &Known::default(),
                    |p| {
                        seen.borrow_mut().push(p.name.to_owned());
                        !p.name.starts_with('p') || p.name == allow
                    },
                    |_, _| None,
                )
                .unwrap()
            })
            .unwrap();
        (plan, seen.into_inner())
    };
    let (second, seen) = choose("p4");
    assert_eq!(second.steps, ["source", "side", "p4"]);
    assert_eq!(seen, ["source", "p0", "p4", "side"]);
    let (direct, seen) = choose("p3");
    assert_eq!(direct.steps, ["source", "side", "direct"]);
    assert_eq!(seen.last().unwrap(), "direct");
    assert!(!seen.iter().any(|name| name == "p2" || name == "p3"));
}

#[test]
fn single_input_alternatives_do_not_hide_multi_input_steps_or_cycles() {
    let doc=parse("product first by sam gives x cost=1\nproduct slow by bob takes x gives y cost=4\nproduct fast by eve takes x gives y cost=1\nproduct end by cy takes x y gives z cost=1\nproduct cycle by jay takes z gives x\nretract fast by eve\nneed n by ann wants z\n").unwrap();
    let plan = doc.get("n", |need, _| doc.plan(need).unwrap()).unwrap();
    assert_eq!(plan.steps, ["first", "slow", "end"]);
    assert_eq!(plan.cost, 6);
}

#[test]
fn paired_inputs_are_order_independent_and_reopen_only_after_two_denials() {
    let data = "product x by bob gives x cost=1\nproduct z by cy gives z cost=2\nproduct other by sam gives q cost=2\nproduct direct by dan gives y cost=7\nproduct a by a takes x z gives y cost=1\nproduct b by b takes z x gives y cost=1\nproduct c by c takes x z gives y cost=2\nproduct d by d takes q x gives y cost=3\nproduct e by e takes x z gives y cost=4\nproduct loop by mal takes y gives x\nneed n by ann wants y\n";
    let doc = parse(data).unwrap();
    for (deny, winner, cost) in [("", "a", 4), ("a", "b", 4), ("ab", "c", 5), ("abc", "d", 6), ("abcd", "direct", 7)] {
        let checked = std::cell::RefCell::new(Vec::new());
        let plan = doc
            .get("n", |n, _| {
                doc.plan_with(
                    n,
                    &Known::default(),
                    |p| {
                        checked.borrow_mut().push(p.name.to_string());
                        !deny.contains(p.name)
                    },
                    |_, _| None,
                )
                .unwrap()
            })
            .unwrap();
        assert_eq!(plan.steps.last().unwrap(), winner);
        assert_eq!(plan.cost, cost);
        assert_eq!(checked.into_inner(), ["x", "z", "other", "a", "b", "c", "d", "direct"][..4 + deny.len()]);
    }
}

#[test]
fn pairs_with_shared_or_missing_inputs_do_not_unlock_each_other() {
    let doc=parse("product guard by bob takes x missing gives out cost=1\nproduct both by eve takes x y gives out extra cost=4\nproduct final by sam takes out extra y gives result cost=1\nneed n by ann has x y wants result\n").unwrap();
    let plan = doc.get("n", |n, _| doc.plan(n).unwrap()).unwrap();
    assert_eq!(plan.steps, ["both", "final"]);
    assert_eq!(plan.cost, 5);
}

#[test]
fn selected_bundles_replace_redundant_steps_in_either_order() {
    for goals in ["x y", "y x"] {
        for budget in ["", " cost<=4", " cost<=2"] {
            let data = format!(
                "product single by bob gives y cost=2\nproduct pair by cy gives x y cost=2\nneed n by ann wants {goals}{budget}\n"
            );
            let doc = parse(&data).unwrap();
            let plan = doc.get("n", |n, _| doc.plan(n).unwrap()).unwrap();
            assert_eq!(plan.steps, ["pair"]);
            assert_eq!(plan.cost, 2);
        }
    }
}

#[test]
fn bundles_drop_unused_branches_but_cannot_supply_their_own_inputs() {
    for goals in ["x y", "y x"] {
        let data = format!(
            "product root by bob gives seed cost=1\nproduct single by bob takes seed gives y cost=1\nproduct pair by cy gives x y cost=3\nneed n by ann wants {goals}\n"
        );
        for (input, steps, cost) in [
            ("", vec!["pair"], 3),
            ("takes y ", vec!["root", "single", "pair"], 5),
            ("takes seed ", vec!["root", "pair"], 4),
        ] {
            let doc = parse(&data.replace("cy gives", &format!("cy {input}gives"))).unwrap();
            let plan = doc.get("n", |n, _| doc.plan(n).unwrap()).unwrap();
            assert_eq!(plan.steps, steps);
            assert_eq!(plan.cost, cost);
        }
    }
}

#[test]
fn spare_outputs_keep_the_first_seller_check_and_all_dependencies() {
    let extras = (0..1024).map(|i| format!("s{i}")).collect::<Vec<_>>().join(" ");
    let data = format!(
        "product wide by a gives {extras} part shared cost=2\nproduct other by b gives shared cost=1\nproduct last by c takes part shared gives end cost=2\nneed n by ann wants end s999\nneed held by ann has s0 wants end s999\n"
    );
    let doc = parse(&data).unwrap();
    for name in ["n", "held"] {
        let checked = std::cell::RefCell::new(Vec::new());
        let plan = doc
            .get(name, |n, _| {
                doc.plan_with(
                    n,
                    &Known::default(),
                    |p| {
                        checked.borrow_mut().push(p.name.to_string());
                        true
                    },
                    |_, _| None,
                )
                .unwrap()
            })
            .unwrap();
        assert_eq!(checked.into_inner(), ["other", "wide", "last"]);
        assert_eq!(plan.steps, ["wide", "last"]);
        assert_eq!(plan.cost, 4);
    }
}

#[test]
fn surplus_output_before_a_tied_goal_still_checks_the_rejected_seller() {
    let data =
        "product wide by a gives extra spare third z cost=2\nproduct next by b gives z cost=2\nneed n by ann wants z\n";
    let doc = parse(data).unwrap();
    let checked = std::cell::RefCell::new(Vec::new());
    let plan = doc
        .get("n", |n, _| {
            doc.plan_with(
                n,
                &Known::default(),
                |p| {
                    checked.borrow_mut().push(p.name.to_string());
                    p.name != "wide"
                },
                |_, _| None,
            )
            .unwrap()
        })
        .unwrap();
    assert_eq!(checked.into_inner(), ["wide", "next"]);
    assert_eq!(plan.steps, ["next"]);
}

#[test]
fn cheaper_bundle_inside_budget_reopens_demand_and_obeys_filters() {
    let base =
        "product one by bob gives a cost=4\nproduct two by eve gives b cost=4\nneed n by ann wants a b cost<=8\n";
    let bundle = "product both by cy gives a b cost=6\n";
    let check = |extra: &str, allowed: bool| {
        let doc = parse(&format!("{base}{extra}")).unwrap();
        doc.get("n", |need, _| {
            doc.plan_with(need, &Known::default(), |p| allowed || p.name != "both", |_, _| None).unwrap()
        })
        .unwrap()
    };
    assert_eq!(check(bundle, true).steps, ["both"]);
    assert_eq!(check(bundle, false).cost, 8);
    assert_eq!(check("product both by cy gives a b cost=8\n", true).steps, ["two", "one"]);
    assert_eq!(check("product both by cy takes secret gives a b cost=6\n", true).cost, 8);
    assert_eq!(check(&format!("{bundle}retract both by cy\n"), true).cost, 8);
    let path = std::env::temp_dir().join(format!("needs-affordable-{}", std::process::id()));
    std::fs::write(&path, base).unwrap();
    let mut store = Store::with_keys(path.to_str().unwrap(), "none".into());
    let changed: Document = store.suppose("diff", bundle).unwrap();
    assert_eq!(changed.changed()[0].met, [Some(8), Some(6)]);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn whole_bundle_beats_ten_items_without_lowering_the_budget() {
    let mut text = String::new();
    let goals = (0..10).map(|i| format!("g{i}")).collect::<Vec<_>>();
    for goal in &goals {
        text += &format!("product unit{goal} by bob gives {goal} cost=2\n");
    }
    let all = goals.join(" ");
    text += &format!(
        "product best by bob gives {all} cost=15\nproduct newer by cy gives {all} cost=16\nproduct partial by cy gives {} other cost=14\n",
        goals[..9].join(" ")
    );
    for limit in ["", " cost<=20", " cost<=25"] {
        let doc = parse(&format!("{text}need n by ann wants {all}{limit}\n")).unwrap();
        let plan = doc.get("n", |need, _| doc.plan(need).unwrap()).unwrap();
        assert_eq!((plan.cost, plan.steps), (15, vec!["best".to_owned()]));
    }
}

fn summary(text: &str) -> (Vec<(Option<crate::demand::Outcome>, u64)>, usize, usize) {
    let mut document = parse(text).unwrap();
    document.prepare("gaps").unwrap();
    let gaps = document.gaps(0, 0);
    (document.known(), gaps.too_dear_count, gaps.missing_count)
}

#[test]
fn every_grid_price_of_bundles_and_shared_steps_is_met_at_its_budget() {
    let path = std::env::temp_dir().join(format!("needs-grid-{}", std::process::id()));
    let path = path.to_str().unwrap();
    let single = |x: u64| format!("product one by bob gives a cost={x}\nproduct two by eve gives b cost={x}\n");
    let check = |base: &str, more: &str, wants: &str, budget: u64, least: u64| {
        let need = format!("need n by ann has held wants {wants} cost<={budget}\n");
        let (known, dear, missing) = summary(&format!("{more}{base}{need}"));
        assert_eq!((dear, missing), (usize::from(budget < least), 0), "{more}{base}{need}");
        assert!(known[0].1 == least || budget < least, "{more}{base}{need} {known:?}");
        std::fs::write(path, format!("{base}{need}")).unwrap();
        let mut store = Store::with_keys(path, "none".into());
        let said = ask(&mut store, "diff", more).unwrap();
        assert_eq!(said.contains(&format!("cost {least}, need n")), budget >= least, "{said} {more}{base}{need}");
        assert_eq!(said.contains("meets"), budget >= least, "{said} {more}{base}{need}");
        assert_eq!(std::fs::read_to_string(path).unwrap(), format!("{base}{need}"));
        store.add(more).unwrap();
        let gone = more.lines().rev().map(|line| {
            let words: Vec<_> = line.split(' ').collect();
            format!("retract {} by {}\n", words[1], words[3])
        });
        store.add(&gone.collect::<String>()).unwrap();
        assert!(ask(&mut store, "gaps", "").unwrap().contains(&format!("cost {}, need n", known_cost(base, &need))));
    };
    fn known_cost(base: &str, need: &str) -> u64 {
        summary(&format!("{base}{need}")).0[0].1
    }
    let mut bundles = 0;
    for x in 2..10 {
        for y in x + 1..2 * x {
            let both = format!("product both by cy gives a b cost={y}\n");
            check(&single(x), &both, "a b", y, y);
            check(&single(x), &both, "a b", y - 1, y);
            check(&single(x), &both, "a b held", y, y);
            check(&single(x), &format!("{both}product same by cy gives a b cost={y}\n"), "a b", y, y);
            bundles += 1;
        }
    }
    let mut shared = 0;
    for p in 4..10 {
        for q in 1..4 {
            let steps = [
                format!("product prepare by dan gives core cost={p}\n"),
                format!("product x by cy takes core gives a cost={q}\n"),
                format!("product y by jay takes core gives b cost={q}\n"),
            ];
            for more in [steps.concat(), [&*steps[2], &steps[1], &steps[0]].concat()] {
                if p + 2 * q < 2 * p {
                    check(&single(p), &more, "a b", p + 2 * q, p + 2 * q);
                    check(&single(p), &more, "a b", p + 2 * q - 1, p + 2 * q);
                    shared += 1;
                }
            }
        }
    }
    assert_eq!((bundles, shared), (36, 28));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_bundle_is_left_when_it_cannot_be_used() {
    let base = "product one by bob gives a cost=4\nproduct two by eve gives b cost=4\n";
    let cost = |more: &str, wants: &str| {
        let document = parse(&format!("{base}{more}need n by ann wants {wants} cost<=6\n")).unwrap();
        document.get("n", |need, _| document.plan(need).map(|plan| (plan.cost, plan.steps.concat()))).unwrap().unwrap()
    };
    let both = "product both by cy gives a b cost=6\n";
    assert_eq!(cost(both, "a b"), (6, "both".into()));
    assert_eq!(cost(both, "a"), (4, "one".into()));
    assert_eq!(cost(&format!("{both}product same by cy gives a b cost=6\n"), "a b"), (6, "both".into()));
    assert_eq!(cost(&format!("{both}complaint c by ann about both\n"), "a b").0, 8);
    assert_eq!(cost(&format!("{both}complaint c by kim about both\n"), "a b").0, 6);
    assert_eq!(cost(&format!("{both}retract both by cy\n"), "a b").0, 8);
    assert_eq!(cost("product both by cy takes secret gives a b cost=6\n", "a b").0, 8);
    assert_eq!(cost("product both by cy gives a b cost=7\n", "a b").0, 8);
}
