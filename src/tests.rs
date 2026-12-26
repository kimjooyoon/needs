use std::collections::HashMap;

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

const PLAN_ROUNDS: u64 = 20_000;

fn plan_round(_: u64, dice: &mut Dice) -> [u64; 1] {
    let mut solved = 0;
    let text = random_market(dice);
    let gone = ["p0", "p3"].map(|gone| (text.contains(&format!("product {gone} ")) && dice.roll(3) == 0, gone));
    let gone: String =
        gone.iter().filter(|(gone, _)| *gone).map(|(_, gone)| format!("retract {gone} by x\n")).collect();
    let document = parse(&(text + &gone)).unwrap();
    let products = products(&document);
    let (has, wants) = (things(dice, 2), things(dice, 2));
    let costs = slow_costs(&products, &has);
    match plan(&document, &has, &wants) {
        Err(lacking) => {
            assert!(!lacking.is_empty());
            assert!(lacking.iter().all(|thing| !costs.contains_key(thing)), "{products:?} {has:?} {wants:?}");
        }
        Ok(plan) => {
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
            assert!(plan.cost <= wants.iter().map(|thing| costs[thing]).sum(), "{products:?} {wants:?} {plan:?}");
            solved += u64::from(!plan.steps.is_empty());
        }
    }
    [solved]
}

#[test]
#[ignore]
fn replay_plan_round() {
    lines::dice::replay("NEEDS_ROUND", PLAN_ROUNDS, plan_round);
}

