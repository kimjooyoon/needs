use std::collections::HashMap;

#[path = "tests_budget.rs"]
mod budget;
#[path = "tests_bundles.rs"]
mod bundles;
#[path = "tests_costs.rs"]
mod costs;
#[path = "tests_pricing.rs"]
mod pricing;
#[path = "tests_selected.rs"]
mod selected;
#[path = "tests_simulations.rs"]
mod simulations;
#[path = "tests_statements.rs"]
mod statements;
#[path = "tests_storage.rs"]
mod storage;

use lines::dice::{Dice, rounds};
use lines::{Document as _, Store, Text};

use crate::ask::TOOL;
use crate::lang::{Document, Statement};
use crate::market::Plan;
use crate::{Held, Known, offers};

pub static LOOKED: [std::sync::atomic::AtomicUsize; 2] = [const { std::sync::atomic::AtomicUsize::new(0) }; 2];

fn parse(text: &str) -> Result<Document, String> {
    let text = || Text::Memory(format!("{text}\n"));
    let mut document = Document::new(text());
    let mut result = Ok(());
    let lines = text();
    _ = lines.lines(0..u64::MAX, |at, line| result = result.clone().and_then(|()| document.add(at, line)));
    result.map(|()| document)
}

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

fn things(dice: &mut Dice, most: u64) -> Vec<String> {
    (0..dice.roll(most + 1)).map(|_| format!("t{}", dice.roll(7))).collect()
}

fn random_market(dice: &mut Dice) -> String {
    let mut text = String::new();
    for product in 0..1 + dice.roll(9) {
        let (takes, gives, cost) = (things(dice, 3).join(" "), things(dice, 2).join(" "), dice.roll(5));
        text += &format!("product p{product} by x takes {takes} gives {gives} cost={cost}\n");
    }
    text
}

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

fn ask(store: &mut Store<Document>, question: &str, argument: &str) -> Result<String, String> {
    if question != "order" {
        return TOOL.ask(store, question, argument);
    }
    let lines = offers(store.read()?, argument, &Held::default(), &Known::default(), |_| true, |_, _| None)?;
    Ok(lines.join("\n"))
}

fn cheapest(products: &[Product], has: &[String], wants: &[String]) -> Option<u64> {
    let bits = |things: &[String]| things.iter().fold(0u32, |all, thing| all | 1 << thing[1..].parse::<u32>().unwrap());
    let rows: Vec<_> = products.iter().map(|p| (bits(&p.takes), bits(&p.gives), p.cost)).collect();
    let (has, wants) = (bits(has), bits(wants));
    let price = |set: &u32| (0..rows.len()).filter(|i| set >> i & 1 != 0).map(|i| rows[i].2).sum();
    let works = |set: &u32| {
        let mut owned = has;
        for _ in 0..rows.len() {
            for (i, (takes, gives, _)) in rows.iter().enumerate() {
                if set >> i & 1 != 0 && takes & !owned == 0 {
                    owned |= gives;
                }
            }
        }
        wants & !owned == 0
    };
    (0..1u32 << rows.len()).filter(works).map(|set| price(&set)).min()
}

fn append(document: &mut Document, lines: &str) {
    for line in lines.lines() {
        let Text::Memory(text) = document.text() else { unreachable!() };
        let at = text.len() as u64;
        text.push_str(line);
        text.push('\n');
        document.add(at, line).unwrap();
    }
}

const CASE: &str = "NEEDS_CASE";

