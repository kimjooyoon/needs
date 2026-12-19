//! The questions that people and agents can ask. The command line and the MCP
//! server both come from this one table, and both answer in JSON.

use std::collections::BTreeMap;

use lines::{Question, Tool, Value, json};

use crate::lang::{Document, Statement};
use crate::names::LEVELS;

pub const TOOL: Tool<Document> = Tool {
    name: "needs",
    statement: r#"KIND NAME by WHO [from|about NAME..] [has|wants|takes|gives THING..] [cost=N] [cost<=N] [liked=N] [level=LEVEL] ["TEXT"], or retract NAME by WHO"#,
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
            help: "what no product can make, by how many needs wait for it",
            answer: gaps,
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
    let (payer, budget, plan) = get(document, name, "need", |need| {
        let plan = document.plan(need).map_err(|lacking| format!("nobody makes {}", lacking.join(", ")))?;
        Ok::<_, String>((need.by.to_string(), need.budget, plan))
    })??;
    if let Some(budget) = budget.filter(|budget| plan.cost > *budget) {
        return Err(format!("this costs {}, and {payer} has {budget} for it", plan.cost));
    }
    let mut lines = vec![format!("# {name} of {payer}: {} products, cost {}", plan.steps.len(), plan.cost)];
    for step in &plan.steps {
        if step.contains('.') {
            // (`deals` takes what follows the last dot of an offer for the product)
            return Err(format!("{step} can't be ordered: its name has a dot"));
        }
        lines.push(get(document, step, "product", |product| match product.cost.unwrap_or(0) {
            0 => format!("# {step} of {} costs nothing", product.by),
            _ if product.by == payer => format!("# {step} is {payer}'s own"),
            cost => format!("offer {name}.{step} {payer} {cost} {}", product.by),
        })?);
    }
    Ok(lines.join("\n").into())
}

fn gaps(document: &Document, _: &str) -> Result<Value, String> {
    let unmet = document.plans(|need, plan| match plan {
        Err(lacking) => Some((need.name.to_string(), Err(lacking))),
        Ok(plan) => {
            let budget = need.budget.filter(|budget| plan.cost > *budget)?;
            Some((need.name.to_string(), Ok(json!({"need": need.name, "cost": plan.cost, "budget": budget}))))
        }
    })?;
    let (mut missing, mut too_dear) = (BTreeMap::<String, Vec<String>>::new(), Vec::new());
    for (need, why) in unmet {
        match why {
            Err(lacking) => lacking.into_iter().for_each(|thing| missing.entry(thing).or_default().push(need.clone())),
            Ok(dear) => too_dear.push(dear),
        }
    }
    let mut missing: Vec<_> = missing.into_iter().collect();
    missing.sort_by_key(|(_, needs)| std::cmp::Reverse(needs.len()));
    let missing: Vec<_> = missing.iter().map(|(thing, needs)| json!({"nobody_makes": thing, "needs": needs})).collect();
    Ok(json!({"missing": missing, "too_dear": too_dear}))
}

fn uses(document: &Document, name: &str) -> Result<Value, String> {
    get(document, name, "product", |_| ())?;
    let helped = document.plans(|need, plan| {
        plan.is_ok_and(|plan| plan.steps.iter().any(|step| step == name)).then(|| need.name.to_string())
    })?;
    Ok(json!({"product": name, "helps": helped}))
}

fn rating(document: &Document, name: &str) -> Result<Value, String> {
    get(document, name, "product", |_| ())?;
    let (good, bad) = document.rating(name).unwrap_or_default();
    let score = good.len() as i64 - bad.len() as i64;
    Ok(json!({"product": name, "score": score, "for": good, "against": bad}))
}

fn show(statement: &Statement, line: usize) -> Value {
    json!({
        "name": statement.name, "kind": statement.kind, "by": statement.by, "level": LEVELS[statement.level],
        "text": statement.text, "line": line, "retracted": statement.retracted,
    })
}

fn why(document: &Document, name: &str) -> Result<Value, String> {
    let line_of = |at: u64| -> Result<usize, String> {
        let mut line = 1;
        document.text.lines(0..at, |_, _| line += 1).map_err(|e| e.to_string())?;
        Ok(line)
    };
    let mut shown: Vec<(String, Value)> = Vec::new();
    let mut next = vec![name.to_string()];
    while let Some(origin) = next.pop() {
        if shown.iter().any(|(known, _)| *known == origin) {
            continue;
        }
        let found = document.get(&origin, |found, at| {
            next.extend(found.from.iter().map(|name| name.to_string()));
            line_of(at).map(|line| show(found, line))
        });
        shown.push((origin, found.ok_or(format!("nothing is called {name}; try `find`"))??));
    }
    let mut shown = shown.into_iter().map(|(_, value)| value);
    let mut about = Vec::new();
    document.each(|s, line| {
        if s.about.contains(&name) {
            about.push(show(s, line));
        }
    })?;
    Ok(json!({"statement": shown.next(), "comes_from": shown.collect::<Vec<_>>(), "said_about_it": about}))
}

fn find(document: &Document, words: &str) -> Result<Value, String> {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    let mut found = Vec::new();
    document.each(|s, line| {
        let things = [&s.has, &s.wants, &s.takes, &s.gives].into_iter().flatten().copied().collect::<Vec<_>>();
        let text = format!("{} {} {} {} {}", s.name, s.kind, s.by, s.text, things.join(" ")).to_lowercase();
        if found.len() < 50 && words.iter().all(|word| text.contains(word)) {
            found.push(show(s, line));
        }
    })?;
    Ok(found.into())
}

fn count(document: &Document, _: &str) -> Result<Value, String> {
    let mut counts = BTreeMap::<String, u64>::new();
    document.each(|s, _| {
        if !s.retracted {
            *counts.entry(s.kind.to_string()).or_default() += 1;
        }
    })?;
    Ok(json!(counts))
}
