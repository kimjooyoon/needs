//! The questions that people and agents can ask. The command line and the MCP
//! server both come from this one table, and `lines` writes the answers down.

use lines::{Question, Tool, Value, json};

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::HashMap;

use crate::lang::{Changed, Document, Statement};
use crate::names::LEVELS;

pub const TOOL: Tool<Document> = Tool {
    name: "needs",
    statement: || {
        r#"KIND NAME by WHO [from|about NAME..] [has|wants|takes|gives THING..] [cost=N] [cost<=N] [liked=N] [every=DAYS] [level=LEVEL] ["TEXT"], or retract NAME by WHO"#.into()
    },
    questions: &[
        Question {
            name: "solve",
            argument: Some("need"),
            help: "the products that meet a need, in order, with their cost",
            answer: solve,
        },
        Question {
            name: "order",
            argument: Some("need"),
            help: "the same products, as offers to their makers: statements to `add` to a document of `deals`",
            answer: order,
        },
        Question {
            name: "gaps",
            argument: None,
            help: "what no product can make, by how many people wait for it",
            answer: gaps,
        },
        Question {
            name: "diff",
            argument: Some("statements"),
            help: "what these statements would change for the needs; nothing is added",
            answer: diff,
        },
        Question {
            name: "uses",
            argument: Some("product"),
            help: "the needs whose plan has this product",
            answer: uses,
        },
        Question {
            name: "rating",
            argument: Some("product"),
            help: "who speaks for a product, and who against it",
            answer: rating,
        },
        Question {
            name: "why",
            argument: Some("name"),
            help: "a statement, what it comes from, and what is said about it",
            answer: why,
        },
        Question {
            name: "find",
            argument: Some("words"),
            help: "the statements that hold all of these words",
            answer: find,
        },
        Question { name: "count", argument: None, help: "how many statements there are of each kind", answer: count },
    ],
};

/// How much of a long answer is given.
const SHOWN: usize = 50;

/// How many things are named in an error.
const LACKING: usize = 20;

/// Shows `look` a statement of this kind, if it isn't retracted.
fn get<T>(document: &Document, name: &str, kind: &str, look: impl FnOnce(&Statement) -> T) -> Result<T, String> {
    let found = document.get(name, |found, _| {
        if found.kind != kind {
            return Err(format!("{name} is a {}, not a {kind}", found.kind));
        }
        if found.retracted { Err(format!("{name} is retracted")) } else { Ok(look(found)) }
    });
    found.ok_or(format!("nothing is called {name}; try `find`"))?
}

fn solve(document: &Document, name: &str) -> Result<Value, String> {
    get(document, name, "need", |need| match document.plan(need) {
        Ok(plan) => {
            let fits = need.budget.is_none_or(|budget| plan.cost <= budget);
            json!({"need": name, "solved": fits, "buy": plan.steps, "cost": plan.cost, "budget": need.budget})
        }
        Err(lacking) => json!({"need": name, "solved": false, "nobody_makes": lacking, "liked": need.liked}),
    })
}

fn order(document: &Document, name: &str) -> Result<Value, String> {
    Ok(offers(document, name, &Held::default(), &Known::default(), |_| true, |_, _| true)?.join("\n").into())
}

/// A name, and what to take instead if somebody else has it. Otherwise whoever is faster could keep others from speaking.
pub fn names(name: &str) -> impl Iterator<Item = String> {
    std::iter::once(name.to_string()).chain((1..).map(move |i| format!("{name}.{i}")))
}

/// Which products can be offered now, by their numbers and by how liked they have to be.
pub type Known = RefCell<HashMap<(u32, Option<u64>), bool>>;

/// What was bought for a need already.
#[derive(Default)]
pub struct Held {
    /// What it gives. Nobody buys that again, also if it can be had for less now, or if its maker sells it no more.
    pub gives: Vec<String>,
    /// What products take that aren't done yet.
    pub takes: Vec<String>,
    pub cost: u64,
}

