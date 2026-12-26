use super::*;

#[test]
fn shared_input_is_paid_once_when_separate_orders_exceed_budget() {
    let direct = "product one by bob gives a cost=4\nproduct two by eve gives b cost=4\n";
    let shared = "product prepare by dan gives core cost=4\nproduct x by cy takes core gives a cost=1\nproduct y by jay takes core gives b cost=1\n";
    let check = |added: &str, budget: u64| {
        let doc = parse(&format!("{direct}{added}need n by ann wants a b cost<={budget}\n")).unwrap();
        doc.get("n", |need, _| doc.plan(need).unwrap()).unwrap()
    };
    let plan = check(shared, 6);
    assert_eq!(plan.cost, 6);
    assert_eq!(plan.steps, ["prepare", "x", "y"]);
    assert_eq!(check(shared, 8).steps, ["two", "one"]);
    assert!(check(shared, 5).cost > 5);
    assert!(check(&format!("{shared}retract prepare by dan\n"), 6).cost > 6);
    assert!(check("product x by cy takes b gives a cost=1\nproduct y by jay takes a gives b cost=1\n", 4).cost > 4);
    let bundle = "product both by cy gives a b cost=6\n";
    let plan = check(bundle, 6);
    assert_eq!(plan.steps, ["both"]);
    assert_eq!(plan.cost, 6);
    assert!(check("product both by cy takes hidden gives a b cost=6\n", 6).cost > 6);
}

#[test]
fn shared_plan_checks_filters_and_reopens_when_a_bundle_costs_more_than_one_goal() {
    let base =
        "product one by bob gives a cost=4\nproduct two by eve gives b cost=4\nneed n by ann wants a b cost<=6\n";
    let bundle = "product both by cy gives a b cost=6\n";
    let doc = parse(&format!("{base}{bundle}")).unwrap();
    let filtered = doc
        .get("n", |need, _| {
            doc.plan_with(need, &Known::default(), |product| product.name != "both", |_, _| None).unwrap()
        })
        .unwrap();
    assert_eq!(filtered.cost, 8);
    let path = std::env::temp_dir().join(format!("needs-bundle-{}", std::process::id()));
    std::fs::write(&path, base).unwrap();
    let mut store = Store::with_keys(path.to_str().unwrap(), "none".into());
    let changed: Document = store.suppose("diff", bundle).unwrap();
    let changes = changed.changed();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].met, [None, Some(6)]);
    std::fs::write(&path, format!("{base}{bundle}")).unwrap();
    let mut store = Store::with_keys(path.to_str().unwrap(), "none".into());
    let changed: Document = store.suppose("diff", "retract both by cy\n").unwrap();
    let changes = changed.changed();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].met, [Some(6), None]);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn outstanding_orders_use_the_remaining_budget_and_unique_inputs() {
    let products =
        "product l by bob gives a cost=40\nproduct r by eve gives b cost=40\nproduct both by cy gives a b cost=60\n";
    let quote = |budget: u64, cost: u64, inputs: &[&str]| {
        let doc = parse(&format!("{products}need n by ann wants a b z cost<={budget}\n")).unwrap();
        let held = Held { gives: vec!["z".into()], takes: inputs.iter().map(|s| s.to_string()).collect(), cost };
        offers(&doc, "n", &held, &Known::default(), |_| true, |_, _| None)
    };
    for inputs in [&[][..], &["a"][..], &["a", "b", "a"][..]] {
        for budget in [80, 99, 100] {
            let lines = quote(budget, 20, inputs).unwrap();
            assert_eq!(&lines[1..], ["offer n.both ann 60 cy"]);
        }
        assert!(quote(79, 20, inputs).unwrap_err().contains("ann has 79"));
        assert!(quote(19, 20, inputs).is_err());
    }
    let doc = parse(&format!("{products}need n by ann wants a b z cost<=100\n")).unwrap();
    let held = Held { gives: vec!["z".into()], takes: vec!["a".into()], cost: 20 };
    let separate = offers(&doc, "n", &held, &Known::default(), |p| p.name != "both", |_, _| None).unwrap();
    assert_eq!(&separate[1..], ["offer n.l ann 40 bob", "offer n.r ann 40 eve"]);
    assert!(quote(80, u64::MAX, &[]).is_err());
}

