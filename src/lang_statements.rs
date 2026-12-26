use super::{Document, Statement, number};
use crate::names::{KINDS, LEVELS};
use lines::events::{self, LONG_NAME, NAME};
use std::collections::HashSet;

impl Document {
    pub(super) fn parse<'a>(&self, line: &'a str) -> Result<Option<Statement<'a>>, String> {
        let Some(statement) = parse_line(line)? else { return Ok(None) };
        for name in statement.from.iter().chain(&statement.about) {
            if self.number(name).is_none() {
                return Err(format!("{name} isn't defined above"));
            }
        }
        match self.get(statement.name, |target, _| target.by.to_string()) {
            None if statement.kind == "retract" => Err(format!("{} isn't defined above", statement.name)),
            Some(by) if statement.kind == "retract" && by != statement.by => {
                Err(format!("only {by} can retract {}", statement.name))
            }
            Some(_) if statement.kind != "retract" => Err(format!(
                "{} is defined already: take another name, also if that is of another kind or retracted",
                statement.name
            )),
            _ => Ok(Some(statement)),
        }
    }
}

pub(super) fn parse_line(line: &str) -> Result<Option<Statement<'_>>, String> {
    let (words, text) = match line.split_once('"') {
        Some((words, rest)) => {
            let quoted = rest.trim_end().strip_suffix('"').ok_or("a text ends with `\"`, at the end of the line")?;
            if quoted.contains('"') {
                return Err("a text can't hold `\"`".into());
            }
            (words, quoted)
        }
        None => (line, ""),
    };
    let mut words = words.split_whitespace();
    let Some(kind) = words.next().filter(|kind| !kind.starts_with('#')) else {
        let is_text = line.trim_start().starts_with('"');
        return if is_text { Err("a text alone says nothing, it ends a statement".into()) } else { Ok(None) };
    };
    if kind != "retract" && !KINDS.contains(&kind) {
        return Err(format!("no kind {kind}: use {} or retract", KINDS.join(", ")));
    }
    let most = if ["need", "product"].contains(&kind) { NAME } else { LONG_NAME };
    let name = events::name(words.next().ok_or("a name is missing")?, most)?;
    let mut statement = Statement { kind, name, text, ..Statement::default() };
    let mut section = "";
    for word in words.take_while(|word| !word.starts_with('#')) {
        if ["by", "from", "about", "has", "wants", "takes", "gives"].contains(&word) {
            section = word;
        } else if let Some(limit) = word.strip_prefix("cost<=") {
            statement.budget = Some(number(limit)?);
        } else if let Some(cost) = word.strip_prefix("cost=") {
            statement.cost = Some(number(cost)?);
        } else if let Some(liked) = word.strip_prefix("liked=") {
            statement.liked = Some(number(liked)?);
        } else if let Some(days) = word.strip_prefix("every=") {
            if kind != "need" {
                return Err("only a need has `every`".into());
            }
            statement.every = Some(number(days).ok().filter(|days| *days > 0).ok_or("`every` takes days, at least 1")?);
        } else if let Some(level) = word.strip_prefix("level=") {
            let found = LEVELS.iter().position(|known| *known == level);
            statement.level = found.ok_or(format!("no level {level}: use {}", LEVELS.join(", ")))?;
        } else {
            let word = events::name(word, if ["from", "about"].contains(&section) { LONG_NAME } else { NAME })?;
            match section {
                "by" if statement.by.is_empty() => statement.by = word,
                "from" => statement.from.push(word),
                "about" => statement.about.push(word),
                "has" if kind == "product" => return Err("a product `gives` things, and may take some".into()),
                "has" => statement.has.push(word),
                "wants" => statement.wants.push(word),
                "takes" => statement.takes.push(word),
                "gives" => statement.gives.push(word),
                _ => {
                    return Err(format!(
                        "{word} belongs to nothing: put it after from, about, has, wants, takes or gives"
                    ));
                }
            }
        }
    }
    let Statement { has, wants, takes, gives, .. } = &mut statement;
    for things in [has, wants, takes, gives].into_iter().filter(|things| things.len() > 1) {
        let mut known = HashSet::new();
        things.retain(|thing| known.insert(*thing));
    }
    if statement.by.is_empty() {
        return Err("who says so? add `by NAME`".into());
    }
    Ok(Some(statement))
}
