//! Attacks on the language, the search and the server.

use std::collections::HashMap;

use crate::lang::Document;
use crate::mcp;
use crate::store::Store;

fn parse(text: &str) -> Result<Document, String> {
    let mut document = Document::default();
    text.lines().enumerate().try_for_each(|(i, line)| document.add(i + 1, line))?;
    Ok(document)
}

/// A small random number generator, so that a failure can be repeated.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) % sides
    }

    fn things(&mut self, most: u64) -> Vec<String> {
        (0..self.roll(most + 1)).map(|_| format!("t{}", self.roll(7))).collect()
    }
}

/// A random market, in which some products take nothing, give nothing, cost nothing or go in circles.
fn random_market(dice: &mut Dice) -> Document {
    let mut text = String::new();
    for product in 0..1 + dice.roll(9) {
        let (takes, gives, cost) = (dice.things(3).join(" "), dice.things(2).join(" "), dice.roll(5));
        text += &format!("product p{product} by x takes {takes} gives {gives} cost={cost}\n");
    }
    parse(&text).unwrap()
}

/// The cheapest cost of each thing, by trying every product until nothing changes.
fn slow_costs(document: &Document, has: &[String]) -> HashMap<String, u64> {
    let mut costs: HashMap<String, u64> = has.iter().map(|thing| (thing.clone(), 0)).collect();
    loop {
        let before = costs.clone();
        for product in document.statements.iter().filter(|s| !s.retracted) {
            let mut takes = product.takes.clone();
            takes.sort();
            takes.dedup();
            if let Some(sum) = takes.iter().map(|thing| costs.get(thing)).sum::<Option<u64>>() {
                for thing in &product.gives {
                    let cost = costs.entry(thing.clone()).or_insert(u64::MAX);
                    *cost = (*cost).min(sum + product.cost.unwrap());
                }
            }
        }
        if costs == before {
            return costs;
        }
    }
}

#[test]
fn plans_work_and_agree_with_a_slow_search() {
    let mut dice = Dice(7);
    let mut solved = 0;
    for _ in 0..20_000 {
        let mut document = random_market(&mut dice);
        // (a search reuses what the one before it left)
        _ = document.market.plan(&dice.things(3), &dice.things(3));
        for gone in ["p0", "p3"] {
            if document.get(gone).is_some() && dice.roll(3) == 0 {
                document.add(0, &format!("retract {gone} by x")).unwrap();
            }
        }
        let (has, wants) = (dice.things(2), dice.things(2));
        let costs = slow_costs(&document, &has);
        match document.market.plan(&has, &wants) {
            Err(lacking) => {
                assert!(!lacking.is_empty());
                assert!(lacking.iter().all(|thing| !costs.contains_key(thing)), "{document:?} {has:?} {wants:?}");
            }
            Ok(plan) => {
                // Buying the products in this order works, and nothing is bought twice.
                let (mut owned, mut paid) = (has.clone(), 0);
                for (i, step) in plan.steps.iter().enumerate() {
                    let product = document.get(step).unwrap();
                    assert!(!product.retracted);
                    assert!(!plan.steps[..i].contains(step), "{plan:?}");
                    assert!(product.takes.iter().all(|thing| owned.contains(thing)), "{document:?} {has:?} {plan:?}");
                    owned.extend(product.gives.clone());
                    paid += product.cost.unwrap();
                }
                assert!(wants.iter().all(|thing| owned.contains(thing)), "{document:?} {has:?} {wants:?} {plan:?}");
                assert_eq!(paid, plan.cost);
                // For one thing the search is exact but for what is shared; it is never dearer.
                assert!(plan.cost <= wants.iter().map(|thing| costs[thing]).sum(), "{document:?} {wants:?} {plan:?}");
                solved += usize::from(!plan.steps.is_empty());
            }
        }
    }
    assert!(solved > 1000, "{solved}");
}

