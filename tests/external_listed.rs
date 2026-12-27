use lines::{Document as _, Text, Value, json};
use needs::{Document, Held, Known, TOOL, priced_offers_scoped};

fn append(doc: &mut Document, rows: &str) {
    for row in rows.lines() {
        let Text::Memory(text) = doc.text() else { unreachable!() };
        let at = text.len() as u64;
        text.push_str(row);
        text.push('\n');
        doc.add(at, row).unwrap();
    }
}

fn settled(rows: &str) -> Document {
    let mut doc = Document::new(Text::Memory(String::new()));
    append(&mut doc, rows);
    doc.prepare("gaps").unwrap();
    doc
}

fn answer(doc: &Document, rows: &str) -> Value {
    let question = TOOL.questions.iter().find(|q| q.name == "diff").unwrap();
    (question.answer)(doc, rows).unwrap()
}

fn preview(doc: &mut Document, rows: &str) -> Value {
    append(doc, rows);
    doc.prepare("diff").unwrap();
    answer(doc, rows)
}

#[test]
fn an_unreadable_listing_is_unknown_even_when_free() {
    for free in [" cost=0", ""] {
        for i in 0..3 {
            let mut costs = [" cost=8", " cost=7", " cost=7"];
            costs[i] = free;
            let products = [
                format!("product x by ann gives part{}", costs[0]),
                format!("product y by bob takes part gives report{}", costs[1]),
                format!("product z by dan gives part{}", costs[2]),
            ];
            let base = format!("{}\n{}\nneed n by ann wants report cost<=15", products[0], products[1]);
            let update = format!("retract x by ann\n{}", products[2]);
            let mut doc = settled(&base);
            append(&mut doc, &update);
            let Text::Memory(text) = doc.text() else { unreachable!() };
            let at = text.find(&products[i]).unwrap();
            let width = products[i].len();
            text.replace_range(at..at + width, &" ".repeat(width));
            doc.prepare("diff").unwrap();
            let response = answer(&doc, &update);
            assert_eq!(
                response["external_listed"],
                json!({"increased":0,"decreased":0,"unchanged":0,"net_saved":0,"first":[],"unknown":1}),
                "{i} {free} {response}"
            );
        }
    }
}

fn offers(doc: &Document, name: &str, held: u64, minimum: u32, deny: &str) -> Result<(u64, Vec<String>), String> {
    let mut external = 0;
    let quote = priced_offers_scoped(
        doc,
        name,
        (&Held { cost: held, ..Held::default() }, &Known::default()),
        |p| p.by != deny,
        |_, _| None,
        (minimum, |_| false),
        |p, payer, cost| {
            assert_ne!(payer, p.by);
            assert!(cost > 0);
            external += cost;
            format!("{} {payer} {cost} {}", p.name, p.by)
        },
    )?;
    Ok((external, quote.lines))
}

#[derive(Debug, PartialEq)]
struct Quote {
    listed: i64,
    external: i64,
    steps: Vec<String>,
    lines: Vec<String>,
}

fn quote(doc: &Document, name: &str) -> Quote {
    let (external, lines) = offers(doc, name, 0, 0, "").unwrap();
    doc.get(name, |need, _| {
        let plan = doc.plan(need).unwrap();
        assert!(need.budget.is_none_or(|limit| plan.cost <= limit));
        let mut owned = 0;
        for step in &plan.steps {
            doc.get(step, |p, _| {
                assert!(!p.retracted);
                if p.by == need.by {
                    owned += p.cost.unwrap_or(0);
                }
            })
            .unwrap();
        }
        assert_eq!(plan.cost, owned + external, "{name} {lines:?}");
        Quote { listed: plan.cost as i64, external: external as i64, steps: plan.steps, lines }
    })
    .unwrap()
}