fn apart(test: &str, cases: &[String], run: impl Fn(&str)) {
    if let Ok(case) = std::env::var(CASE) {
        run(&case);
        let mut usage = unsafe { std::mem::zeroed::<libc::rusage>() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        let unit = if cfg!(target_os = "macos") { 1.0 } else { 1024.0 };
        println!("measured {case}.rss {:.1} MB", usage.ru_maxrss as f64 * unit / 1e6);
        return;
    }
    for case in cases {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        let done =
            child.args([&format!("tests::{test}"), "--exact", "--ignored", "--nocapture"]).env(CASE, case).output();
        let done = done.unwrap();
        assert!(done.status.success(), "{case}: {}", String::from_utf8_lossy(&done.stderr));
        for line in String::from_utf8_lossy(&done.stdout).lines() {
            if let Some(at) =
                line.find("measured ").or(line.find("answered ")).filter(|_| !line.starts_with("test result"))
            {
                println!("{}", &line[at..]);
            }
        }
    }
}

fn timed<T>(times: &mut Vec<f64>, run: impl FnOnce() -> T) -> T {
    let start = std::time::Instant::now();
    let done = run();
    times.push(start.elapsed().as_secs_f64() * 1e3);
    done
}

fn percentiles(name: &str, mut times: Vec<f64>) {
    times.sort_by(f64::total_cmp);
    let at = |percent: usize| times[(times.len() * percent).div_ceil(100) - 1];
    println!("measured {name}.p50 {:.3} ms", at(50));
    println!("measured {name}.p95 {:.3} ms", at(95));
}

const RUNS: usize = 20;

#[test]
#[ignore = "a measurement"]
fn the_cost_of_a_change() {
    let sizes = [5_000, 50_000, 500_000];
    let cases: Vec<_> =
        sizes.iter().flat_map(|n| [0, 1, 10, 50, 100].map(|share| format!("change.{n}.{share}"))).collect();
    apart("the_cost_of_a_change", &cases, |case| {
        let numbers: Vec<usize> = case.split('.').skip(1).map(|n| n.parse().unwrap()).collect();
        let [count, share] = numbers[..] else { unreachable!() };
        let mut dice = Dice(5);
        let mut text: String = (0..2_000)
            .map(|i| format!("product p{i} by m{i} gives t{} cost={}\n", i % 300, 5 + dice.roll(60)))
            .collect();
        text += "product first by m gives hit cost=900\n";
        for i in 0..count {
            let wants = if i % 100 < share { "hit".into() } else { format!("t{}", dice.roll(300)) };
            text += &format!("need n{i} by w{i} wants {wants} t{} cost<=500\n", dice.roll(300));
        }
        let mut build = Vec::new();
        let mut document = timed(&mut build, || parse(&text).unwrap());
        println!("measured {case}.build {:.1} ms", build[0]);
        println!("measured {case}.index {} bytes", document.index_bytes());
        document.prepare("gaps").unwrap();
        let (mut open, mut scan, mut diff, mut seen) = (Vec::new(), Vec::new(), Vec::new(), (0, 0, 0));
        for run in 0..RUNS {
            append(&mut document, &format!("product c{run} by m gives hit cost={}\n", 800 - 20 * run));
            let (candidates, opened, scanned, times) = document.opened();
            assert_eq!(opened, scanned);
            open.push(times[0].as_secs_f64() * 1e3);
            scan.push(times[1].as_secs_f64() * 1e3);
            timed(&mut diff, || document.prepare("diff").unwrap());
            seen = (candidates.unwrap_or(count), opened.len(), document.changed().len());
            assert_eq!(seen.1, count * share / 100);
        }
        println!("answered {case}: looked at, planned again, told = {}, {}, {}", seen.0, seen.1, seen.2);
        percentiles(&format!("{case}.open"), open);
        percentiles(&format!("{case}.scan"), scan);
        percentiles(&format!("{case}.diff"), diff);
    });
}

#[test]
#[ignore = "a measurement"]
fn the_size_of_what_is_kept() {
    let cases = [5_000, 50_000, 500_000].map(|count| format!("kept.{count}"));
    apart("the_size_of_what_is_kept", &cases, |case| {
        let count: usize = case.split('.').nth(1).unwrap().parse().unwrap();
        let folder = std::env::temp_dir().join(format!("needs-kept-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("market.needs");
        let mut text: String = (0..2_000).map(|i| format!("product p{i} by m gives t{} cost=5\n", i % 300)).collect();
        text += &(0..count).map(|i| format!("need n{i} by w{i} wants t{} t{}\n", i % 300, i % 299)).collect::<String>();
        std::fs::write(&file, &text).unwrap();
        let mut store =
            Store::<Document>::with_keys(file.to_str().unwrap(), folder.join("keys")).with_cache(folder.join("cache"));
        TOOL.ask(&mut store, "gaps", "").unwrap();
        let sizes =
            std::fs::read_dir(folder.join("cache")).unwrap().map(|file| file.unwrap().metadata().unwrap().len());
        println!("measured {case}.text {} bytes", text.len());
        println!("measured {case}.snapshot {} bytes", sizes.sum::<u64>());
        std::fs::remove_dir_all(folder).unwrap();
    });
}

#[test]
#[ignore = "a measurement"]
fn the_cost_of_bundles() {
    let shares = [0, 1, 50];
    let mut cases: Vec<_> =
        shares.iter().flat_map(|n| ["one", "many"].map(|more| format!("bundles.{n}.{more}"))).collect();
    cases.extend(["single.0.one", "sparse.5.one"].map(String::from));
    apart("the_cost_of_bundles", &cases, |case| {
        let words: Vec<_> = case.split('.').collect();
        let share: u64 = words[1].parse().unwrap();
        let (products, kinds, wanted, chained, budget) = match words[0] {
            "bundles" => (2_000, 300, 2, 0, 20),
            "single" => (2_000, 300, 1, 50, 8),
            _ => (40_000, 20_000, 3, 50, 100),
        };
        let mut dice = Dice(11);
        let product = |dice: &mut Dice, name: String, cost: u64| {
            let mut some =
                |percent| if dice.roll(100) < percent { format!("t{}", dice.roll(kinds)) } else { String::new() };
            let (takes, more, gives) = (some(chained), some(share), some(100));
            let takes = if takes.is_empty() { takes } else { format!("takes {takes}") };
            format!("product {name} by m {takes} gives {gives} {more} cost={cost}\n")
        };
        let mut text = String::new();
        for i in 0..products {
            let cost = 5 + dice.roll(60);
            text += &product(&mut dice, format!("p{i}"), cost);
        }
        for i in 0..5_000 {
            let wants: Vec<_> = (0..wanted).map(|_| format!("t{}", dice.roll(kinds))).collect();
            text += &format!("need n{i} by w{i} wants {} cost<={budget}\n", wants.join(" "));
        }
        let more: String = (0..if words[2] == "one" { 1 } else { 200 })
            .map(|i| {
                let [a, b] = [(); 2].map(|()| dice.roll(kinds));
                format!("product new{i} by m gives t{a} t{b} cost=6\n")
            })
            .collect();
        let looked = || LOOKED.each_ref().map(|count| count.swap(0, std::sync::atomic::Ordering::Relaxed));
        let (mut gaps, mut diff) = (Vec::new(), Vec::new());
        for run in 0..RUNS {
            let mut document = parse(&text).unwrap();
            looked();
            timed(&mut gaps, || document.prepare("gaps").unwrap());
            let looks = looked();
            append(&mut document, &more);
            let opened = document.opened();
            timed(&mut diff, || document.prepare("diff").unwrap());
            if run == 0 {
                println!("measured {case}.looks {} looks", looks[0]);
                println!("measured {case}.given_up {} needs", looks[1]);
                println!(
                    "answered {case}: looked at, planned again, told = {:?}, {}, {}",
                    opened.0,
                    opened.1.len(),
                    document.changed().len()
                );
            }
        }
        percentiles(&format!("{case}.gaps"), gaps);
        percentiles(&format!("{case}.diff"), diff);
    });
}

#[test]
#[ignore = "a measurement"]
fn the_cost_of_find() {
    let cases = [10_000, 100_000].map(|rows| format!("find.{rows}"));
    apart("the_cost_of_find", &cases, |case| {
        let rows: u64 = case.split('.').nth(1).unwrap().parse().unwrap();
        let path = std::env::temp_dir().join(format!("needs-find-{}", std::process::id()));
        let line = |i: u64| {
            let who = ["ann", "bob", "cy"][(i % 3) as usize];
            match i % 4 {
                0 => format!("product p{i} by {who} gives t{} cost={}\n", i % 300, i % 50),
                1 => format!("need n{i} by {who} wants t{} cost<={} every={}\n", i % 300, i / 4 % 10, 1 + i / 4 % 30),
                2 => format!("need n{i} by {who} wants t{} liked={}\n", i % 300, i / 4 % 7),
                _ => format!("goal g{i} by {who} \"every=7 cost<=4\"\n"),
            }
        };
        std::fs::write(&path, (0..rows).map(line).collect::<String>()).unwrap();
        let mut store = Store::with_keys(path.to_str().unwrap(), "none".into());
        ask(&mut store, "find", "nothing-has-this").unwrap();
        for (name, words) in [("words", "ann need"), ("field", "@every=7"), ("both", "bob need @every=7 @budget=6")] {
            let (mut times, mut said) = (Vec::new(), String::new());
            for _ in 0..RUNS {
                said = timed(&mut times, || ask(&mut store, "find", words).unwrap());
            }
            println!("answered {case}.{name} = {}", said.split(',').next().unwrap());
            println!("measured {case}.{name}.answer {} bytes", said.len());
            percentiles(&format!("{case}.{name}"), times);
        }
        std::fs::remove_file(path).unwrap();
    });
}