/// The products that meet a need, as offers to their makers, but for what is held. `can` says of a product whether its maker can take
/// the offer now; one who can't is passed over. It is asked once for each, if `known` is the same for the needs of somebody.
/// `counts` says of a product and of a statement about it whether whoever made that is heard.
pub fn offers(
    document: &Document,
    name: &str,
    held: &Held,
    known: &Known,
    can: impl Fn(&Statement) -> bool,
    counts: impl Fn(&Statement, &Statement) -> bool,
) -> Result<Vec<String>, String> {
    let (payer, budget, plan) = get(document, name, "need", |need| {
        let mut need = need.clone();
        need.has.extend(held.gives.iter().map(String::as_str));
        need.wants.extend(held.takes.iter().map(String::as_str));
        let liked = need.liked.take();
        let takes = |s: &Statement| {
            // (`deals` takes what follows the last dot of an offer for the product)
            if s.name.contains('.') {
                return false;
            }
            (s.cost.is_none_or(|cost| cost == 0) || s.by == need.by || can(s))
                && liked.is_none_or(|least| document.score(s.name, |said| counts(s, said)) >= least as i64)
        };
        let plan = document.plan_with(&need, known, liked, takes).map_err(|lacking| {
            let need = Statement { liked, ..need.clone() };
            let who = if document.plan(&need).is_ok() { "nobody who could take an offer now" } else { "nobody" };
            let more = if lacking.len() > LACKING { " and more" } else { "" };
            format!("{who} makes {}{more}", lacking[..lacking.len().min(LACKING)].join(", "))
        })?;
        Ok::<_, String>((need.by.to_string(), need.budget, plan))
    })??;
    let cost = held.cost + plan.cost;
    if let Some(budget) = budget.filter(|budget| cost > *budget) {
        return Err(format!("this costs {cost}, and {payer} has {budget} for it"));
    }
    let mut lines = vec![format!("# {name} of {payer}: {} products, cost {}", plan.steps.len(), plan.cost)];
    for step in &plan.steps {
        let is_known = || document.rating(step).is_some_and(|(good, _)| good.contains(&payer));
        lines.push(get(document, step, "product", |product| match product.cost.unwrap_or(0) {
            _ if product.by == payer => format!("# {step} is {payer}'s own"),
            0 if is_known() => format!("# {step} of {} costs nothing", product.by),
            0 => {
                let free = names(&format!("{name}.{step}")).find(|name| document.get(name, |_, _| ()).is_none()).unwrap_or_default();
                let by = product.by;
                format!("# add complaint {free} by {payer} about {step} # only if {by} doesn't give it for nothing, as they say")
            }
            cost => format!("offer {name}.{step} {payer} {cost} {}", product.by),
        })?);
    }
    Ok(lines)
}

/// The first of many things, and how many there are.
#[derive(Default)]
struct First {
    count: usize,
    first: Vec<Value>,
}

impl First {
    fn add(&mut self, other: First, most: usize) {
        self.count += other.count;
        self.first.extend(other.first.into_iter().take(most.saturating_sub(self.first.len())));
    }

    fn one(value: impl FnOnce() -> Value, so_far: &First, most: usize) -> First {
        First { count: 1, first: if so_far.first.len() < most { vec![value()] } else { Vec::new() } }
    }
}

fn gaps(document: &Document, _: &str) -> Result<Value, String> {
    let gaps = document.gaps(SHOWN, 10);
    let missing = gaps.missing.iter();
    let missing = missing.map(|m| json!({"nobody_makes": m.thing, "people": m.people, "needs": m.needs}));
    let dear = gaps.too_dear.iter().map(|(need, cost, budget)| json!({"need": need, "cost": cost, "budget": budget}));
    Ok(json!({
        "missing_count": gaps.missing_count, "missing": missing.collect::<Vec<_>>(),
        "too_dear_count": gaps.too_dear_count, "too_dear": dear.collect::<Vec<_>>(),
    }))
}