fn trial(original: &str, change: &str) -> ([i64; 4], Option<Value>) {
    let mut doc = settled(original);
    let before = quote(&doc, "n");
    let mut actual = preview(&mut doc, change);
    let after = quote(&doc, "n");
    let replay = settled(&format!("{original}\n{change}"));
    assert_eq!(after, quote(&replay, "n"), "{original}\n{change}");
    let (was, now) = (before.listed, after.listed);
    let external = actual.as_object_mut().unwrap().remove("external_listed");
    let mut legacy = json!({});
    if was != now {
        legacy[if was > now { "cheaper" } else { "dearer" }] =
            json!({"count":1, "first":[{"need":"n", "was":was, "now":now}]});
        legacy["saves"] = (was - now).into();
    }
    assert_eq!(actual, legacy, "{original}\n{change}");
    ([was, now, before.external, after.external], external)
}

fn expected([was, now, old, new]: [i64; 4]) -> Option<Value> {
    if (was, old) == (now, new) || (was == old && now == new) {
        return None;
    }
    Some(json!({
        "increased":usize::from(new > old), "decreased":usize::from(new < old),
        "unchanged":usize::from(new == old), "net_saved":old - new,
        "first":[["n",was,now,old,new]]
    }))
}

const REPORT: &str = "product y by bob takes part gives report cost=7\nneed n by ann wants report cost<=15";
const DISCOUNT: &str = "product z by dan gives part cost=7";

#[test]
fn four_owner_pairs_keep_the_same_listed_saving() {
    let mut differences = Vec::new();
    for (owner, seller, old, new) in
        [("ann", "dan", 7, 14), ("ann", "ann", 7, 7), ("eve", "ann", 15, 7), ("eve", "dan", 15, 14)]
    {
        let original = format!("product x by {owner} gives part cost=8\n{REPORT}");
        let (costs, actual) = trial(&original, &format!("product z by {seller} gives part cost=7"));
        assert_eq!(costs, [15, 14, old, new]);
        if actual != expected(costs) {
            differences.push((owner, seller, actual, expected(costs)));
        }
    }
    assert!(differences.is_empty(), "{differences:?}");
}

#[test]
fn a_retraction_can_change_only_the_external_price() {
    let original = format!("product x by ann gives part cost=8\n{REPORT}");
    let (costs, actual) = trial(&original, "product z by dan gives part cost=8\nretract x by ann");
    assert_eq!(costs, [15, 15, 7, 15]);
    assert_eq!(actual, expected(costs));
}

#[test]
fn free_unpriced_external_and_identical_replacements_stay_silent_about_ownership() {
    for (owner, price, seller, next) in [
        ("ann", "", "dan", 4),
        ("ann", " cost=0", "dan", 4),
        ("eve", " cost=8", "dan", 5),
        ("ann", " cost=8", "ann", 8),
        ("eve", " cost=8", "dan", 8),
        ("eve", " cost=6", "ann", 0),
    ] {
        let original = format!("product x by {owner} gives part{price}\n{REPORT}");
        let change = format!("product z by {seller} gives part cost={next}\nretract x by {owner}");
        let (costs, actual) = trial(&original, &change);
        assert_eq!(expected(costs), None);
        assert_eq!(actual, None, "{original}\n{change}");
    }
}

#[test]
fn multiple_owned_steps_are_summed_even_when_the_new_listing_is_free() {
    let base = "product a by ann gives raw cost=5\nproduct x by ann takes raw gives part cost=3";
    let change = "retract a by ann\nretract x by ann\nproduct free by dan gives part";
    let (costs, actual) = trial(&format!("{base}\n{REPORT}"), change);
    assert_eq!(costs, [15, 7, 7, 7]);
    assert_eq!(actual, expected(costs));
}

#[test]
fn only_requests_met_on_both_sides_can_contribute() {
    let product = "product x by ann gives item cost=8";
    let dear = "product z by ann gives item cost=9";
    let need = "need n by ann wants item cost<=8";
    let retract = "retract x by ann";
    for (before, change, was, now, group) in [
        (need.to_owned(), product, false, true, "meets"),
        (product.to_owned(), need, false, true, "meets"),
        (format!("{need}\n{dear}"), product, false, true, "meets"),
        (format!("{need}\n{product}"), retract, true, false, "loses"),
        (format!("{need}\n{product}\n{dear}"), retract, true, false, "too_dear"),
        (format!("{need}\nproduct r by eve gives item cost=10"), dear, false, false, "too_dear"),
        ("need n by ann wants item other".into(), product, false, false, "closer"),
    ] {
        let mut doc = settled(&before);
        assert_eq!(offers(&doc, "n", 0, 0, "").is_ok(), was);
        let result = preview(&mut doc, change);
        assert_eq!(offers(&doc, "n", 0, 0, "").is_ok(), now);
        assert_eq!(result[group]["count"], 1, "{result}");
        assert!(result.get("external_listed").is_none() && result.get("saves").is_none(), "{result}");
    }
    let mut doc = settled(&format!("{need}\n{product}"));
    assert_eq!(preview(&mut doc, "retract n by ann\nproduct q by eve gives item cost=1"), json!({}));
}

