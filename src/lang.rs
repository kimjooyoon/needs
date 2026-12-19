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

pub const KINDS: [&str; 16] = [
    "context",
    "resource",
    "state",
    "complaint",
    "problem",
    "hypothesis",
    "need",
    "goal",
    "capability",
    "constraint",
    "recommendation",
    "product",
    "evidence",
    "price",
    "provenance",
    "diff",
];

/// How much is known about a statement, from least to most.
pub const LEVELS: [&str; 6] = ["claimed", "observed", "hypothesized", "confirmed", "executed", "purchased"];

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
    names: HashMap<String, usize>,
}

impl Document {
    /// Reads a whole document, and says what is wrong with every bad line.
    pub fn parse(text: &str) -> Result<Document, String> {
        let mut document = Document::default();
        let mut errors = Vec::new();
        for (i, line) in text.lines().enumerate() {
            if let Err(error) = document.add(i + 1, line) {
                errors.push(format!("line {}: {error}", i + 1));
            }
        }
        if errors.is_empty() { Ok(document) } else { Err(errors.join("\n")) }
    }

    pub fn get(&self, name: &str) -> Option<&Statement> {
        self.names.get(name).map(|at| &self.statements[*at])
    }

    /// Takes in one more line.
    pub fn add(&mut self, number: usize, line: &str) -> Result<(), String> {
        let Some(statement) = parse_line(number, line)? else { return Ok(()) };
        for name in statement.from.iter().chain(&statement.about) {
            if !self.names.contains_key(name) {
                return Err(format!("{name} isn't defined above"));
            }
        }
        if statement.kind == "retract" {
            let at = *self.names.get(&statement.name).ok_or(format!("{} isn't defined above", statement.name))?;
            let target = &mut self.statements[at];
            if target.by != statement.by {
                return Err(format!("only {} can retract {}", target.by, target.name));
            }
            target.retracted = true;
            return Ok(());
        }
        if self.names.contains_key(&statement.name) {
            return Err(format!("{} is defined already", statement.name));
        }
        self.names.insert(statement.name.clone(), self.statements.len());
        self.statements.push(statement);
        Ok(())
    }
}

fn parse_line(line: usize, text: &str) -> Result<Option<Statement>, String> {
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
    let mut statement = Statement { line, kind: kind.into(), name, text: text.into(), ..Statement::default() };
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
