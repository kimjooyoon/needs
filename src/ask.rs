use lines::{Question, Tool, Value, json};

use std::cell::RefCell;
use std::collections::HashMap;

use crate::lang::{Changed, Document, Statement, number};
use crate::names::LEVELS;

pub const TOOL: Tool<Document> = Tool {
    name: "needs",
    statement: || {
        r#"KIND NAME by WHO [from|about NAME..] [has|wants|takes|gives THING..] [cost=N] [cost<=N] [liked=N] [every=DAYS] [level=LEVEL] ["TEXT"], or retract NAME by WHO; KIND is product (what somebody sells, also a service; it `gives` what a need `wants`), need, complaint, evidence, context and others, and no two have the same NAME. A text that is written "~TEXT", as a whole, can be forgotten later"#.into()
    },
    questions: &[
        Question::new("gaps", "", "what no product can make, however liked, by how many people wait for it", gaps),
        Question::new(
            "diff",
            "statements",
            "what these statements would change for the needs, however liked products have to be; nothing is added",
            diff,
        ),
        Question::new("why", "name", "a statement, what it comes from, and what is said about it", why),
        Question::new(
            "find",
            "words",
            "the statements that hold all of these words, also in a text; @cost=N (price), @budget=N (cost<=), @liked=N and @every=N are the fields themselves",
            find,
        ),
    ],
};

pub(crate) const SHOWN: usize = 50;

const LACKING: usize = 20;

fn get<T>(document: &Document, name: &str, kind: &str, look: impl FnOnce(&Statement) -> T) -> Result<T, String> {
    let found = document.get(name, |found, _| {
        if found.kind != kind {
            return Err(format!("{name} is a {}, not a {kind}", found.kind));
        }
        if found.retracted { Err(format!("{name} is retracted")) } else { Ok(look(found)) }
    });
    found.ok_or_else(|| format!("nothing is called {name}; try `find`"))?
}

pub fn names(name: &str) -> impl Iterator<Item = String> {
    std::iter::once(name.to_string()).chain((1..).map(move |i| format!("{name}.{i}")))
}

pub type Known = RefCell<HashMap<(u32, Option<u64>), bool>>;

#[derive(Default)]
pub struct Held {
    pub gives: Vec<String>,
    pub takes: Vec<String>,
    pub cost: u64,
}

pub fn offers(
    document: &Document,
    name: &str,
    held: &Held,
    known: &Known,
    can: impl Fn(&Statement) -> bool,
    praise: impl Fn(&Statement, i64) -> Option<i64>,
) -> Result<Vec<String>, String> {
    offers_at_least(document, name, held, known, can, praise, 0)
}

pub fn offers_at_least(
    document: &Document,
    name: &str,
    held: &Held,
    known: &Known,
    can: impl Fn(&Statement) -> bool,
    praise: impl Fn(&Statement, i64) -> Option<i64>,
    minimum: u32,
) -> Result<Vec<String>, String> {
    priced_offers(document, name, held, known, can, praise, minimum).map(|plan| plan.lines)
}

pub struct PricedOffers {
    pub lines: Vec<String>,
    pub stable_from: Option<u64>,
    /// `Plan::queued` of the plan that these offers buy.
    pub queued: usize,
}

pub fn priced_offers(
    document: &Document,
    name: &str,
    held: &Held,
    known: &Known,
    can: impl Fn(&Statement) -> bool,
    praise: impl Fn(&Statement, i64) -> Option<i64>,
    minimum: u32,
) -> Result<PricedOffers, String> {
    priced_offers_with(document, name, (held, known), can, praise, minimum, |product, payer, cost| {
        format!("offer {name}.{} {payer} {cost} {}", product.name, product.by)
    })
}

pub fn priced_offers_with(
    document: &Document,
    name: &str,
    (held, known): (&Held, &Known),
    can: impl Fn(&Statement) -> bool,
    praise: impl Fn(&Statement, i64) -> Option<i64>,
    minimum: u32,
    paid: impl FnMut(&Statement, &str, u64) -> String,
) -> Result<PricedOffers, String> {
    priced_offers_scoped(document, name, (held, known), can, praise, (minimum, |_| false), paid)
}