#[test]
fn a_shared_input_and_a_direct_bundle_compete_with_the_same_filters() {
    let data = "product l by bob gives a cost=4\nproduct r by eve gives b cost=4\nproduct core by sam gives x cost=3\nproduct ax by dan takes x gives a cost=1\nproduct bx by jay takes x gives b cost=1\nproduct both by cy gives a b cost=6\nneed n by ann wants a b cost<=6\n";
    let doc = parse(data).unwrap();
    let plan = |blocked: &str| {
        doc.get("n", |n, _| doc.plan_with(n, &Known::default(), |p| p.name != blocked, |_, _| None).unwrap()).unwrap()
    };
    assert_eq!(plan("").steps, ["core", "ax", "bx"]);
    assert_eq!(plan("core").steps, ["both"]);
    assert_eq!(plan("both").cost, 5);
}

#[test]
fn price_floor_applies_to_each_purchase_before_ranking_and_budget_checks() {
    let products = "product one by bob gives a cost=1\nproduct two by eve gives b cost=1\nproduct pair by cy gives a b cost=3\nproduct free by sam gives extra\nneed n by ann wants a b extra cost<=3\n";
    let doc = parse(products).unwrap();
    let plan = |floor, deny: &str| {
        crate::offers_at_least(&doc, "n", &Held::default(), &Known::default(), |p| p.name != deny, |_, _| None, floor)
    };
    assert_eq!(plan(0, "").unwrap().len(), 4);
    let lines = plan(2, "").unwrap();
    assert_eq!(lines.len(), 3);
    assert!(lines.iter().any(|l| l == "offer n.pair ann 3 cy"));
    assert!(lines.iter().any(|l| l.contains("costs nothing") || l.contains("complaint n.free")));
    assert!(plan(2, "pair").is_err());
    let chain=parse("product a by bob gives x cost=1\nproduct b by cy takes x gives y cost=1\nproduct c by jay gives y cost=3\nneed n by ann wants y cost<=3\n").unwrap();
    let result =
        crate::offers_at_least(&chain, "n", &Held::default(), &Known::default(), |_| true, |_, _| None, 2).unwrap();
    assert_eq!(result[1], "offer n.c ann 3 jay");
}

#[test]
fn direct_prices_keep_earlier_ties_and_recheck_owners_and_withdrawals() {
    let choose = |more: &str, floor, deny: &str| {
        let data = format!(
            "product early by bob gives x cost=2\nproduct late by cy gives x cost=1\n{more}need n by ann wants x\n"
        );
        let doc = parse(&data).unwrap();
        doc.get("n", |n, _| {
            doc.plan_at_least(n, &Known::default(), |s| s.name != deny, |_, _| None, floor).unwrap().steps
        })
        .unwrap()
    };
    assert_eq!(choose("", 0, ""), ["late"]);
    assert_eq!(choose("", 2, ""), ["early"]);
    assert_eq!(choose("", 0, "late"), ["early"]);
    assert_eq!(choose("retract late by cy\n", 0, ""), ["early"]);
    assert_eq!(choose("product own by ann gives x cost=1\n", 2, ""), ["own"]);
    assert_eq!(choose("product root by sam gives y\nproduct step by dan takes y gives x\n", 2, ""), ["root", "step"]);
}

#[test]
fn direct_bundle_intersection_preserves_filters_and_original_order() {
    let doc=parse("product x by bob gives x cost=4\nproduct y by cy gives y cost=4\nproduct pair by sam gives x y cost=6\nproduct right by sam gives y cost=7\nproduct both by dan gives y x cost=6\nproduct left by dan gives x cost=7\nneed a by ann wants x y cost<=6\nneed b by ann wants y x cost<=6\n").unwrap();
    for name in ["a", "b"] {
        for deny in ["", "pair", "both"] {
            let steps = doc
                .get(name, |n, _| doc.plan_with(n, &Known::default(), |s| s.name != deny, |_, _| None).unwrap().steps)
                .unwrap();
            assert_eq!(steps, [if deny == "pair" { "both" } else { "pair" }]);
        }
    }
}

#[test]
fn seller_floor_tracks_later_discounts_without_charging_for_own_work() {
    let mut text = String::from("product first by bob gives x cost=1\n");
    for i in 0..512 {
        text.push_str(&format!("product p{i} by m{i} gives x cost=1\n"));
    }
    text.push_str("product free by ann gives z\nproduct full by ann gives y cost=5\nneed n by ann wants x\n");
    let select = |more: &str, minimum| {
        let doc = parse(&format!("{text}{more}")).unwrap();
        doc.get("n", |n, _| doc.plan_at_least(n, &Known::default(), |_| true, |_, _| None, minimum).unwrap()).unwrap()
    };
    let ordinary = select("", 5);
    assert_eq!(ordinary.steps, ["first"]);
    assert_eq!(ordinary.cost, 5);
    let own = "product own by ann gives x cost=2\n";
    assert_eq!(select(own, 2).steps, ["first"]);
    let discounted = select(own, 3);
    assert_eq!(discounted.steps, ["own"]);
    assert_eq!(discounted.cost, 2);
    assert_eq!(select(&format!("{own}retract own by ann\n"), 3).steps, ["first"]);
}