#[test]
fn a_cheaper_listing_respects_seller_restrictions_held_cost_and_price_floors() {
    let mut doc = settled(&format!("product x by ann gives part cost=8\n{REPORT}"));
    let before = offers(&doc, "n", 0, 0, "dan").unwrap();
    assert_eq!(before.0, 7);
    let result = preview(&mut doc, DISCOUNT);
    assert_eq!(offers(&doc, "n", 0, 0, "").unwrap().0, 14);
    assert_eq!(offers(&doc, "n", 0, 0, "dan").unwrap(), before);
    assert!(offers(&doc, "n", 2, 0, "").is_err());
    assert!(offers(&doc, "n", 0, 9, "").is_err());
    assert_eq!(doc.get("n", |n, _| n.budget), Some(Some(15)));
    assert_eq!(answer(&doc, DISCOUNT), result);
    assert_eq!(preview(&mut doc, "retract x by ann"), json!({}));
    assert!(offers(&doc, "n", 0, 0, "dan").is_err());
    assert_eq!(offers(&doc, "n", 0, 0, "").unwrap().0, 14);
}

#[test]
fn equal_seller_tags_and_opposite_changes_preserve_both_owners() {
    let tag = |name: &str| name.bytes().fold(0x9dc5_u16, |h, c| (h ^ u16::from(c)).wrapping_mul(0x0193));
    let mut mismatches = Vec::new();
    for (a, b) in [("ann", "s89665"), ("costarring", "liquid")] {
        assert_eq!(tag(a), tag(b));
        let base =
            format!("product x by {a} gives part cost=8\nneed last by {a} wants part\nneed first by {b} wants part");
        let mut doc = settled(&base);
        let costs = |doc: &Document| ["last", "first"].map(|name| quote(doc, name).external);
        assert_eq!(costs(&doc), [0, 8]);
        let result = preview(&mut doc, &format!("product z by {b} gives part cost=8\nretract x by {a}"));
        assert_eq!(costs(&doc), [8, 0]);
        let wanted = json!({"external_listed":{
            "increased":1,"decreased":1,"unchanged":0,"net_saved":0,
            "first":[["last",8,8,0,8],["first",8,8,8,0]]
        }});
        if result != wanted {
            mismatches.push((a, b, result));
        }
    }
    assert!(mismatches.is_empty(), "{mismatches:?}");
}

#[test]
fn offsetting_listed_changes_keep_the_full_signed_external_total() {
    let mut base =
        String::from("product a by ann gives part cost=1000000000\nproduct b by ann gives report cost=999999999\n");
    let names = ["p", "r", "q", "s"];
    for (name, wants) in names.into_iter().zip(["part", "report"].into_iter().cycle()) {
        base += &format!("need {name} by ann wants {wants}\n");
    }
    let mut doc = settled(&base);
    let before = names.map(|n| quote(&doc, n));
    let change =
        "product c by dan gives part cost=999999999\nproduct d by dan gives report cost=1000000000\nretract b by ann";
    let result = preview(&mut doc, change);
    let mut first = Vec::new();
    let mut net = 0;
    for (name, old) in names.into_iter().zip(before) {
        let new = quote(&doc, name);
        net += old.external - new.external;
        first.push(json!([name, old.listed, new.listed, old.external, new.external]));
    }
    assert_eq!(net, -3_999_999_998);
    assert_eq!(result["cheaper"]["count"], 2);
    assert_eq!(result["dearer"]["count"], 2);
    assert!(result.get("saves").is_none());
    assert_eq!(
        result["external_listed"],
        json!({
            "increased":4, "decreased":0, "unchanged":0, "net_saved":net, "first":first
        })
    );
}