pub fn priced_offers_scoped(
    document: &Document,
    name: &str,
    (held, known): (&Held, &Known),
    can: impl Fn(&Statement) -> bool,
    praise: impl Fn(&Statement, i64) -> Option<i64>,
    (minimum, bound): (u32, fn(&str) -> bool),
    mut paid: impl FnMut(&Statement, &str, u64) -> String,
) -> Result<PricedOffers, String> {
    let (payer, budget, plan) = get(document, name, "need", |need| {
        let mut need = need.clone();
        need.has.extend(held.gives.iter().map(String::as_str));
        need.wants.extend(held.takes.iter().map(String::as_str));
        let budget = need.budget;
        need.budget = budget.map(|limit| limit.saturating_sub(held.cost));
        let takes = |s: &Statement| {
            if s.name.contains('.') {
                return false;
            }
            s.cost.is_none_or(|cost| cost == 0) || s.by == need.by || can(s)
        };
        let plan = document.plan_guarded(&need, known, takes, &praise, minimum, bound).map_err(|lacking| {
            let anybody = Statement { liked: None, ..need.clone() };
            let mut scores = String::new();
            let who = if let Ok(plan) = document.plan_guarded(&anybody, known, takes, &praise, minimum, bound) {
                let score = |(step, product): (&String, &u32)| {
                    format!("{step} has {}", document.score(*product, need.liked.unwrap_or(0) as i64, &praise))
                };
                let all: Vec<String> = plan.steps.iter().zip(&plan.products).take(LACKING).map(score).collect();
                scores = format!(
                    ": {} (1 for each buyer who paid, less 1 for each who complains or won a dispute)",
                    all.join(", ")
                );
                &format!("nobody with praise {}", need.liked.unwrap_or(0))
            } else if document.plan(&anybody).is_ok() {
                "nobody who could take an offer now"
            } else {
                "nobody"
            };
            let more = if lacking.len() > LACKING { " and more" } else { "" };
            format!("{who} makes {}{more}{scores}", lacking[..lacking.len().min(LACKING)].join(", "))
        })?;
        Ok::<_, String>((need.by.to_string(), budget, plan))
    })??;
    let cost = u128::from(held.cost) + u128::from(plan.cost);
    if let Some(budget) = budget.filter(|budget| cost > u128::from(*budget)) {
        return Err(format!("this costs {cost}, and {payer} has {budget} for it"));
    }
    let mut lines = Vec::with_capacity(plan.steps.len() + 1);
    lines.push(format!("# {name} of {payer}: {} products, cost {}", plan.steps.len(), plan.cost));
    for step in &plan.steps {
        let is_known = || document.says(&payer, step) == Some(true);
        lines.push(get(document, step, "product", |product| match product.cost.unwrap_or(0) {
            _ if product.by == payer => format!("# {step} is {payer}'s own"),
            0 if is_known() => format!("# {step} of {} costs nothing", product.by),
            0 => {
                let free = names(&format!("{name}.{step}")).find(|name| document.get(name, |_, _| ()).is_none()).unwrap_or_default();
                let by = product.by;
                format!("# add complaint {free} by {payer} about {step} # only if {by} doesn't give it for nothing, as they say")
            }
            cost => paid(product, &payer, cost.max(minimum.into())),
        })?);
    }
    let stable_from = plan.stable_from.and_then(|floor| held.cost.checked_add(floor));
    Ok(PricedOffers { lines, stable_from, queued: plan.queued })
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

fn diff(document: &Document, _: &str) -> Result<Value, String> {
    let mut groups = HashMap::<&str, (usize, Vec<Value>)>::new();
    let mut saved = 0i128;
    for impact in document.impacts() {
        let item = std::cell::OnceCell::new();
        let mut record = |group, render: fn(&Changed) -> Value| {
            let (count, first) = groups.entry(group).or_default();
            *count += 1;
            if first.len() < SHOWN
                && let Some(change) = item.get_or_init(|| document.describe(&impact))
            {
                first.push(render(change));
            }
        };
        match impact.met {
            [None, Some(_)] => record("meets", |c| json!({"need":c.need,"cost":c.met[1],"budget":c.budget})),
            [Some(_), None] => record("loses", |c| json!({"need":c.need,"cost":c.met[0]})),
            [Some(was), Some(now)] if was != now => {
                saved += i128::from(was) - i128::from(now);
                record(
                    if now < was { "cheaper" } else { "dearer" },
                    |c| json!({"need":c.need,"was":c.met[0],"now":c.met[1]}),
                );
            }
            [None, None] if 0 < impact.lacks[1] && impact.lacks[1] < impact.lacks[0] => {
                record("closer", |c| json!({"need":c.need,"lacks":c.lacks[1]}));
            }
            [None, None] if !impact.is_new && impact.lacks[1] > impact.lacks[0] => {
                record("farther", |c| json!({"need":c.need,"lacks":c.lacks[1],"cost":c.too_dear[0]}));
            }
            _ => {}
        }
        if impact.too_dear[1].is_some() {
            record("too_dear", |c| json!({"need":c.need,"was":c.too_dear[0],"cost":c.too_dear[1],"budget":c.budget}));
        }
    }

    let mut answer = json!({});
    for (group, (count, first)) in groups {
        answer[group] = json!({"count":count,"first":first});
    }
    if saved != 0 {
        answer["saves"] = i64::try_from(saved).map_err(|_| "total savings out of range")?.into();
    }
    if let Some(listed) = &document.external_listed {
        let net_saved = i64::try_from(listed.net_saved).map_err(|_| "total external savings out of range")?;
        let mut external = json!({
            "increased": listed.increased, "decreased": listed.decreased, "unchanged": listed.unchanged,
            "net_saved": net_saved, "first": listed.first,
        });
        if listed.unknown != 0 {
            external["unknown"] = listed.unknown.into();
        }
        answer["external_listed"] = external;
    }
    Ok(answer)
}

fn fields(statement: &Statement) -> [(&'static str, &'static str, Option<u64>); 4] {
    let Statement { cost, budget, liked, every, .. } = *statement;
    [("cost", "cost=", cost), ("budget", "cost<=", budget), ("liked", "liked=", liked), ("every", "every=", every)]
}

fn show(statement: &Statement) -> Value {
    let mut shown = json!({
        "name": statement.name, "kind": statement.kind, "by": statement.by, "level": LEVELS[statement.level],
        "text": statement.text, "retracted": statement.retracted,
        "has": statement.has, "wants": statement.wants, "takes": statement.takes, "gives": statement.gives, "cost": statement.cost,
    });
    for (name, _, value) in fields(statement).into_iter().skip(1).filter(|field| field.2.is_some()) {
        shown[name] = value.into();
    }
    shown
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
        shown.push((origin, found.ok_or_else(|| format!("nothing is called {name}; try `find`"))?));
    }
    let mut shown = shown.into_iter().map(|(_, value)| value);
    let (count, about) = document.about(name, SHOWN, show);
    let earlier = Some(count - about.len()).filter(|earlier| *earlier > 0);
    Ok(
        json!({"statement": shown.next(), "comes_from": shown.collect::<Vec<_>>(), "said_about_it": about, "said_earlier": earlier}),
    )
}