#[test]
fn ownership_uses_exact_names_across_blocks_and_skips_retracted_listings() {
    let tag = crate::demand::hash("ann") as u16;
    let other = (0..1_000_000).map(|i| format!("s{i}")).find(|name| crate::demand::hash(name) as u16 == tag).unwrap();
    let mut data = format!("product first by {other} gives x cost=1\n");
    for i in 1..130 {
        let seller = if [63, 64, 129].contains(&i) { "ann" } else { "bob" };
        data.push_str(&format!("product p{i} by {seller} gives x cost=1\n"));
    }
    data.push_str("need n by ann wants x\n");
    for expected in ["p63", "p64", "p129", "first"] {
        let doc = parse(&data).unwrap();
        let plan =
            doc.get("n", |n, _| doc.plan_at_least(n, &Known::default(), |_| true, |_, _| None, 2).unwrap()).unwrap();
        assert_eq!(plan.steps, [expected]);
        assert_eq!(plan.cost, if expected == "first" { 2 } else { 1 });
        if expected != "first" {
            data.push_str(&format!("retract {expected} by ann\n"));
        }
    }
}

#[test]
fn quote_budget_floor_precedes_bundle_discounts_and_excludes_fallbacks() {
    let base = "product l by b gives a cost=4\nproduct r by b gives b cost=4\nproduct both by c gives a b cost=6\n";
    for (budget, expected) in [(8, None), (9, None), (10, Some(10)), (20, Some(10))] {
        let doc = parse(&format!("{base}need n by buyer wants a b cost<={budget}\n")).unwrap();
        let held = Held { cost: 2, ..Held::default() };
        let priced = crate::priced_offers(&doc, "n", &held, &Known::default(), |_| true, |_, _| None, 0).unwrap();
        assert_eq!(priced.stable_from, expected);
        assert_eq!(priced.lines[1], "offer n.both buyer 6 c");
    }
}

#[test]
fn gap_counts_use_exact_active_owners_before_limits() {
    assert_eq!(crate::demand::hash("costarring"), crate::demand::hash("liquid"));
    let mut doc=parse("need one by costarring wants kit extra\nneed two by liquid wants kit\nneed three by liquid wants kit\nneed gone by third wants kit\nretract gone by third\nproduct p by seller gives paid cost=8\nneed four by liquid wants paid cost<=1\nneed five by costarring wants paid cost<=2\n").unwrap();
    lines::Document::prepare(&mut doc, "gaps").unwrap();
    for shown in 0..=3 {
        for each in 0..=3 {
            let gaps = doc.gaps(shown, each);
            assert_eq!((gaps.missing_count, gaps.too_dear_count), (2, 2));
            assert_eq!(gaps.missing.len(), shown.min(2));
            assert_eq!(gaps.too_dear.len(), shown.min(2));
            if shown > 0 {
                let kit = &gaps.missing[0];
                assert_eq!((&*kit.thing, kit.people), ("kit", 2));
                assert_eq!(kit.needs, ["one", "two", "three"][..each]);
            }
        }
    }
}

#[test]
fn paid_renderer_only_receives_selected_external_products() {
    let doc=parse("product own by ann gives a cost=8\nproduct gift by bob gives b\nproduct paid by cy gives c cost=1\nproduct dear by dan gives c cost=10\nneed n by ann wants a b c").unwrap();
    let held = Held::default();
    let known = Known::default();
    let expected = crate::priced_offers(&doc, "n", &held, &known, |_| true, |_, _| None, 3).unwrap();
    let mut seen = Vec::new();
    let actual = crate::priced_offers_with(
        &doc,
        "n",
        (&held, &known),
        |_| true,
        |_, _| None,
        3,
        |s, payer, cost| {
            seen.push(format!("{} {payer} {cost} {}", s.name, s.by));
            format!("offer n.{} {payer} {cost} {}", s.name, s.by)
        },
    )
    .unwrap();
    assert_eq!(seen, ["paid ann 3 cy"]);
    assert_eq!(actual.lines, expected.lines);
    assert_eq!(actual.stable_from, expected.stable_from);
}