#[test]
fn wrong_statements_are_refused() {
    let start = "need n by ann wants x\n";
    for line in [
        "nonsense a by b",
        "need",
        "need a",
        "need a by",
        "need n by bob",
        "need a by b from nowhere",
        "need a by b stray c",
        "need a by b cost=-1",
        "need a by b cost=99999999999999999999",
        "need a by b level=certain",
        "need a by b \"open",
        "need a by b \"two\" \"texts\"",
        "need a/../b by c",
        "retract n by mallory",
        "retract nothing by ann",
    ] {
        assert!(parse(&format!("{start}{line}")).is_err(), "{line}");
    }
    assert!(parse(&format!("{start}\n# a comment\nretract n by ann \"changed my mind\"")).is_ok());
}

#[test]
fn a_retracted_product_is_not_sold() {
    let text = "product p by a gives x cost=1\nneed n by b wants x\n";
    let solved = |text: &str| parse(text).unwrap().market.plan(&[], &["x".into()]).is_ok();
    assert!(solved(text));
    assert!(!solved(&format!("{text}retract p by a")));
}

#[test]
fn a_dearer_rival_helps_nobody() {
    let mut store = Store::new("examples/report.needs");
    let document = store.read().unwrap();
    let helped = |name: &str| crate::answer(document, "uses", name).unwrap().matches("weekly-report").count();
    assert_eq!((helped("cheap-ocr"), helped("pdf-reader")), (1, 0));
}

#[test]
fn a_long_chain_is_planned_fast() {
    let step = |i: usize| format!("product p{i} by a takes t{i} gives t{} cost=1\n", i + 1);
    let document = parse(&(0..100_000).map(step).collect::<String>()).unwrap();
    let start = std::time::Instant::now();
    assert_eq!(document.market.plan(&["t0".into()], &["t100000".into()]).unwrap().cost, 100_000);
    assert!(start.elapsed().as_secs() < 5);
}

#[test]
fn agents_that_write_at_once_lose_nothing() {
    let file = std::env::temp_dir().join(format!("needs-{}", std::process::id()));
    let path = file.to_str().unwrap();
    let write = |agent: usize| {
        let mut store = Store::new(path);
        (0..25).for_each(|i| store.add(&format!("need n{agent}-{i} by a{agent}")).unwrap());
    };
    std::thread::scope(|scope| (0..8).for_each(|agent| _ = scope.spawn(move || write(agent))));
    let mut store = Store::new(path);
    assert!(store.add("need n0-0 by thief").is_err());
    assert!(store.add("need a by b\nretract n0-0 by a0").is_err());
    assert_eq!(Store::new(path).read().unwrap().statements.len(), 200);
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn the_server_answers_whatever_it_is_sent() {
    let ask = |message: &str| mcp::reply(&mut Store::new("examples/report.needs"), message);
    let call = |name: &str, argument: &str| {
        let reply = ask(&format!(
            r#"{{"id":1,"method":"tools/call","params":{{"name":"{name}","arguments":{{"a":"{argument}"}}}}}}"#
        ));
        reply.unwrap()["result"].clone()
    };
    assert!(call("solve", "weekly-report")["content"][0]["text"].as_str().unwrap().contains(r#""cost":9"#));
    assert_eq!(call("solve", "nothing")["isError"], true);
    assert_eq!(call("rm", "x")["isError"], true);
    for message in ["", "{", "[]", "null", r#"{"method":"ping"}"#, r#"{"id":1}"#, r#"{"id":1,"method":"tools/call"}"#] {
        ask(message);
    }
}

#[test]
fn a_kept_document_is_the_same_as_one_read_afresh() {
    let file = std::env::temp_dir().join(format!("needs-kept-{}", std::process::id()));
    let path = file.to_str().unwrap();
    let mut kept = Store::new(path);
    // Lines added, a line cut short and finished later, history rewritten, a mistake, and its repair.
    for text in [
        "need a by x\n",
        "need a by x\nneed b by x\n",
        "need a by x\nneed b by x\nneed c by x",
        "need a by x\nneed b by x\nneed c by xavier\n",
        "need a by x\nretract a by x\n",
        "need a by x\nretract a by x\nneed a by x\n",
        "need a by x\nretract a by x\nneed d by x\n",
        "",
    ] {
        std::fs::write(&file, text).unwrap();
        let fresh = parse(text).map(|d| d.statements).ok();
        assert_eq!(kept.read().map(|d| d.statements.clone()).ok(), fresh, "{text}");
    }
    std::fs::remove_file(&file).unwrap();
}