fn find(document: &Document, words: &str) -> Result<Value, String> {
    let (mut plain, mut exact) = (Vec::new(), Vec::new());
    for word in words.split_whitespace() {
        let field = word.strip_prefix('@').and_then(|word| word.split_once('='));
        let known = field.and_then(|(name, value)| {
            let at = fields(&Statement::default()).iter().position(|field| field.0 == name)?;
            Some((at, value))
        });
        match known {
            Some((at, value)) => exact.push((at, number(value)?)),
            None => plain.push(word.to_lowercase()),
        }
    }
    let written = exact.iter().map(|(at, _)| fields(&Statement::default())[*at].1.to_string());
    let raw: Vec<String> = plain.iter().cloned().chain(written).collect();
    let parts = document.search(&raw, |(count, first): &mut (usize, Vec<Value>), s| {
        let fields = fields(s);
        if exact.iter().any(|(at, value)| fields[*at].2 != Some(*value)) {
            return;
        }
        let things = [&s.has, &s.wants, &s.takes, &s.gives].into_iter().flatten().copied().collect::<Vec<_>>();
        let text = format!("{} {} {} {} {}", s.name, s.kind, s.by, s.text, things.join(" ")).to_lowercase();
        if plain.iter().all(|word| text.contains(word)) {
            *count += 1;
            if first.len() < SHOWN {
                first.push(show(s));
            }
        }
    })?;
    let count: usize = parts.iter().map(|(count, _)| count).sum();
    let found: Vec<Value> = parts.into_iter().flat_map(|(_, first)| first).take(SHOWN).collect();
    Ok(json!({"count": count, "found": found}))
}

#[test]
fn diff_caps_each_sample_without_truncating_counts_or_savings() {
    let path = std::env::temp_dir().join(format!("needs-preview-{}", std::process::id()));
    let mut text = String::from(
        "product base by m gives x cost=7\nproduct low by m gives y cost=3\nproduct high by m gives y cost=8\n",
    );
    for i in 0..SHOWN + 13 {
        for (prefix, wants, budget) in
            [("less", "x", 8), ("more", "y", 8), ("over", "y", 5), ("partial", "z k", 4), ("met", "z", 4)]
        {
            text += &format!("need {prefix}{i} by a wants {wants} cost<={budget}\n");
        }
    }
    text += "retract less5 by a\n";
    std::fs::write(&path, &text).unwrap();
    let mut store = lines::Store::with_keys(path.to_str().unwrap(), "none".into());
    let doc: Document = store
        .suppose("diff", "product cheap by m gives x cost=4\nretract low by m\nproduct new by m gives z cost=2\n")
        .unwrap();
    let result = diff(&doc, "").unwrap();
    for (key, prefix) in [
        ("cheaper", "less"),
        ("dearer", "more"),
        ("loses", "over"),
        ("too_dear", "over"),
        ("closer", "partial"),
        ("meets", "met"),
    ] {
        let hits = &result[key];
        assert_eq!(hits["count"], SHOWN + 13 - usize::from(prefix == "less"), "{key}");
        let first = hits["first"].as_array().unwrap();
        assert_eq!(first.len(), SHOWN);
        for (i, item) in first.iter().enumerate() {
            let expected = i + usize::from(prefix == "less" && i >= 5);
            assert_eq!(item["need"], format!("{prefix}{expected}"));
        }
    }
    assert_eq!(result["saves"], 3 * (SHOWN as i64 + 12) - 5 * (SHOWN as i64 + 13));
    assert_eq!(result["loses"]["first"][0]["cost"], 3);
    assert_eq!(result["too_dear"]["first"][0]["cost"], 8);
    assert_eq!(result["too_dear"]["first"][0]["budget"], 5);
    assert_eq!(doc.changed().len(), 5 * (SHOWN + 13) - 1);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    std::fs::remove_file(path).unwrap();
}
