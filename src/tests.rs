//! Attacks on the language, the search and the server.

use std::collections::HashMap;

use crate::lang::{Document, Statement};
use crate::market::Plan;
use crate::mcp;
use crate::store::Store;
use crate::text::Text;

fn parse(text: &str) -> Result<Document, String> {
    let mut document = Document::new(Text::Memory(text.into()));
    let mut result = Ok(());
    let lines = Text::Memory(text.into());
    _ = lines.lines(0..u64::MAX, |at, line| result = result.clone().and_then(|()| document.add(at, line)));
    result.map(|()| document)
}

/// A statement that owns its words.
#[derive(Debug, Clone, PartialEq)]
struct Product {
    name: String,
    takes: Vec<String>,
    gives: Vec<String>,
    cost: u64,
}

fn products(document: &Document) -> Vec<Product> {
    let owned = |words: &[&str]| words.iter().map(|word| word.to_string()).collect();
    let mut products = Vec::new();
    let look = |s: &Statement, _: usize| {
        if s.kind == "product" && !s.retracted {
            let (takes, gives) = (owned(&s.takes), owned(&s.gives));
            products.push(Product { name: s.name.into(), takes, gives, cost: s.cost.unwrap() });
        }
    };
    document.each(look).unwrap();
    products
}

fn plan(document: &Document, has: &[String], wants: &[String]) -> Result<Plan, Vec<String>> {
    let need = Statement {
        has: has.iter().map(String::as_str).collect(),
        wants: wants.iter().map(String::as_str).collect(),
        ..Statement::default()
    };
    document.plan(&need)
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
fn random_market(dice: &mut Dice) -> String {
    let mut text = String::new();
    for product in 0..1 + dice.roll(9) {
        let (takes, gives, cost) = (dice.things(3).join(" "), dice.things(2).join(" "), dice.roll(5));
        text += &format!("product p{product} by x takes {takes} gives {gives} cost={cost}\n");
    }
    text
}

/// The cheapest cost of each thing, by trying every product until nothing changes.
fn slow_costs(products: &[Product], has: &[String]) -> HashMap<String, u64> {
    let mut costs: HashMap<String, u64> = has.iter().map(|thing| (thing.clone(), 0)).collect();
    loop {
        let before = costs.clone();
        for product in products {
            let mut takes = product.takes.clone();
            takes.sort();
            takes.dedup();
            if let Some(sum) = takes.iter().map(|thing| costs.get(thing)).sum::<Option<u64>>() {
                for thing in &product.gives {
                    let cost = costs.entry(thing.clone()).or_insert(u64::MAX);
                    *cost = (*cost).min(sum + product.cost);
                }
            }
        }
        if costs == before {
            return costs;
        }
    }
}

/// Every statement, with its line.
fn everything(document: &Document) -> Vec<String> {
    let mut all = Vec::new();
    document.each(|s, line| all.push(format!("{line} {s:?}"))).unwrap();
    all
}

#[test]
fn lines_are_whole_wherever_the_buffer_ends() {
    for length in [1, 100, 65_534, 65_535, 65_536, 65_537, 200_000] {
        let long = "가".repeat(length);
        let text = format!("{long}\r\n\nlast {long}");
        let (mut lines, mut at) = (Vec::new(), Vec::new());
        let reader = Text::Memory(text.clone());
        let end = reader.lines(0..u64::MAX, |start, line| {
            lines.push(line.to_string());
            at.push(start);
        });
        assert_eq!(end.unwrap(), text.len() as u64);
        assert_eq!(lines, [long.clone(), String::new(), format!("last {long}")]);
        assert_eq!(reader.line(at[2]).unwrap(), lines[2]);
        assert_eq!(reader.word(at[2] + 5).unwrap(), long);
    }
}

#[test]
fn plans_work_and_agree_with_a_slow_search() {
    let mut dice = Dice(7);
    let mut solved = 0;
    for _ in 0..20_000 {
        let text = random_market(&mut dice);
        let gone = ["p0", "p3"].map(|gone| (text.contains(&format!("product {gone} ")) && dice.roll(3) == 0, gone));
        let gone: String =
            gone.iter().filter(|(gone, _)| *gone).map(|(_, gone)| format!("retract {gone} by x\n")).collect();
        let document = parse(&(text + &gone)).unwrap();
        let products = products(&document);
        let (has, wants) = (dice.things(2), dice.things(2));
        let costs = slow_costs(&products, &has);
        match plan(&document, &has, &wants) {
            Err(lacking) => {
                assert!(!lacking.is_empty());
                assert!(lacking.iter().all(|thing| !costs.contains_key(thing)), "{products:?} {has:?} {wants:?}");
            }
            Ok(plan) => {
                // Buying the products in this order works, and nothing is bought twice.
                let (mut owned, mut paid) = (has.clone(), 0);
                for (i, step) in plan.steps.iter().enumerate() {
                    let product = products.iter().find(|product| product.name == *step).expect("is sold");
                    assert!(!plan.steps[..i].contains(step), "{plan:?}");
                    assert!(product.takes.iter().all(|thing| owned.contains(thing)), "{products:?} {has:?} {plan:?}");
                    owned.extend(product.gives.clone());
                    paid += product.cost;
                }
                assert!(wants.iter().all(|thing| owned.contains(thing)), "{products:?} {has:?} {wants:?} {plan:?}");
                assert_eq!(paid, plan.cost);
                // For one thing the search is exact but for what is shared; it is never dearer.
                assert!(plan.cost <= wants.iter().map(|thing| costs[thing]).sum(), "{products:?} {wants:?} {plan:?}");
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
    let solved = |text: &str| plan(&parse(text).unwrap(), &[], &["x".into()]).is_ok();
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
    assert_eq!(plan(&document, &["t0".into()], &["t100000".into()]).unwrap().cost, 100_000);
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
    assert_eq!(everything(Store::new(path).read().unwrap()).len(), 200);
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
        let fresh = parse(text).map(|d| everything(&d)).ok();
        assert_eq!(kept.read().map(everything).ok(), fresh, "{text}");
    }
    std::fs::remove_file(&file).unwrap();
}