#[test]
fn full_cover_uses_only_initial_inputs_and_keeps_eligibility() {
    let check = |has: &str, goals: &str, inputs: &str, cap, denied: bool, minimum, extra: &str| {
        let text = format!(
            "product one by bob gives a cost=4\nproduct two by eve gives b cost=4\n\
             product both by cy takes {inputs} gives a b cost=6\n{extra}\n\
             need n by ann has {has} wants {goals} cost<={cap}\n"
        );
        let doc = parse(&text).unwrap();
        doc.get("n", |need, _| {
            doc.plan_at_least(need, &Known::default(), |p| !denied || p.name != "both", |_, _| None, minimum).unwrap()
        })
        .unwrap()
    };
    for cap in [6, 7, 8, 40] {
        for goals in ["a b", "b a"] {
            for has in ["raw meta", "meta raw", "extra raw meta", "meta raw raw"] {
                let plan = check(has, goals, "raw meta", cap, false, 0, "");
                assert_eq!(plan.cost, 6, "{has} {goals} {cap}");
                assert_eq!(plan.steps, ["both"]);
            }
        }
    }
    for inputs in ["meta raw", "raw a", "raw b"] {
        assert_eq!(check("raw", "a b", inputs, 40, false, 0, "").cost, 8);
    }
    assert_eq!(check("raw", "a b", "raw", 40, true, 0, "").cost, 8);
    assert_eq!(check("raw", "a b", "raw", 40, false, 0, "retract both by cy").cost, 8);
    assert_eq!(check("raw", "a b", "raw", 40, false, 7, "").cost, 7);
    let tie = "product pair by greg takes raw gives b a cost=6";
    assert_eq!(check("raw", "a b", "raw", 40, false, 0, tie).steps, ["both"]);
    assert!(check("raw", "a b", "raw", 5, false, 0, "").cost > 5);
}

#[test]
fn direct_steps_keep_the_queue_empty_only_below_all_input_prices() {
    let check = |input, cost, floor, filter, extra| {
        let doc = parse(&format!(
            "product p by joe takes raw gives a cost={cost}\nproduct x by cy gives a cost=4\n\
             product y by bea gives b cost=4\nproduct bundle by jay takes raw gives a b cost=6\n\
             need n by ann has {input} wants a b cost<=40\n{extra}"
        ))
        .unwrap();
        doc.get("n", |need, _| {
            doc.plan_at_least(need, &Known::default(), |p| p.name != filter, |_, _| None, floor).unwrap()
        })
        .unwrap()
    };
    let full = check("raw", 7, 0, "", "");
    assert_eq!(full.queued, 0);
    assert_eq!(full.steps, ["bundle"]);
    let missing = check("other", 7, 0, "", "");
    assert_eq!(missing.queued, 0);
    assert_eq!(missing.cost, 8);
    assert_eq!(check("raw", 7, 0, "bundle", "").cost, 8);
    for low in [1, 4] {
        let plan = check("raw", low, 0, "bundle", "");
        assert!(plan.queued > 0);
        assert_eq!(plan.cost, low + 4);
    }
    assert!(check("raw", 7, 6, "", "").queued > 0);
    assert!(check("raw", 7, 0, "", "retract x by cy").queued > 0);
    assert!(check("raw", 7, 0, "x", "").queued > 0);
}

#[test]
fn check_the_cheapest_bundle_first_and_retry_only_when_ineligible() {
    let mut text = String::from("product x by a gives a cost=4\nproduct y by b gives b cost=4\n");
    for i in 0..128 {
        text.push_str(&format!("product pair{i} by c takes seed gives a b cost=6\n"));
    }
    let plan = |has: &str, denied: &str, extra: &str| {
        let doc = parse(&format!("{text}{extra}\nneed n by d has {has} wants a b cost<=8\n")).unwrap();
        let checked = std::cell::Cell::new(0usize);
        let plan = doc
            .get("n", |need, _| {
                doc.plan_with(
                    need,
                    &Known::default(),
                    |p| {
                        if p.name.starts_with("pair") {
                            checked.set(checked.get() + 1);
                        }
                        p.name != denied
                    },
                    |_, _| None,
                )
                .unwrap()
            })
            .unwrap();
        (plan.steps, checked.get())
    };
    let (steps, checked) = plan("seed", "", "");
    assert_eq!(steps, ["pair0"]);
    assert_eq!(checked, 1);
    assert_eq!(plan("seed", "pair0", "").0, ["pair1"]);
    assert_eq!(plan("seed", "", "product bad by c takes other gives a b cost=5").0, ["pair0"]);
    assert_eq!(plan("seed", "", "product partial by c takes seed gives a z cost=5").0, ["pair0"]);
    assert_eq!(plan("notseed", "", "").1, 0);
}