/// Every difference between two markets that matters to somebody is one of these: a need that can be met or can't any
/// more, that costs less or more, that is too dear, or that lacks less or more.
fn diff(document: &Document, _: &str) -> Result<Value, String> {
    let changed = document.changed();
    let of = |look: &dyn Fn(&Changed) -> Option<Value>| {
        let all: Vec<Value> = changed.iter().filter_map(look).collect();
        json!({"count": all.len(), "first": all[..all.len().min(SHOWN)]})
    };
    let moves = |c: &Changed, wanted: Ordering| match c.met {
        [Some(was), Some(now)] if now.cmp(&was) == wanted => Some(json!({"need": c.need, "was": was, "now": now})),
        _ => None,
    };
    let unmet = |c: &Changed| c.met == [None, None];
    let saved: i64 = changed.iter().filter_map(|c| Some(c.met[0]? as i64 - c.met[1]? as i64)).sum();
    let answer = json!({
        "meets": of(&|c| c.met[0].is_none().then_some(json!({"need": c.need, "cost": c.met[1]?, "budget": c.budget}))),
        "loses": of(&|c| c.met[1].is_none().then_some(json!({"need": c.need, "cost": c.met[0]?}))),
        "cheaper": of(&|c| moves(c, Ordering::Less)),
        "dearer": of(&|c| moves(c, Ordering::Greater)),
        "too_dear": of(&|c| Some(json!({"need": c.need, "cost": c.too_dear?, "budget": c.budget}))),
        "closer": of(&|c| (unmet(c) && 0 < c.lacks[1] && c.lacks[1] < c.lacks[0]).then_some(json!({"need": c.need, "lacks": c.lacks[1]}))),
        "saves": saved,
    });
    let some = answer.as_object().into_iter().flatten().filter(|(_, part)| part["count"] != 0 && **part != 0);
    let some: Vec<(String, Value)> = some.map(|(name, part)| (name.clone(), part.clone())).collect();
    Ok(if some.is_empty() { "nothing changes for the needs".into() } else { Value::Object(some.into_iter().collect()) })
}

fn uses(document: &Document, name: &str) -> Result<Value, String> {
    get(document, name, "product", |_| ())?;
    let (count, helped) = document.uses(name, SHOWN);
    Ok(json!({"product": name, "helps_count": count, "helps": helped}))
}

fn rating(document: &Document, name: &str) -> Result<Value, String> {
    get(document, name, "product", |_| ())?;
    let (good, bad) = document.rating(name).unwrap_or_default();
    let score = good.len() as i64 - bad.len() as i64;
    Ok(json!({"product": name, "score": score, "for": good, "against": bad}))
}

fn show(statement: &Statement) -> Value {
    json!({
        "name": statement.name, "kind": statement.kind, "by": statement.by, "level": LEVELS[statement.level],
        "text": statement.text, "retracted": statement.retracted,
    })
}

fn why(document: &Document, name: &str) -> Result<Value, String> {
    let mut shown: Vec<(String, Value)> = Vec::new();
    let mut next = vec![name.to_string()];
    while let Some(origin) = next.pop() {
        if shown.iter().any(|(known, _)| *known == origin) {
            continue;
        }
        let found = document.get(&origin, |found, _| {
            next.extend(found.from.iter().map(|name| name.to_string()));
            show(found)
        });
        shown.push((origin, found.ok_or(format!("nothing is called {name}; try `find`"))?));
    }
    let mut shown = shown.into_iter().map(|(_, value)| value);
    let about = document.about(name, show);
    Ok(json!({"statement": shown.next(), "comes_from": shown.collect::<Vec<_>>(), "said_about_it": about}))
}

fn find(document: &Document, words: &str) -> Result<Value, String> {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let parts = document.search(&words, |found: &mut First, s| {
        let things = [&s.has, &s.wants, &s.takes, &s.gives].into_iter().flatten().copied().collect::<Vec<_>>();
        let text = format!("{} {} {} {} {}", s.name, s.kind, s.by, s.text, things.join(" ")).to_lowercase();
        if words.iter().all(|word| text.contains(word)) {
            found.add(First::one(|| show(s), found, SHOWN), SHOWN);
        }
    })?;
    let mut found = First::default();
    parts.into_iter().for_each(|part| found.add(part, SHOWN));
    Ok(json!({"count": found.count, "found": found.first}))
}

fn count(document: &Document, _: &str) -> Result<Value, String> {
    Ok(document
        .counts()
        .filter(|(_, count)| *count > 0)
        .map(|(kind, count)| (kind.to_string(), json!(count)))
        .collect())
}