#[test]
fn plans_work_and_agree_with_a_slow_search() {
    let [solved] = rounds(PLAN_ROUNDS, plan_round);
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
fn demand_is_counted_in_people() {
    let mut text: String = (0..30).map(|i| format!("need fake{i} by mal wants junk junk\n")).collect();
    text += "need a by ann wants pdf\nneed b by bob has pen pen wants pen pdf\nneed c by cy wants pen\nneed d by dee wants pen\n";
    let mut document = parse(&text).unwrap();
    lines::Document::prepare(&mut document, "gaps").unwrap();
    let gaps = document.gaps(2, 2);
    let missing: Vec<_> = gaps.missing.iter().map(|m| (&*m.thing, m.people, m.needs.join(" "))).collect();
    assert_eq!(missing, [("pdf", 2, "a b".to_string()), ("pen", 2, "c d".into())]);
    assert_eq!(document.gaps(9, 9).missing[2].people, 1);
}

#[test]
fn a_cheap_product_stops_no_order() {
    let mut text =
        "product bad.one by mal gives x cost=1\nproduct lie by mal gives y\nproduct own by ann gives z\n".to_string();
    text += "product good by bob gives x cost=5\nproduct real by bob gives y cost=9\nneed n by ann wants x y z\n";
    let order = |more: &str| {
        offers(
            &parse(&format!("{text}{more}")).unwrap(),
            "n",
            &Held::default(),
            &Known::default(),
            |_| true,
            |_, _| None,
        )
        .unwrap()
    };
    let complaint = "add complaint n.lie by ann about lie";
    let said = order("");
    assert!(said.contains(&"offer n.good ann 5 bob".to_string()) && said.contains(&"# own is ann's own".to_string()));
    assert_eq!(
        said.iter().filter(|line| line.starts_with(&format!("# {complaint} # only if mal"))).count(),
        1,
        "{said:?}"
    );
    assert!(order("goal n.lie by mal").concat().contains("add complaint n.lie.1 by ann"), "somebody took the name");
    assert!(order(&format!("{} # it never came", &complaint[4..])).contains(&"offer n.real ann 9 bob".to_string()));
    let content = order("evidence e by ann about lie level=executed");
    assert!(content.contains(&"# lie of mal costs nothing".to_string()), "{content:?}");
}

#[test]
fn a_snapshot_forgets_nothing() {
    let folder = std::env::temp_dir().join(format!("needs-snapshot-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("market.needs");
    let mut dice = Dice(5);
    let mut line = |i: u64| {
        if (9_990..10_010).contains(&i) {
            return format!("need n{i} by w{} has t4 wants t7 gone1 cost<=9", i % 9);
        }
        let (a, b, about) = (dice.roll(300), dice.roll(300), dice.roll(i.max(1)));
        match dice.roll(if i > 100 { 8 } else { 4 }) {
            0 | 1 => format!("need n{i} by w{} has t{a} wants t{b} gone{} cost<=9", dice.roll(9), a % 40),
            2 | 3 => format!("product n{i} by m takes t{a} gives t{b} cost={}", dice.roll(9)),
            4 => format!("product n{i} by m gives gone{} cost={}", b % 20, dice.roll(9)),
            5 => format!("complaint n{i} by w{} about n{about}", dice.roll(9)),
            6 => format!("evidence n{i} by w{} about n{about} level=executed", dice.roll(9)),
            _ => format!("goal n{i} by w1 from n{about}"),
        }
    };
    let first: String = (0..10_000).map(|i| line(i) + "\n").collect();
    let more: Vec<String> = (10_000..10_200).map(line).collect();
    std::fs::write(&file, first).unwrap();
    let open = || Store::<Document>::with_keys(file.to_str().unwrap(), folder.join("keys"));
    let cached = || open().with_cache(folder.join("cache"));
    _ = TOOL.ask(&mut cached(), "gaps", "").unwrap();
    assert!(std::fs::read_dir(folder.join("cache")).unwrap().count() > 0);
    for more in ["", &more.join("\n")] {
        if !more.is_empty() {
            cached().add(more).unwrap();
        }
        let (mut kept, mut fresh) = (cached(), open());
        assert_eq!(TOOL.ask(&mut kept, "gaps", ""), TOOL.ask(&mut fresh, "gaps", ""));
        for at in (0..10_200).step_by(97) {
            for question in ["order", "why"] {
                let [kept, fresh] = [&mut kept, &mut fresh].map(|store| ask(store, question, &format!("n{at}")));
                assert_eq!(kept, fresh, "{question} n{at}");
            }
        }
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn an_order_is_what_was_planned() {
    let mut store = Store::<Document>::new("examples/report.needs");
    let order = ask(&mut store, "order", "weekly-report").unwrap();
    let offers: Vec<&str> = order.lines().filter(|line| !line.starts_with('#')).collect();
    assert_eq!(
        offers,
        [
            "offer weekly-report.mail-export scout 2 acme",
            "offer weekly-report.cheap-ocr scout 3 bora",
            "offer weekly-report.writer scout 5 chan",
        ]
    );
    assert!(ask(&mut store, "order", "writer").is_err());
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
    _ = std::fs::remove_file(&file);
    let mut store = Store::<Document>::with_keys(path, ours.clone());
    store.key("ann").unwrap();
    store.add("need report by ann wants pdf \"Every week\"").unwrap();
    let mut eve = Store::<Document>::with_keys(path, theirs.clone());
    store.add(&eve.key("eve").unwrap().0).unwrap();
    assert!(eve.add("retract report by ann").is_err());
    assert!(eve.add("retract report by eve").is_err());
    eve.add("product p by eve gives pdf cost=1").unwrap();
    assert!(TOOL.data(&mut store, "why", "report").unwrap().contains(r#""text":"Every week""#));
    assert!(ask(&mut store, "order", "report").unwrap().contains("offer report.p "));
    std::fs::remove_file(&file).unwrap();
    _ = [ours, theirs].map(|folder| std::fs::remove_dir_all(folder).unwrap());
}

#[test]
fn only_what_is_liked_is_bought() {
    let [differ] = rounds(8_000, |_, dice| {
        let market = random_market(dice);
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
            let last = |who: &str| said.iter().rev().find(|s| s.0 == product && s.1 == who && s.2 != 0);
            ["ann", "bob", "eve"].iter().filter_map(|who| last(who)).filter(|s| !s.3).map(|s| s.2).sum()
        };
        let least = dice.roll(3);
        let liked: String = market
            .lines()
            .enumerate()
            .filter(|(i, _)| score(*i) >= least as i64)
            .map(|(_, l)| format!("{l}\n"))
            .collect();
        let need = format!("need n by buyer has {} wants {}", things(dice, 2).join(" "), things(dice, 2).join(" "));
        let solve = |text: String| {
            let document = parse(&text).unwrap();
            document.get("n", |need, _| document.plan(need).map(|plan| (plan.steps, plan.cost))).unwrap()
        };
        let (all, some) = (solve(format!("{text}{need} liked={least}\n")), solve(format!("{liked}{need}\n")));
        assert_eq!(all, some, "{text}{need} liked={least}");
        [u64::from(some != solve(format!("{market}{need}\n")))]
    });
    assert!(differ > 500, "{differ}");
}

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
        let last = about[about.len().saturating_sub(2)..].to_vec();
        assert_eq!(document.about(&format!("n{i}"), 2, |s| s.name.to_string()), (about.len(), last));
    }
    let found = document.search(&["n39".into()], |found: &mut Vec<String>, s| found.push(s.name.to_string())).unwrap();
    assert!(found.concat().contains(&"n39".to_string()) && found.concat().len() >= 11);
}

#[test]
fn only_what_a_change_concerns_is_planned_again() {
    use lines::Document as _;
    rounds(150, |round, dice| {
        let mut text = String::new();
        let mut document = parse("").unwrap();
        let (mut names, mut products, mut needs) = (Vec::new(), Vec::new(), Vec::new());
        let things = 4 + dice.roll(12);
        for i in 0..60 {
            let mut some =
                |most| (0..dice.roll(most)).map(|_| format!("t{}", dice.roll(things))).collect::<Vec<_>>().join(" ");
            let (two, one) = (some(3), some(4));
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
                    let mut missing: Vec<_> = gaps.missing.into_iter().map(|m| (m.thing, m.people, m.needs)).collect();
                    missing.sort();
                    (gaps.missing_count, missing, gaps.too_dear_count, gaps.too_dear)
                };
                assert_eq!(gaps(&document), gaps(&fresh), "round {round}\n{text}");
            }
        }
        []
    });
}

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
        std::fs::write(&path, &text).unwrap();
        let mut store = lines::Store::with_keys(path.to_str().unwrap(), "none".into());
        let document: Document = store.suppose("diff", &more).unwrap();
        let mut said: Vec<_> = document.changed().into_iter().map(|c| (c.need, c.met, c.too_dear, c.lacks)).collect();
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
            let both = [&before, &after].map(|plan| cost(plan, true));
            let dear = [&before, &after].map(|plan| cost(plan, false));
            let lack = [&before, &after].map(lacks);
            if both[0] != both[1] || dear[0] != dear[1] || lack[0] != lack[1] || before.is_none() && after.is_some() {
                met += usize::from(both[0].is_none() && both[1].is_some());
                lost += usize::from(both[0].is_some() && both[1].is_none());
                moved += usize::from(both[0].is_some() && both[1].is_some());
                wanted.push((need, both, dear, lack));
            }
        }
        wanted.sort();
        assert_eq!(said, wanted, "{text}{more}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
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

#[test]
fn the_answers_of_a_small_market() {
    let file = std::env::temp_dir().join(format!("needs-small-{}", std::process::id()));
    let text = r#"
product a by ann gives x cost=5
product b by bob takes x gives y cost=3
product c by cy takes w gives v cost=1
need one by joe wants y cost<=8
need two by joe wants y cost<=7
need three by kim wants v u
need four by kim wants x
evidence e by joe about a level=executed "It came"
evidence e2 by kim about a level=executed
complaint k by lee about a "Late"
goal g by joe from one about two "Read PDF files"
goal h by joe from g one
goal gone by joe
retract gone by joe
need old by joe wants x
retract old by joe
"#;
    std::fs::write(&file, format!("{}\n", text.trim_start())).unwrap();
    let mut store = Store::<Document>::with_keys(file.to_str().unwrap(), "none".into());
    let g = r#"by joe, kind goal, level claimed, name g, text "Read PDF files""#;
    for (question, argument, wanted) in [
        ("order", "a", "error: a is a product, not a need"),
        ("order", "old", "error: old is retracted"),
        ("order", "nobody", "error: nothing is called nobody; try `find`"),
        (
            "gaps",
            "",
            "missing [needs nobody_makes people: [three] v 1; [three] u 1], missing_count 2, too_dear [(budget 7, cost 8, need two)], too_dear_count 1",
        ),
        (
            "why",
            "h",
            "comes_from [budget by kind level name text wants: 8 joe need claimed one - [y]; - joe goal claimed g \"Read PDF files\" -], statement (by joe, kind goal, level claimed, name h)",
        ),
        (
            "why",
            "two",
            &format!(
                "said_about_it [({g})], statement (budget 7, by joe, kind need, level claimed, name two, wants [y])"
            ),
        ),
        ("find", "joe pdf", &format!("count 1, found [({g})]")),
        ("find", "nosuch", "count 0"),
        (
            "diff",
            "product d by dan gives x cost=1\nproduct w by dan gives u cost=9",
            "cheaper (count 2, first [need now was: one 4 8; four 1 5]), closer (count 1, first [(lacks 1, need three)]), meets (count 1, first [(budget 7, cost 4, need two)]), saves 8",
        ),
        (
            "diff",
            "retract a by ann\nproduct d by dan gives x cost=6",
            "dearer (count 1, first [(need four, now 6, was 5)]), loses (count 1, first [(cost 8, need one)]), saves -1, too_dear (count 2, first [budget cost need was: 8 9 one -; 7 9 two 8])",
        ),
        ("diff", "product f by dan gives y cost=9", "nothing"),
        ("order", "one", "# one of joe: 2 products, cost 8\noffer one.a joe 5 ann\noffer one.b joe 3 bob"),
        ("order", "two", "error: this costs 8, and joe has 7 for it"),
        ("order", "three", "error: nobody makes v, u"),
    ] {
        let said = ask(&mut store, question, argument).unwrap_or_else(|error| format!("error: {error}"));
        assert_eq!(said, wanted, "{question} {argument}");
    }
    let error = offers(
        &parse(text).unwrap(),
        "one",
        &Held::default(),
        &Known::default(),
        |product| product.by != "ann",
        |_, _| None,
    )
    .unwrap_err();
    assert_eq!(error, "nobody who could take an offer now makes y");
    let only_own = format!("{text}product mine by ann gives z cost=3\nneed z by ann wants z");
    let said =
        offers(&parse(&only_own).unwrap(), "z", &Held::default(), &Known::default(), |_| false, |_, _| None).unwrap();
    assert_eq!(said[1], "# mine is ann's own", "nobody has to be able to take it");
    let lacking = |count: u64| {
        let text = format!("need n by ann wants {}", (0..count).map(|i| format!("t{i} ")).collect::<String>());
        offers(&parse(&text).unwrap(), "n", &Held::default(), &Known::default(), |_| true, |_, _| None).unwrap_err()
    };
    assert!(lacking(20).ends_with("t19") && lacking(21).ends_with("t19 and more"));
    let held = Held { gives: vec!["x".into()], takes: vec!["u".into()], cost: 5 };
    assert_eq!(
        offers(&parse(text).unwrap(), "one", &held, &Known::default(), |_| true, |_, _| None).unwrap_err(),
        "nobody makes u"
    );
    let held = Held { takes: Vec::new(), cost: 6, ..held };
    let error = offers(&parse(text).unwrap(), "one", &held, &Known::default(), |_| true, |_, _| None).unwrap_err();
    assert_eq!(error, "this costs 9, and joe has 8 for it");
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn the_last_word_counts() {
    let said = "product p by mal gives x cost=3\nevidence a by u1 about p level=purchased\n\
                evidence b by u2 about p level=purchased\ncomplaint c by u3 about p\n\
                evidence d by u4 about p level=purchased\ncomplaint e by u4 about p\nretract e by u4\n";
    let is_bought = |more: &str, liked: u64, praise: Option<i64>| {
        let document = parse(&format!("{said}{more}need n by ann wants x liked={liked}\n")).unwrap();
        assert!(document.gaps(5, 1).missing.is_empty(), "whatever is said, the product is there");
        let order = offers(&document, "n", &Held::default(), &Known::default(), |_| true, |_, _| praise).is_ok();
        assert!(praise.is_some() || order == document.get("n", |need, _| document.plan(need).is_ok()).unwrap());
        order
    };
    for (praise, score) in [(None, 1), (Some(1), 1), (Some(0), 0)] {
        assert!(is_bought("", score, praise) && !is_bought("", score + 1, praise), "{praise:?}");
    }
    assert!(!is_bought("", 0, Some(-1)));
    let broken = "complaint f by u1 about p\nretract d by u4\n";
    assert!(!is_bought(broken, 0, None) && is_bought(broken, 0, Some(0)));
    let document = parse(&format!("{said}retract a by u1\n")).unwrap();
    assert_eq!(
        ["u1", "u2", "u3", "u4", "u5"].map(|who| document.says(who, "p")),
        [None, Some(true), Some(false), None, None]
    );
    assert_eq!((document.against("p"), document.against("q")), (1, 0));
}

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

#[test]
fn whatever_fits_the_budget_is_found() {
    let [dear] = rounds(8_000, |_, dice| {
        let mut text = random_market(dice);
        for i in 0..dice.roll(6) {
            let (takes, gives, cost) = (things(dice, 1).join(" "), things(dice, 3).join(" "), 1 + dice.roll(6));
            text += &format!("product q{i} by x takes {takes} gives t{} {gives} cost={cost}\n", dice.roll(7));
        }
        let document = parse(&text).unwrap();
        let (products, has, wants) = (products(&document), things(dice, 1), things(dice, 5));
        let Some(least) = cheapest(&products, &has, &wants) else { return [0] };
        let plan = |budget| {
            let need = Statement {
                has: has.iter().map(String::as_str).collect(),
                wants: wants.iter().map(String::as_str).collect(),
                budget,
                ..Statement::default()
            };
            document.plan(&need).unwrap().cost
        };
        let found = plan(Some(least));
        assert_eq!(found, least, "{products:?} {has:?} {wants:?}");
        assert!(least == 0 || plan(Some(least - 1)) >= plan(None).max(least));
        [u64::from(plan(None) > least)]
    });
    assert!(dear > 100, "{dear}");
}

#[test]
fn shared_steps_and_bundles_fit_the_budget_in_gaps_and_diff() {
    let single = |things: &str| {
        let one = |t: char| format!("product one{t} by bob gives {t} cost=4\n");
        things.chars().map(one).collect::<String>()
    };
    let core = "product core by dan gives core cost=4\n";
    let pair = "product x by cy takes core gives a cost=1\nproduct y by jay takes core gives b cost=1\n";
    let cases = [
        ("ab", "a b", format!("{core}{pair}"), 6),
        ("ab", "a b", "product both by cy gives a b cost=6\n".into(), 6),
        ("abc", "a b c", format!("{core}{pair}"), 10),
        ("abc", "a b c", "product both by cy gives a b cost=6\n".into(), 10),
        ("abcd", "a b c d", "product ab by cy gives a b cost=6\nproduct cd by cy gives c d cost=6\n".into(), 12),
        (
            "ab",
            "a b",
            format!("product raw by eve gives raw cost=1\n{}{pair}", core.replace("gives", "takes raw gives")),
            7,
        ),
        ("ab", "a b", format!("{core}product both by cy takes core gives a b cost=2\n"), 6),
        (
            "",
            "a b c d",
            "product ab by cy gives a b cost=6\nproduct cd by cy gives c d cost=6\nproduct ac by cy gives a c cost=5\nproduct bx by cy gives b x cost=5\nproduct dy by cy gives d y cost=5\n".into(),
            12,
        ),
        ("abc", "a b c", "product both by cy gives a b cost=6\nproduct more by cy gives a b cost=7\n".into(), 10),
        ("ab", "z", format!("{core}{pair}product z by cy takes a b gives z cost=1\n"), 7),
    ];
    let path = std::env::temp_dir().join(format!("needs-fits-{}", std::process::id()));
    let path = path.to_str().unwrap();
    for (singles, wants, more, cost) in cases {
        for budget in [cost - 1, cost] {
            let need = format!("need n by ann wants {wants} cost<={budget}\n");
            let base = single(singles) + &need;
            for text in [format!("{base}{more}"), format!("{more}{base}")] {
                std::fs::write(path, text).unwrap();
                let said = ask(&mut Store::with_keys(path, "none".into()), "gaps", "").unwrap();
                assert_eq!(said.contains("too_dear_count 0"), budget == cost, "{more}{budget} {said}");
            }
            std::fs::write(path, &base).unwrap();
            let said = ask(&mut Store::with_keys(path, "none".into()), "diff", &more).unwrap();
            assert_eq!(said.contains("meets"), budget == cost, "{more}{budget} {said}");
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_diff_tells_what_moves_beyond_the_budget() {
    let path = std::env::temp_dir().join(format!("needs-beyond-{}", std::process::id()));
    let path = path.to_str().unwrap();
    let need = "need n by ann wants a b cost<=5\nproduct free by bob gives b\n";
    let [ten, six] = [("p", 10), ("q", 6)].map(|(p, cost)| format!("product {p} by bob gives a cost={cost}\n"));
    let both = "retract p by bob\nretract free by bob\n";
    for (before, change, wanted) in [
        ("", &*ten, "too_dear (count 1, first [(budget 5, cost 10, need n)])"),
        (&ten, &six, "too_dear (count 1, first [(budget 5, cost 6, need n, was 10)])"),
        (&(ten.clone() + &six), "retract q by bob", "too_dear (count 1, first [(budget 5, cost 10, need n, was 6)])"),
        (&ten, "retract p by bob", "farther (count 1, first [(cost 10, lacks 1, need n)])"),
        (&ten, both, "farther (count 1, first [(cost 10, lacks 2, need n)])"),
        ("", "retract free by bob", "farther (count 1, first [(lacks 2, need n)])"),
        ("", "need m by ann wants a", "nothing"),
        (&ten, "product q by bob gives a cost=10", "nothing"),
        (&ten, "retract p by bob\nproduct q by bob gives a cost=10", "nothing"),
    ] {
        std::fs::write(path, format!("{need}{before}")).unwrap();
        let said = ask(&mut Store::with_keys(path, "none".into()), "diff", change).unwrap();
        assert_eq!(said, wanted, "{before}{change}");
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_search_for_a_budget_takes_the_cheapest_and_ends() {
    let singles: String = ["a", "b", "c"].map(|t| format!("product one{t} by bob gives {t} cost=4\n")).concat();
    let pairs =
        "product ab by cy gives a b cost=6\nproduct bc by cy gives b c cost=5\nproduct ca by cy gives c a cost=7\n";
    let find = |text: &str| {
        let document = parse(text).unwrap();
        document.get("n", |need, _| document.plan(need).unwrap()).unwrap()
    };
    for budget in 9..12 {
        let mut plan = find(&format!("{singles}{pairs}need n by ann wants a b c cost<={budget}\n"));
        plan.steps.sort();
        assert_eq!((plan.cost, plan.steps.concat(), plan.horizon), (9, "bconea".into(), u64::MAX));
    }
    let mut dice = Dice(3);
    let goals = |count: usize| (0..count).map(|i| format!("g{i} ")).collect::<String>();
    for (count, budget) in [(60, 205), (200, 800)] {
        let mut text: String = (0..count).map(|i| format!("product o{i} by bob gives g{i} cost=9\n")).collect();
        for i in 0..600 {
            let [a, b, c] = [(); 3].map(|()| dice.roll(count as u64));
            text += &format!("product p{i} by cy gives g{a} g{b} g{c} cost={}\n", 10 + dice.roll(5));
        }
        let start = std::time::Instant::now();
        let need = format!("need n by ann wants {}cost<={budget}\n", goals(count));
        let plan = find(&format!("{text}{need}"));
        assert!(plan.cost > budget && plan.horizon == u64::MAX, "{count} {} {}", plan.cost, plan.horizon);
        assert!(start.elapsed().as_secs() < 5);
        let all = format!("product all by cy gives {}cost={budget}\n", goals(count));
        assert_eq!(find(&format!("{text}{all}{need}")).cost, budget);
        let rest = all.replace("gives g0 ", "gives ");
        let plan = find(&format!("{text}{rest}product gift by cy gives g0\n{need}"));
        assert_eq!((plan.cost, plan.steps.concat()), (budget, "giftall".into()));
    }
}

#[test]
#[ignore = "a measurement"]
fn the_time_of_gaps_and_diff() {
    let mut dice = Dice(11);
    for (name, kinds, chained, bundled, wanted, budget) in [
        ("met", 300, 50, 5, 3, 1_000),
        ("one", 300, 0, 0, 1, 5),
        ("one.chained", 300, 50, 5, 1, 8),
        ("many", 300, 0, 0, 3, 40),
        ("many.bundled", 300, 0, 50, 3, 40),
        ("many.chained", 300, 50, 5, 3, 50),
        ("many.tight", 300, 50, 50, 4, 30),
        ("hard", 40, 30, 100, 10, 45),
    ] {
        let mut text = String::new();
        for i in 0..2_000 {
            let takes = if dice.roll(100) < chained { format!("takes t{}", dice.roll(kinds)) } else { String::new() };
            let more = if dice.roll(100) < bundled { format!("t{}", dice.roll(kinds)) } else { String::new() };
            let gives = dice.roll(kinds);
            text += &format!("product p{i} by m{i} {takes} gives t{gives} {more} cost={}\n", 5 + dice.roll(60));
        }
        for i in 0..5_000 {
            let wants: Vec<_> = (0..wanted).map(|_| format!("t{}", dice.roll(kinds))).collect();
            text += &format!("need n{i} by w{i} wants {} cost<={budget}\n", wants.join(" "));
        }
        let more = "product new by m gives t7 t8 cost=4";
        let mut times = [Vec::new(), Vec::new()];
        for _ in 0..9 {
            let mut document = parse(&text).unwrap();
            let mut time = |document: &mut Document, at: usize, question: &str| {
                let start = std::time::Instant::now();
                document.prepare(question).unwrap();
                times[at].push(start.elapsed().as_secs_f64() * 1e3);
            };
            let looked = || LOOKED.each_ref().map(|count| count.swap(0, std::sync::atomic::Ordering::Relaxed));
            looked();
            time(&mut document, 0, "gaps");
            let [looks, given_up] = looked();
            let dear = document.gaps(0, 0).too_dear_count;
            *document.text() = Text::Memory(format!("{text}{more}\n"));
            document.add(text.len() as u64, more).unwrap();
            time(&mut document, 1, "diff");
            if times[1].len() == 9 {
                println!("measured {name}.looks {looks} looks");
                println!("measured {name}.given_up {given_up} needs");
                println!("answered {name} too dear, met by diff = {dear}, {}", document.changed().len());
            }
        }
        for (question, mut times) in ["gaps", "diff"].into_iter().zip(times) {
            times.sort_by(f64::total_cmp);
            println!("measured {name}.{question} {:.2} ms", times[0]);
        }
    }
}

#[test]
fn a_plan_beyond_the_first_choice_is_looked_for_again_when_that_choice_is_gone() {
    let path = std::env::temp_dir().join(format!("needs-again-{}", std::process::id()));
    let text = "product z by m gives b cost=4\nproduct w by m gives b c cost=5\nproduct one by m gives a cost=4\n\
                product core by m gives core cost=6\nproduct x by m takes core gives a b c cost=2\n\
                need n by ann wants a b c cost<=9\n";
    std::fs::write(&path, text).unwrap();
    let mut store = Store::with_keys(path.to_str().unwrap(), "none".into());
    let said = ask(&mut store, "diff", "retract z by m").unwrap();
    assert_eq!(said, "dearer (count 1, first [(need n, now 9, was 8)]), saves -1");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_search_for_a_budget_looks_no_further_than_it_must() {
    let looks = |text: &str| {
        let document = parse(text).unwrap();
        let plan = document.get("n", |need, _| document.plan(need).unwrap()).unwrap();
        (plan.cost, plan.looks)
    };
    let singles =
        |count: usize| (0..count).map(|i| format!("product o{i} by bob gives g{i} cost=4\n")).collect::<String>();
    let bundle = "product b by bob gives g0 g1 cost=6\nneed n by ann wants g0 g1 g2";
    assert_eq!(looks(&(singles(1) + "need n by ann wants g0 cost<=3\n")), (4, 0));
    assert_eq!(looks(&format!("{}{bundle} cost<=9\n", singles(3))), (12, 0));
    assert_eq!(looks(&format!("{}{bundle} cost<=10\n", singles(3))), (10, 6));
    let mut dice = Dice(3);
    let mut text = singles(20) + "product h by bob gives h0 cost=1\n";
    for i in 0..60 {
        let [a, b, c] = [(); 3].map(|()| dice.roll(20));
        text +=
            &format!("product p{i} by cy takes h{} gives g{a} g{b} h{} cost={}\n", c % 4, c % 4 + 1, 2 + dice.roll(5));
    }
    let wants: String = (0..20).map(|i| format!("g{i} ")).collect();
    let mut knot = singles(6);
    for i in 0..18 {
        let [a, b, c] = [(); 3].map(|()| dice.roll(6));
        knot += &format!("product p{i} by cy takes g{c} gives g{a} g{b} cost={}\n", 1 + dice.roll(3));
    }
    assert_eq!(looks(&(knot + "need n by ann wants g0 g1 g2 g3 g4 g5 cost<=20\n")), (9, 2518));
    for (budget, cost, looked) in [(25, 75, 0), (30, 75, 6169), (35, 34, 32699), (40, 34, 32746)] {
        assert_eq!(looks(&format!("{text}need n by ann wants {wants}cost<={budget}\n")), (cost, looked), "{budget}");
    }
}

#[test]
fn the_longest_queue_is_told_with_a_plan() {
    let queued = |sellers: &str, failing: &[&str]| {
        let complaints: String = failing.iter().map(|p| format!("complaint c{p} by ann about {p}\n")).collect();
        let document = parse(&format!("{sellers}need n by ann wants x\n{complaints}")).unwrap();
        let plan = document.get("n", |need, _| document.plan(need).unwrap()).unwrap();
        (plan.cost, plan.queued)
    };
    let sold = "product a by m gives x cost=2\nproduct b by m gives x cost=3\nproduct c by m gives x cost=4\n";
    assert_eq!(queued(sold, &[]), (2, 0));
    // Who takes nothing waits from the start, so all three do.
    assert_eq!(queued(sold, &["a"]), (3, 3));
    assert_eq!(queued(sold, &["a", "b"]), (4, 3));
    let made = "product s by m gives y cost=1\nproduct a by m takes y gives x cost=2\n\
                product b by m takes y gives x cost=3\nproduct c by m takes y gives x cost=4\n";
    // Of those who make one thing from y only the two cheapest wait, and the third once both have failed.
    assert_eq!(queued(made, &["a"]), (4, 2));
    assert_eq!(queued(made, &["a", "b"]), (5, 2));
}

#[test]
fn budget_reputation_and_period_are_shown_and_found_as_fields() {
    let path = std::env::temp_dir().join(format!("needs-fields-{}", std::process::id()));
    let mut text = String::new();
    for i in 0..8 {
        let field = |bit: usize, field: &'static str| if i >> bit & 1 == 1 { field } else { "" };
        text += &format!(
            "need n{i} by ann wants a {} {} {}\n",
            field(0, "cost<=4"),
            field(1, "liked=1"),
            field(2, "every=7")
        );
    }
    text += "need slow by bob wants a cost<=40 liked=10 every=70\nneed zero by bob wants a cost<=0 liked=0\n\
             need said by bob wants a \"every=7 @every=7 liked=1\"\nneed led by bob wants a every=07\n\
             product p by bob gives a cost=4\nneed gone by bob wants a every=9\nretract gone by bob\n";
    std::fs::write(&path, text).unwrap();
    let mut store = Store::with_keys(path.to_str().unwrap(), "none".into());
    let mut ask = |question, argument: &str| ask(&mut store, question, argument);
    for i in 0..8 {
        let field = |bit: usize, field: &'static str| if i >> bit & 1 == 1 { field } else { "" };
        let shown = |before: &str| {
            format!(
                "{before}{}by ann, {}kind need, level claimed, {}name n{i}, wants [a]",
                field(0, "budget 4, "),
                field(2, "every 7, "),
                field(1, "liked 1, ")
            )
        };
        assert_eq!(ask("why", &format!("n{i}")).unwrap(), format!("statement ({})", shown("")));
        assert_eq!(ask("find", &format!("n{i} ann")).unwrap(), format!("count 1, found [({})]", shown("")));
    }
    assert!(ask("why", "zero").unwrap().contains("budget 0, by bob, kind need, level claimed, liked 0,"));
    for (words, count) in [
        ("@every=7", 5),
        ("@every=07", 5),
        ("@every=70", 1),
        ("@liked=1", 4),
        ("@liked=0", 1),
        ("@budget=4", 4),
        ("@budget=0", 1),
        ("@cost=4", 1),
        ("@budget=4 @liked=1 @every=7 n", 1),
        ("ann @every=7", 4),
        ("ANN @every=7 @liked=1", 2),
        ("@every=9", 1),
        ("@every=8", 0),
        ("every=7", 1),
        ("@nothing=7", 0),
        ("ann", 8),
    ] {
        let said = ask("find", words).unwrap();
        assert!(said.starts_with(&format!("count {count}")), "{words}: {said}");
    }
    assert!(ask("find", "@every=9").unwrap().contains("retracted"));
    assert_eq!(ask("find", "@every=x").unwrap_err(), "x isn't a whole number up to 1000000000");
    std::fs::remove_file(path).unwrap();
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

#[test]
fn what_the_index_opens_is_what_a_full_scan_opens() {
    let [indexed, scanned, opened] = rounds(300, |_, dice| {
        let mut text: String = (0..800).map(|i| format!("need f{i} by f wants other{}\n", i % 9)).collect();
        for i in 0..6 {
            text += &format!("product s{i} by m gives t{i} cost={}\n", dice.roll(9));
        }
        let need = |dice: &mut Dice, name: String| {
            let limit = ["", "cost<=6", "cost<=12"][dice.roll(3) as usize];
            let (has, wants) = (things(dice, 1).join(" "), things(dice, 3).join(" "));
            format!("need {name} by w has {has} wants {wants} t{} {limit}\n", dice.roll(7))
        };
        text += &(0..30).map(|i| need(dice, format!("n{i}"))).collect::<String>();
        let mut document = parse("").unwrap();
        append(&mut document, &text);
        document.prepare("gaps").unwrap();
        let (mut counts, mut gone) = ([0; 3], Vec::new());
        for i in 1..13 {
            let product = format!("p{}", 1 + dice.roll(i));
            let line = match dice.roll(9) {
                0 => need(dice, format!("m{i}")),
                1 if document.get(&product, |_, _| ()).is_some() => format!("retract {product} by m\n"),
                2 => format!("retract s{} by m\n", dice.roll(6)),
                3 => format!("complaint c{i} by w about s{}\n", dice.roll(6)),
                4 if document.get(&format!("c{}", i - 1), |_, _| ()).is_some() => format!("retract c{} by w\n", i - 1),
                5 => {
                    format!("product l{i} by m takes t0 gives t1 cost=0\nproduct r{i} by m takes t1 gives t0 cost=0\n")
                }
                _ => {
                    let (takes, gives) = (things(dice, 2).join(" "), things(dice, 2).join(" "));
                    let last = dice.roll(7);
                    format!("product p{i} by m takes {takes} gives {gives} t{last} cost={}\n", dice.roll(9))
                }
            };
            gone.push(line.clone());
            append(&mut document, &line);
            let (candidates, open, all, _) = document.opened();
            assert_eq!(open, all, "{gone:?}");
            document.prepare("gaps").unwrap();
            let Text::Memory(text) = document.text() else { unreachable!() };
            let mut fresh = parse(&text.clone()).unwrap();
            fresh.prepare("gaps").unwrap();
            assert_eq!(document.known(), fresh.known(), "{gone:?}");
            counts[usize::from(candidates.is_none())] += 1;
            counts[2] += open.len() as u64;
        }
        counts
    });
    assert!(indexed > 1000 && scanned > 100 && opened > 1000, "{indexed} {scanned} {opened}");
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

#[test]
fn every_move_between_states_is_told_for_one_and_many_needs() {
    let path = std::env::temp_dir().join(format!("needs-moves-{}", std::process::id()));
    let path = path.to_str().unwrap();
    for many in [0, 511] {
        for before in [None, Some(10), Some(5)] {
            for after in [None, Some(6), Some(4)] {
                let mut text = String::from("need n by ann wants a b cost<=5\nproduct free by bob gives b\n");
                text += &(0..many).map(|i| format!("need z{i} by zed wants z\n")).collect::<String>();
                let mut more = String::new();
                if let Some(cost) = before {
                    text += &format!("product old by bob gives a cost={cost}\n");
                    more += "retract old by bob\n";
                }
                match after {
                    Some(cost) => more += &format!("product new by bob gives a cost={cost}\n"),
                    None => more += "retract free by bob\n",
                }
                std::fs::write(path, &text).unwrap();
                let mut store = Store::with_keys(path, "none".into());
                let said = ask(&mut store, "diff", &more).unwrap();
                assert_eq!(std::fs::read_to_string(path).unwrap(), text);
                let wanted = match (before, after) {
                    (None, None) => "farther (count 1, first [(lacks 2, need n)])",
                    (Some(10), None) => "farther (count 1, first [(cost 10, lacks 2, need n)])",
                    (Some(_), None) => "loses (count 1, first [(cost 5, need n)])",
                    (None, Some(6)) => "too_dear (count 1, first [(budget 5, cost 6, need n)])",
                    (Some(10), Some(6)) => "too_dear (count 1, first [(budget 5, cost 6, need n, was 10)])",
                    (Some(_), Some(6)) => {
                        "loses (count 1, first [(cost 5, need n)]), too_dear (count 1, first [(budget 5, cost 6, need n)])"
                    }
                    (Some(5), Some(_)) => "cheaper (count 1, first [(need n, now 4, was 5)]), saves 1",
                    (_, Some(_)) => "meets (count 1, first [(budget 5, cost 4, need n)])",
                };
                assert_eq!(said, wanted, "{text}{more}");
                store.add(&more).unwrap();
                let fresh = ask(&mut Store::with_keys(path, "none".into()), "gaps", "").unwrap();
                assert_eq!(ask(&mut store, "gaps", "").unwrap(), fresh);
            }
        }
    }
    std::fs::remove_file(path).unwrap();
}

const BUYERS: u64 = 6;

fn buyers_round(_: u64, dice: &mut Dice) -> [u64; 16] {
    let mut text = String::new();
    for i in 0..7 {
        let (takes, gives) = (things(dice, 1).join(" "), things(dice, 1).join(" "));
        text += &format!("product p{i} by x takes {takes} gives t{} {gives} cost={}\n", dice.roll(7), dice.roll(9));
    }
    let raised = match dice.roll(3) {
        0 => String::new(),
        1 => "retract p1 by x\n".into(),
        _ => {
            let line = text.lines().nth(2).unwrap();
            let (start, cost) = line.rsplit_once('=').unwrap();
            let cost = cost.parse::<u64>().unwrap() + 3;
            format!("retract p2 by x\n{}={cost}\n", start.replacen("p2", "p9", 1))
        }
    };
    let document = parse(&format!("{text}{raised}")).unwrap();
    let sold = products(&document);
    let options: Vec<Vec<String>> = (0..3).map(|_| (0..2).map(|_| format!("t{}", dice.roll(7))).collect()).collect();
    let least: Vec<_> = options.iter().map(|wants| cheapest(&sold, &[], wants)).collect();
    let quote = |wants: &[String], budget: u64| {
        let need = format!("need n by buyer wants {} cost<={budget}\n", wants.join(" "));
        let document = parse(&format!("{text}{raised}{need}")).unwrap();
        let paid = |line: &String| line.split(' ').nth(3).filter(|_| line.starts_with("offer")).map(str::to_string);
        let lines = offers(&document, "n", &Held::default(), &Known::default(), |_| true, |_, _| None).ok()?;
        Some(lines.iter().filter_map(paid).map(|cost| cost.parse::<u64>().unwrap()).sum::<u64>())
    };
    let mut counts = [0; 16];
    let worth: Vec<[u64; 3]> = (0..BUYERS).map(|_| [(); 3].map(|()| 1 + dice.roll(20))).collect();
    let mut ranked: Vec<u64> = (0..BUYERS).collect();
    ranked.sort_by_key(|&buyer| worth[buyer as usize].iter().max());
    for (kind, counts) in counts.as_chunks_mut::<5>().0.iter_mut().enumerate() {
        for buyer in 0..BUYERS {
            let rank = ranked.iter().position(|&b| b == buyer).unwrap() as u64;
            let budget = 3 * [rank, dice.roll(BUYERS), BUYERS - 1 - rank][kind];
            let worth = worth[buyer as usize];
            let mut can = Vec::new();
            let mut got = Vec::new();
            for (at, wants) in options.iter().enumerate() {
                let bought = quote(wants, budget);
                assert!(bought.is_none_or(|cost| cost <= budget), "{text}{raised}{wants:?} {budget}");
                let least = least[at].filter(|least| *least <= budget);
                assert_eq!(bought.is_some(), least.is_some(), "{text}{raised}{wants:?} {budget}");
                can.extend(least.map(|cost| (worth[at], cost)));
                got.extend(bought.map(|cost| (worth[at], cost)));
            }
            let first = (0..3).max_by_key(|&at| worth[at]).unwrap();
            counts[0] += u64::from(!can.is_empty());
            counts[1] += u64::from(least[first].is_some_and(|cost| cost <= budget));
            let best = |all: &[(u64, u64)]| all.iter().map(|option| option.0).max().unwrap_or(0);
            counts[2] += best(&can) - best(&got);
            counts[3] += got.iter().map(|option| option.1).sum::<u64>();
            counts[4] += can.iter().map(|option| option.1).sum::<u64>();
        }
    }
    for (wants, least) in options.iter().zip(&least) {
        let Some(least) = *least else { continue };
        for budget in [0, least.saturating_sub(1), least, least + 1] {
            let bought = quote(wants, budget);
            assert_eq!(bought.is_some(), least <= budget, "{text}{raised}{wants:?} {budget}");
            assert!(bought.is_none_or(|cost| cost <= budget));
            counts[15] += 1;
        }
    }
    counts
}

const BUYERS_ROUNDS: u64 = 2_000;

#[test]
fn what_is_offered_fits_the_budget_however_it_goes_with_the_worth() {
    let counts = rounds(BUYERS_ROUNDS, buyers_round);
    let all = BUYERS_ROUNDS * BUYERS;
    for kind in counts.as_chunks::<5>().0 {
        assert!(0 < kind[1] && kind[1] < kind[0] && kind[0] < all && kind[2] == 0 && kind[3] >= kind[4], "{counts:?}");
    }
    assert!(counts[15] > 1000, "{counts:?}");
}

#[test]
#[ignore = "a measurement"]
fn the_budgets_that_buyers_can_use() {
    let counts = rounds(BUYERS_ROUNDS, buyers_round);
    let all = BUYERS_ROUNDS * BUYERS;
    for (name, kind) in ["along", "apart", "against"].into_iter().zip(counts.as_chunks::<5>().0) {
        let [feasible, first, lost, paid, least] = *kind;
        println!(
            "answered {name}: of {all} buyers can buy, can buy what they want most, lose worth = {feasible}, {first}, {lost}"
        );
        println!("answered {name}: paid, least possible = {paid}, {least}");
        println!("measured {name}.above_least {:.3} percent", 100.0 * (paid as f64 / least as f64 - 1.0));
    }
    println!("answered checks at 0, just under, at and just over the least cost = {}", counts[15]);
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

#[test]
fn a_plan_found_before_the_search_gives_up_is_kept() {
    let mut dice = Dice(2);
    let mut text: String = (0..24).map(|i| format!("product s{i} by bob gives g{i} cost=9\n")).collect();
    for i in 0..120 {
        let gives = [(); 3].map(|()| format!("g{}", dice.roll(24))).join(" ");
        text += &format!("product p{i} by cy gives {gives} cost={}\n", 7 + dice.roll(5));
    }
    let wants: String = (0..24).map(|i| format!("g{i} ")).collect();
    let document = parse(&format!("{text}need n by ann wants {wants}cost<=120\n")).unwrap();
    let plan = document.get("n", |need, _| document.plan(need).unwrap()).unwrap();
    assert_eq!((plan.cost, plan.looks), (67, 65_536));
}

#[test]
fn gap_samples_keep_earlier_windows_and_active_order() {
    let common: String = (0..2048).map(|i| format!("need n{i} by a{i} wants hot\n")).collect();
    let tail = "need first by ace wants rare\nneed old by ben wants rare\nneed again by ace wants rare\nneed last by cam wants rare\nretract old by ben\nneed rest by dan wants x y z\n";
    for early in [false, true] {
        let head = if early { "need early by eve wants rare\n" } else { "" };
        let mut doc = parse(&format!("{head}{common}{tail}")).unwrap();
        doc.prepare("gaps").unwrap();
        for top in [2, 4, 5] {
            for each in [0, 2, 10] {
                let answer = doc.gaps(top, each);
                assert_eq!((answer.missing_count, answer.missing.len(), answer.too_dear_count), (5, top, 0));
                let rare = &answer.missing[1];
                let ordered = ["early", "first", "again", "last"];
                let expected = &ordered[usize::from(!early)..];
                assert_eq!((&*rare.thing, rare.people), ("rare", 2 + usize::from(early)));
                assert_eq!(rare.needs, expected[..expected.len().min(each)]);
            }
        }
    }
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
fn held_bundle_diff_append_and_reopen_agree() {
    let path = std::env::temp_dir().join(format!("needs-held-{}", std::process::id()));
    let base = "product one by bob gives a cost=4\nproduct two by eve gives b cost=4\n\
                need n by ann has raw wants a b cost<=8\nneed m by ed has other wants a b cost<=8\n";
    std::fs::write(&path, base).unwrap();
    let open = || Store::<Document>::with_keys(path.to_str().unwrap(), "none".into());
    let mut store = open();
    let cost = |doc: &Document, name| doc.get(name, |need, _| doc.plan(need).unwrap().cost).unwrap();
    for (line, before, after) in [("product both by cy takes raw gives a b cost=6", 8, 6), ("retract both by cy", 6, 8)]
    {
        let diff = store.suppose("diff", line).unwrap();
        assert_eq!(diff.changed().len(), 1);
        assert_eq!(diff.changed()[0].met, [Some(before), Some(after)]);
        assert_eq!(cost(store.read().unwrap(), "n"), before);
        store.add(line).unwrap();
        for doc in [store.read().unwrap(), open().read().unwrap()] {
            assert_eq!(cost(doc, "n"), after);
            assert_eq!(cost(doc, "m"), 8);
        }
    }
    std::fs::remove_file(path).unwrap();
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
