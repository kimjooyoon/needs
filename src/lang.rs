//! The Needs Language: one statement on a line.
//!
//! ```text
//! KIND NAME by WHO [from NAME..] [about NAME..] [has THING..] [wants THING..]
//!     [takes THING..] [gives THING..] [cost=N] [cost<=N] [level=LEVEL] ["TEXT"]
//! retract NAME by WHO ["TEXT"]
//! ```
//!
//! A document only grows. A statement refers to earlier ones, and a wrong one is
//! retracted by a later one.

use std::collections::HashMap;

use crate::market::Market;
use crate::names::{KINDS, LEVELS};

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Statement {
    pub line: usize,
    pub kind: String,
    pub name: String,
    pub by: String,
    pub from: Vec<String>,
    pub about: Vec<String>,
    pub has: Vec<String>,
    pub wants: Vec<String>,
    pub takes: Vec<String>,
    pub gives: Vec<String>,
    pub cost: Option<u64>,
    pub budget: Option<u64>,
    pub level: usize,
    pub text: String,
    pub retracted: bool,
}

#[derive(Debug, Default)]
pub struct Document {
    pub statements: Vec<Statement>,
    pub market: Market,
    names: HashMap<String, usize>,
}

impl Document {
    pub fn get(&self, name: &str) -> Option<&Statement> {
        self.names.get(name).map(|at| &self.statements[*at])
    }

    /// The needs that aren't retracted.
    pub fn needs(&self) -> impl Iterator<Item = &Statement> {
        self.statements.iter().filter(|s| s.kind == "need" && !s.retracted)
    }

    /// What a line says, if it can be the next one.
    pub fn check(&self, line: &str) -> Result<Option<Statement>, String> {
        let Some(statement) = parse_line(line)? else { return Ok(None) };
        for name in statement.from.iter().chain(&statement.about) {
            if !self.names.contains_key(name) {
                return Err(format!("{name} isn't defined above"));
            }
        }
        match self.get(&statement.name) {
            None if statement.kind == "retract" => Err(format!("{} isn't defined above", statement.name)),
            Some(target) if statement.kind == "retract" && target.by != statement.by => {
                Err(format!("only {} can retract {}", target.by, target.name))
            }
            Some(_) if statement.kind != "retract" => Err(format!("{} is defined already", statement.name)),
            _ => Ok(Some(statement)),
        }
    }

    /// Takes in one more line.
    pub fn add(&mut self, number: usize, line: &str) -> Result<(), String> {
        let Some(mut statement) = self.check(line)? else { return Ok(()) };
        if statement.kind == "retract" {
            self.statements[self.names[&statement.name]].retracted = true;
            self.market.retract(&statement.name);
            return Ok(());
        }
        statement.line = number;
        if statement.kind == "product" {
            self.market.add(&statement);
        }
        self.names.insert(statement.name.clone(), self.statements.len());
        self.statements.push(statement);
        Ok(())
    }
}

fn parse_line(text: &str) -> Result<Option<Statement>, String> {
    let (words, text) = match text.split_once('"') {
        Some((words, rest)) => {
            let quoted = rest.trim_end().strip_suffix('"').ok_or("a text ends with `\"`, at the end of the line")?;
            if quoted.contains('"') {
                return Err("a text can't hold `\"`".into());
            }
            (words, quoted)
        }
        None => (text, ""),
    };
    let mut words = words.split_whitespace();
    let Some(kind) = words.next().filter(|kind| !kind.starts_with('#')) else { return Ok(None) };
    if kind != "retract" && !KINDS.contains(&kind) {
        return Err(format!("no kind {kind}: use {} or retract", KINDS.join(", ")));
    }
    let name = name(words.next().ok_or("a name is missing")?)?;
    let mut statement = Statement { kind: kind.into(), name, text: text.into(), ..Statement::default() };
    let mut section = "";
    for word in words {
        if ["by", "from", "about", "has", "wants", "takes", "gives"].contains(&word) {
            section = word;
        } else if let Some(limit) = word.strip_prefix("cost<=") {
            statement.budget = Some(number(limit)?);
        } else if let Some(cost) = word.strip_prefix("cost=") {
            statement.cost = Some(number(cost)?);
        } else if let Some(level) = word.strip_prefix("level=") {
            let found = LEVELS.iter().position(|known| *known == level);
            statement.level = found.ok_or(format!("no level {level}: use {}", LEVELS.join(", ")))?;
        } else {
            let word = self::name(word)?;
            match section {
                "by" if statement.by.is_empty() => statement.by = word,
                "from" => statement.from.push(word),
                "about" => statement.about.push(word),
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
    if statement.by.is_empty() {
        return Err("who says so? add `by NAME`".into());
    }
    Ok(Some(statement))
}

/// Names and things: letters, digits, dashes and dots.
fn name(word: &str) -> Result<String, String> {
    if word.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '.') {
        return Ok(word.into());
    }
    Err(format!("{word} isn't a name: use letters, digits, `-` and `.`"))
}

fn number(digits: &str) -> Result<u64, String> {
    // (small enough that sums of costs can't overflow)
    digits.parse().ok().filter(|n| *n <= 1_000_000_000).ok_or(format!("{digits} isn't a whole number up to 1000000000"))
}