#[test]
fn shared_products_count_all_changes_but_sample_only_the_first_fifty_affected_requests() {
    let mut mismatches = Vec::new();
    for count in [1, 50, 51, 2048] {
        let mut base =
            String::from("product x by ann gives part cost=8\nproduct y by bob takes part gives report cost=7\n");
        let owners: &[_] = if count == 2048 { &["ann", "dan", "third", "bob"] } else { &["ann", "dan"] };
        let names: Vec<_> = (0..count).map(|i| format!("n{i}")).collect();
        for (i, name) in names.iter().enumerate() {
            let owner = owners[i % owners.len()];
            base += &format!("need {name} by {owner} wants report cost<=15\n");
        }
        let mut doc = settled(&base);
        let before: Vec<_> = names.iter().map(|name| quote(&doc, name).external).collect();
        let mut result = preview(&mut doc, DISCOUNT);
        let external = result.as_object_mut().unwrap().remove("external_listed");
        let cheaper: Vec<_> = names.iter().take(50).map(|n| json!({"need":n,"was":15,"now":14})).collect();
        assert_eq!(result, json!({"saves":count,"cheaper":{"count":count,"first":cheaper}}));
        let mut changes = Vec::new();
        for (name, old) in names.iter().zip(before) {
            let new = quote(&doc, name).external;
            if old < 15 || new < 14 {
                changes.push((name, old, new));
            }
        }
        let increased = changes.iter().filter(|(_, old, new)| new > old).count();
        let decreased = changes.iter().filter(|(_, old, new)| new < old).count();
        let net: i64 = changes.iter().map(|(_, old, new)| old - new).sum();
        let first: Vec<_> = changes.iter().take(50).map(|(n, old, new)| json!([n, 15, 14, old, new])).collect();
        if count == 2048 {
            assert_eq!((increased, decreased, net), (512, 1024, 1024));
        } else {
            assert_eq!(changes.len(), count);
        }
        let expected = json!({
            "increased":increased, "decreased":decreased, "unchanged":0, "net_saved":net, "first":first
        });
        if external.as_ref() != Some(&expected) {
            mismatches.push(count);
        }
    }
    assert!(mismatches.is_empty(), "incorrect samples or totals at sizes {mismatches:?}");
}

#[test]
fn full_price_grid_matches_paid_callbacks_and_replayed_plans() {
    let mut distribution = [[0; 3]; 3];
    let mut mismatches = [0; 3];
    let mut first = None;
    for shape in 0..16 {
        let owner = if shape & 1 == 0 { "ann" } else { "eve" };
        let seller = if shape & 2 == 0 { "ann" } else { "dan" };
        let retract = if shape & 4 == 0 { String::new() } else { format!("\nretract x by {owner}") };
        let (takes, wants) = if shape & 8 == 0 { ("takes part ", "report") } else { ("", "part report") };
        for x in 3..=10 {
            for y in 2..=8 {
                let base = format!(
                    "product x by {owner} gives part cost={x}\nproduct y by bob {takes}gives report cost={y}\nneed n by ann wants {wants} cost<={}",
                    11 + y
                );
                for z in 2..=11 {
                    let change = format!("product z by {seller} gives part cost={z}{retract}");
                    let (costs, actual) = trial(&base, &change);
                    let [was, now, old, new] = costs;
                    let listed = (1 + (was - now).signum()) as usize;
                    let external = (1 + (old - new).signum()) as usize;
                    distribution[listed][external] += 1;
                    let wanted = expected(costs);
                    if actual != wanted {
                        mismatches[listed] += 1;
                        first.get_or_insert_with(|| (base.clone(), change, actual, wanted));
                    }
                }
            }
        }
    }
    assert_eq!(distribution, [[1008, 504, 504], [112, 2688, 112], [1008, 1008, 2016]]);
    assert_eq!(mismatches, [0; 3], "listed increase, tie, decrease. First mismatch {first:?}");
}
