//! Attacks on the language and the search. `lines` has those on files and the server.

use std::collections::HashMap;

use lines::{Document as _, Store, Text};

use crate::ask::TOOL;
use crate::lang::{Document, Statement};
use crate::market::Plan;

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
    let look = |products: &mut Vec<Product>, s: &Statement| {
        if s.kind == "product" && !s.retracted {
            let (takes, gives) = (owned(&s.takes), owned(&s.gives));
            products.push(Product { name: s.name.into(), takes, gives, cost: s.cost.unwrap() });
        }
    };
    document.search(&[], look).unwrap().into_iter().flatten().collect()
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
    let mut helped = |name: &str| TOOL.ask(&mut store, "uses", name).unwrap().matches("weekly-report").count();
    assert_eq!((helped("cheap-ocr"), helped("pdf-reader")), (1, 0));
}

#[test]
fn an_order_is_what_was_planned() {
    let mut store = Store::<Document>::new("examples/report.needs");
    let order = TOOL.ask(&mut store, "order", "weekly-report").unwrap();
    let offers: Vec<&str> = order.lines().filter(|line| !line.starts_with('#')).collect();
    assert_eq!(
        offers,
        [
            "offer weekly-report.mail-export scout 2 acme",
            "offer weekly-report.cheap-ocr scout 3 bora",
            "offer weekly-report.writer scout 5 chan",
        ]
    );
    assert!(TOOL.ask(&mut store, "order", "writer").is_err());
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
fn nobody_speaks_for_another() {
    let file = std::env::temp_dir().join(format!("needs-{}", std::process::id()));
    let (path, ours, theirs) = (file.to_str().unwrap(), file.with_extension("keys"), file.with_extension("eve"));
    let mut store = Store::<Document>::with_keys(path, ours.clone());
    store.key("ann").unwrap();
    store.add("need report by ann wants pdf \"Every week\"").unwrap();
    let mut eve = Store::<Document>::with_keys(path, theirs.clone());
    store.add(&eve.key("eve").unwrap().0).unwrap();
    assert!(eve.add("retract report by ann").is_err());
    assert!(eve.add("retract report by eve").is_err());
    eve.add("product p by eve gives pdf cost=1").unwrap();
    // The answers don't show signatures.
    assert!(TOOL.ask(&mut store, "why", "report").unwrap().contains(r#"text "Every week""#));
    assert!(TOOL.ask(&mut store, "solve", "report").unwrap().contains("buy [p]"));
    std::fs::remove_file(&file).unwrap();
    _ = [ours, theirs].map(|folder| std::fs::remove_dir_all(folder).unwrap());
}

#[test]
fn only_what_is_liked_is_bought() {
    let mut dice = Dice(3);
    let mut differ = 0;
    for _ in 0..8_000 {
        // Who said what last of each product, kept apart from the document.
        let market = random_market(&mut dice);
        let count = market.lines().count();
        let mut text = market.clone();
        let mut said: Vec<(usize, String, i64, bool)> = Vec::new();
        for i in 0..dice.roll(25) as usize {
            let (product, who) = (dice.roll(count as u64) as usize, ["x", "ann", "bob", "eve"][dice.roll(4) as usize]);
            if dice.roll(4) == 0
                && let Some(at) = (0..said.len()).find(|_| dice.roll(3) == 0).filter(|at| !said[*at].3)
            {
                text += &format!("retract s{at} by {}\n", said[at].1);
                said[at].3 = true;
            }
            let (line, worth) = match dice.roll(3) {
                0 => (format!("evidence s{i} by {who} about p{product} level=purchased"), 1),
                1 => (format!("complaint s{i} by {who} about p{product}"), -1),
                _ => (format!("evidence s{i} by {who} about p{product} level=confirmed"), 0),
            };
            text += &(line + "\n");
            said.push((product, who.into(), worth, false));
        }
        let score = |product: usize| -> i64 {
            let last = |who: &str| said.iter().rev().find(|s| s.0 == product && s.1 == who && s.2 != 0 && !s.3);
            ["ann", "bob", "eve"].iter().filter_map(|who| last(who)).map(|s| s.2).sum()
        };
        let least = dice.roll(3);
        let liked: String = market
            .lines()
            .enumerate()
            .filter(|(i, _)| score(*i) >= least as i64)
            .map(|(_, l)| format!("{l}\n"))
            .collect();
        let need = format!("need n by buyer has {} wants {}", dice.things(2).join(" "), dice.things(2).join(" "));
        let solve = |text: String| {
            let document = parse(&text).unwrap();
            document.get("n", |need, _| document.plan(need).map(|plan| (plan.steps, plan.cost))).unwrap()
        };
        let (all, some) = (solve(format!("{text}{need} liked={least}\n")), solve(format!("{liked}{need}\n")));
        assert_eq!(all, some, "{text}{need} liked={least}");
        differ += usize::from(some != solve(format!("{market}{need}\n")));
    }
    assert!(differ > 500, "{differ}");
}

/// What is kept for `why` and `count` against a look at every statement.
#[test]
fn what_is_kept_is_what_is_written() {
    let mut dice = Dice(7);
    let mut text = String::new();
    let mut about: Vec<Vec<String>> = Vec::new();
    let mut retracted = std::collections::BTreeSet::new();
    for i in 0..400 {
        let named: std::collections::BTreeSet<_> = (0..i.min(dice.roll(4))).map(|_| dice.roll(i)).collect();
        text += &format!(
            "need n{i} by a about {}\n",
            named.iter().map(|n| format!("n{n} n{n}")).collect::<Vec<_>>().join(" ")
        );
        named.iter().for_each(|target| about[*target as usize].push(format!("n{i}")));
        about.push(Vec::new());
        if dice.roll(5) == 0 {
            let wrong = dice.roll(i + 1);
            retracted.insert(wrong);
            text += &format!("retract n{wrong} by a\n");
        }
    }
    let text = text.replace("about \n", "\n");
    let document = parse(&text).unwrap();
    for (i, about) in about.iter().enumerate() {
        assert_eq!(document.about(&format!("n{i}"), |s| s.name.to_string()), *about);
    }
    let counted: u64 = document.counts().map(|(_, count)| count).sum();
    assert_eq!(counted, 400 - retracted.len() as u64);
    let found = document.search(&["n39".into()], |found: &mut Vec<String>, s| found.push(s.name.to_string())).unwrap();
    assert!(found.concat().contains(&"n39".to_string()) && found.concat().len() >= 11);
}

/// The gaps that are kept through many changes against those of a document that is read afresh, and the needs
/// that use a product against the plans of all needs.
#[test]
fn only_what_a_change_concerns_is_planned_again() {
    use lines::Document as _;
    let mut dice = Dice(11);
    for round in 0..150 {
        let mut text = String::new();
        let mut document = parse("").unwrap();
        let (mut names, mut products, mut needs) = (Vec::new(), Vec::new(), Vec::new());
        let things = 4 + dice.roll(12);
        for i in 0..60 {
            let mut some =
                |most| (0..dice.roll(most)).map(|_| format!("t{}", dice.roll(things))).collect::<Vec<_>>().join(" ");
            let (two, one) = (some(3), some(2));
            let line = match dice.roll(10) {
                0..4 => {
                    products.push(format!("n{i}"));
                    format!("product n{i} by m takes {two} gives {one} t{} cost={}", dice.roll(things), dice.roll(9))
                }
                4..8 => {
                    needs.push(format!("n{i}"));
                    let limits = ["", "cost<=6", "liked=1"][dice.roll(3) as usize];
                    format!("need n{i} by w has {two} wants {one} t{} {limits}", dice.roll(things))
                }
                8 if !products.is_empty() => {
                    let about = &products[dice.roll(products.len() as u64) as usize];
                    let kind = ["complaint", "evidence"][dice.roll(2) as usize];
                    format!(
                        "{kind} n{i} by {} about {about} level=executed",
                        ["w", "p0", "p1", "p2"][dice.roll(4) as usize]
                    )
                }
                _ if !names.is_empty() => {
                    let (name, by): &(String, &str) = &names[dice.roll(names.len() as u64) as usize];
                    format!("retract {name} by {by}")
                }
                _ => continue,
            };
            let by = line.split(" by ").nth(1).unwrap().split(' ').next().unwrap();
            if !line.starts_with("retract") {
                let by = ["m", "w", "p0", "p1", "p2"].into_iter().find(|known| *known == by).unwrap();
                names.push((format!("n{i}"), by));
            }
            let at = text.len() as u64;
            text += &format!("{line}\n");
            *document.text() = Text::Memory(text.clone());
            document.add(at, &line).unwrap();
            if dice.roll(4) == 0 {
                document.prepare("gaps").unwrap();
                let mut fresh = parse(&text).unwrap();
                fresh.prepare("gaps").unwrap();
                let gaps = |document: &Document| {
                    let gaps = document.gaps(1000, 1000);
                    let mut missing: Vec<_> = gaps.missing.into_iter().map(|m| (m.thing, m.waiting, m.needs)).collect();
                    missing.sort();
                    (gaps.missing_count, missing, gaps.too_dear_count, gaps.too_dear)
                };
                assert_eq!(gaps(&document), gaps(&fresh), "round {round}\n{text}");
            }
        }
        document.prepare("uses").unwrap();
        for product in &products {
            let users = needs.iter().filter(|need| {
                let used = document
                    .get(need, |s, _| !s.retracted && document.plan(s).is_ok_and(|plan| plan.steps.contains(product)));
                used.unwrap()
            });
            assert_eq!(
                document.uses(product, usize::MAX).1.iter().collect::<Vec<_>>(),
                users.collect::<Vec<_>>(),
                "{product}\n{text}"
            );
        }
    }
}

/// What a diff says against two documents that are read afresh, one without the statements and one with them.
#[test]
fn a_diff_is_the_difference_of_two_documents() {
    let path = std::env::temp_dir().join(format!("needs-diff-{}", std::process::id()));
    let mut dice = Dice(23);
    let (mut met, mut lost, mut moved) = (0, 0, 0);
    for _ in 0..400 {
        let mut things =
            |most| (0..dice.roll(most)).map(|_| format!("t{}", dice.roll(7))).collect::<Vec<_>>().join(" ");
        let takes: Vec<String> = (0..14).map(|_| things(3)).collect();
        let gives: Vec<String> = (0..14).map(|_| things(3)).collect();
        let product = |i: usize, dice: &mut Dice| {
            format!("product p{i} by m takes {} gives {} t{} cost={}\n", takes[i], gives[i], dice.roll(7), dice.roll(9))
        };
        let mut text: String = (0..8).map(|i| product(i, &mut dice)).collect();
        for i in 8..14 {
            let budget = ["", "cost<=7"][dice.roll(2) as usize];
            text += &format!("need n{i} by w has {} wants {} t{} {budget}\n", takes[i], gives[i], dice.roll(7));
        }
        let more = match dice.roll(3) {
            0 => format!("retract p{} by m\n", dice.roll(8)),
            1 => format!("{}need new by w wants t1\n", product(8, &mut dice)),
            _ => product(8, &mut dice) + &product(9, &mut dice),
        };
        // (the last line may have no end)
        let written = if dice.roll(2) == 0 { text.trim_end() } else { &text };
        std::fs::write(&path, written).unwrap();
        let mut store = lines::Store::with_keys(path.to_str().unwrap(), "none".into());
        let document: Document = store.suppose("diff", &more).unwrap();
        let mut said: Vec<_> = document.changed().into_iter().map(|c| (c.need, c.met, c.too_dear)).collect();
        said.sort();

        let plan = |text: &str, need: &str| {
            let document = parse(text).unwrap();
            let plan =
                |s: &Statement, _| document.plan(s).map(|plan| (plan.cost, s.budget.is_none_or(|b| plan.cost <= b)));
            document.get(need, plan)
        };
        let mut wanted = Vec::new();
        for need in (8..14).map(|i| format!("n{i}")).chain(["new".to_string()]) {
            let (before, after) = (plan(&text, &need), plan(&format!("{text}{more}"), &need));
            let cost = |plan: &Option<Result<(u64, bool), Vec<String>>>, fits: bool| match plan {
                Some(Ok((cost, is_met))) if *is_met == fits => Some(*cost),
                _ => None,
            };
            let lacks = |plan: &Option<Result<_, Vec<String>>>| match plan {
                Some(Err(lacking)) => lacking.iter().collect::<std::collections::BTreeSet<_>>().len(),
                _ => 0,
            };
            let both = [cost(&before, true), cost(&after, true)];
            if both[0] != both[1] || lacks(&before) != lacks(&after) || before.is_none() && after.is_some() {
                met += usize::from(both[0].is_none() && both[1].is_some());
                lost += usize::from(both[0].is_some() && both[1].is_none());
                moved += usize::from(both[0].is_some() && both[1].is_some());
                wanted.push((need, both, cost(&after, false)));
            }
        }
        wanted.sort();
        assert_eq!(said, wanted, "{text}{more}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), written);
        assert!(store.read().unwrap().get("new", |_, _| ()).is_none(), "nothing is kept");
    }
    std::fs::remove_file(path).unwrap();
    assert!(met > 50 && lost > 10 && moved > 10, "{met} {lost} {moved}");
}

#[test]
fn nobody_buys_again_what_they_complained_about() {
    let text = "product bad by m gives x cost=1\nproduct good by g gives x cost=5\nneed n by ann wants x\nneed k by kim wants x\n";
    let complaint = "complaint c by ann about bad \"It never came\"\n";
    let steps = |text: &str, need: &str| {
        let document = parse(text).unwrap();
        document.get(need, |need, _| document.plan(need).unwrap().steps).unwrap()
    };
    assert_eq!(steps(text, "n"), ["bad"]);
    let text = format!("{text}{complaint}");
    assert_eq!(steps(&text, "n"), ["good"]);
    assert_eq!(steps(&text, "k"), ["bad"], "what others say counts only for those who ask for it");
    assert_eq!(steps(&format!("{text}retract c by ann\n"), "n"), ["bad"]);
    assert_eq!(steps(&format!("{text}evidence e by ann about bad level=purchased\n"), "n"), ["bad"], "the last word");
}
