//! The questions that people and agents can ask. The command line and the MCP
//! server both come from this one table, and both answer in JSON.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::lang::{Document, Statement};
use crate::names::LEVELS;

pub struct Question {
    pub name: &'static str,
    /// What the argument is, if it takes one.
    pub argument: Option<&'static str>,
    pub help: &'static str,
    pub answer: fn(&Document, &str) -> Result<Value, String>,
}

pub const QUESTIONS: &[Question] = &[
    Question {
        name: "solve",
        argument: Some("need"),
        help: "the products that meet a need, in order, with their cost",
        answer: solve,
    },
    Question {
        name: "gaps",
        argument: None,
        help: "what no product can make, by how many needs wait for it",
        answer: gaps,
    },
    Question { name: "uses", argument: Some("product"), help: "the needs whose plan has this product", answer: uses },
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
];

fn get<'a>(document: &'a Document, name: &str, kind: &str) -> Result<&'a Statement, String> {
    let found = document.get(name).ok_or(format!("nothing is called {name}; try `find`"))?;
    if found.kind != kind {
        return Err(format!("{name} is a {}, not a {kind}", found.kind));
    }
    if found.retracted { Err(format!("{name} is retracted")) } else { Ok(found) }
}

fn solve(document: &Document, name: &str) -> Result<Value, String> {
    let need = get(document, name, "need")?;
    Ok(match document.market.plan(&need.has, &need.wants) {
        Ok(plan) => {
            let fits = need.budget.is_none_or(|budget| plan.cost <= budget);
            json!({"need": name, "solved": fits, "buy": plan.steps, "cost": plan.cost, "budget": need.budget})
        }
        Err(lacking) => json!({"need": name, "solved": false, "nobody_makes": lacking}),
    })
}

fn gaps(document: &Document, _: &str) -> Result<Value, String> {
    let (mut missing, mut too_dear) = (BTreeMap::<String, Vec<&str>>::new(), Vec::new());
    for need in document.needs() {
        match document.market.plan(&need.has, &need.wants) {
            Err(lacking) => lacking.into_iter().for_each(|thing| missing.entry(thing).or_default().push(&need.name)),
            Ok(plan) if need.budget.is_some_and(|budget| plan.cost > budget) => {
                too_dear.push(json!({"need": need.name, "cost": plan.cost, "budget": need.budget}));
            }
            Ok(_) => {}
        }
    }
    let mut missing: Vec<_> = missing.into_iter().collect();
    missing.sort_by_key(|(_, needs)| std::cmp::Reverse(needs.len()));
    let missing: Vec<_> = missing.iter().map(|(thing, needs)| json!({"nobody_makes": thing, "needs": needs})).collect();
    Ok(json!({"missing": missing, "too_dear": too_dear}))
}

fn uses(document: &Document, name: &str) -> Result<Value, String> {
    let product = get(document, name, "product")?;
    let has_it = |need: &&Statement| {
        document.market.plan(&need.has, &need.wants).is_ok_and(|plan| plan.steps.contains(&product.name))
    };
    let needs: Vec<_> = document.needs().filter(has_it).map(|need| &need.name).collect();
    Ok(json!({"product": name, "helps": needs}))
}

fn show(statement: &Statement) -> Value {
    json!({
        "name": statement.name, "kind": statement.kind, "by": statement.by, "level": LEVELS[statement.level],
        "text": statement.text, "line": statement.line, "retracted": statement.retracted,
    })
}

fn why(document: &Document, name: &str) -> Result<Value, String> {
    let start = document.get(name).ok_or(format!("nothing is called {name}; try `find`"))?;
    let mut origins: Vec<&Statement> = Vec::new();
    let mut next: Vec<&String> = start.from.iter().collect();
    while let Some(origin) = next.pop().and_then(|name| document.get(name)) {
        if !origins.iter().any(|known| known.name == origin.name) {
            origins.push(origin);
            next.extend(&origin.from);
        }
    }
    let about = document.statements.iter().filter(|s| s.about.contains(&start.name));
    Ok(json!({
        "statement": show(start),
        "comes_from": origins.into_iter().map(show).collect::<Vec<_>>(),
        "said_about_it": about.map(show).collect::<Vec<_>>(),
    }))
}

fn find(document: &Document, words: &str) -> Result<Value, String> {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let fits = |s: &&Statement| {
        let things =
            [&s.has, &s.wants, &s.takes, &s.gives].into_iter().flatten().cloned().collect::<Vec<_>>().join(" ");
        let text = format!("{} {} {} {} {things}", s.name, s.kind, s.by, s.text).to_lowercase();
        words.iter().all(|word| text.contains(word))
    };
    Ok(document.statements.iter().filter(fits).take(50).map(show).collect())
}

fn count(document: &Document, _: &str) -> Result<Value, String> {
    let mut counts = BTreeMap::new();
    for statement in document.statements.iter().filter(|s| !s.retracted) {
        *counts.entry(statement.kind.as_str()).or_insert(0) += 1;
    }
    Ok(json!(counts))
}
