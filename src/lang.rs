//! The Needs Language: one statement on a line.
//!
//! ```text
//! KIND NAME by WHO [from NAME..] [about NAME..] [has THING..] [wants THING..]
//!     [takes THING..] [gives THING..] [cost=N] [cost<=N] [liked=N] [level=LEVEL] ["TEXT"]
//! retract NAME by WHO ["TEXT"]
//! ```
//!
//! A need with `liked=N` takes only products that N more people speak for than against. A person
//! speaks for a product by evidence about it that is at least `executed`, and against it by a
//! complaint about it; their last word counts, and that of its maker doesn't.
//!
//! A document only grows. A statement refers to earlier ones, and a wrong one is
//! retracted by a later one.

use std::collections::HashSet;
use std::ops::Range;
use std::thread;

use lines::{Signer, Table, Text};

use crate::market::{Market, Plan, Voice};
use crate::names::{EVIDENCE_RANK, KINDS, LEVELS};

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Statement<'a> {
    pub kind: &'a str,
    pub name: &'a str,
    pub by: &'a str,
    pub from: Vec<&'a str>,
    pub about: Vec<&'a str>,
    pub has: Vec<&'a str>,
    pub wants: Vec<&'a str>,
    pub takes: Vec<&'a str>,
    pub gives: Vec<&'a str>,
    pub cost: Option<u64>,
    pub budget: Option<u64>,
    pub liked: Option<u64>,
    pub level: usize,
    pub text: &'a str,
    pub retracted: bool,
}

/// What is known of a document. The statements stay in the text, and are read from it when they are needed.
pub struct Document {
    pub text: Text,
    /// Where each statement's line starts. A statement's number is its place here.
    starts: Vec<u32>,
    names: Table,
    retracted: HashSet<u32>,
    market: Market,
}

impl Document {
    /// The number of a statement.
    fn number(&self, name: &str) -> Option<u32> {
        let has_name = |line: String| line.split_whitespace().nth(1).is_some_and(|word| word == name);
        self.names.find(name, |number| self.text.line(self.starts[number as usize].into()).is_ok_and(has_name))
    }

    /// Shows a statement to `look`, if there is one with this name, with the position of its line.
    pub fn get<T>(&self, name: &str, look: impl FnOnce(&Statement, u64) -> T) -> Option<T> {
        let number = self.number(name)?;
        let at = self.starts[number as usize].into();
        let line = self.text.line(at).ok()?;
        let mut statement = parse_line(&line).ok()??;
        statement.retracted = self.retracted.contains(&number);
        Some(look(&statement, at))
    }

    /// Shows every statement to `look`, with the number of its line.
    pub fn each(&self, look: impl FnMut(&Statement, usize)) -> Result<(), String> {
        self.part(0..self.starts.len(), 0, look)
    }

    /// Shows the statements with these numbers to `look`, and counts lines from the position `from`.
    fn part(&self, numbers: Range<usize>, from: u64, mut look: impl FnMut(&Statement, usize)) -> Result<(), String> {
        let end = self.starts.get(numbers.end).map_or(u64::MAX, |start| (*start).into());
        let (mut line_number, mut number) = (0, numbers.start);
        let read = self.text.lines(from..end, |_, line| {
            line_number += 1;
            if number < self.starts.len()
                && let Ok(Some(mut statement)) = parse_line(line)
                && statement.kind != "retract"
            {
                statement.retracted = self.retracted.contains(&(number as u32));
                number += 1;
                look(&statement, line_number);
            }
        });
        read.map(|_| ()).map_err(|e| e.to_string())
    }

    /// Plans for every need that isn't retracted, side by side, and gives what `look` makes of them, in order.
    pub fn plans<T: Send>(
        &self,
        look: impl Fn(&Statement, Result<Plan, Vec<String>>) -> Option<T> + Sync,
    ) -> Result<Vec<T>, String> {
        let workers = thread::available_parallelism().map_or(1, |n| n.get());
        let share = self.starts.len().div_ceil(workers).max(1);
        let work = |start: usize| {
            let mut made = Vec::new();
            let numbers = start..(start + share).min(self.starts.len());
            self.part(numbers, self.starts[start].into(), |s, _| {
                if s.kind == "need" && !s.retracted {
                    made.extend(look(s, self.plan(s)));
                }
            })?;
            Ok(made)
        };
        let parts: Vec<Result<Vec<T>, String>> = thread::scope(|scope| {
            let starts = (0..self.starts.len()).step_by(share);
            let running: Vec<_> = starts.map(|start| scope.spawn(move || work(start))).collect();
            running.into_iter().map(|part| part.join().expect("no panic")).collect()
        });
        Ok(parts.into_iter().collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect())
    }

    /// Takes in, or takes back, what a statement says of products.
    fn judge(&mut self, statement: &Statement, at: u32, take_back: bool) {
        let good = match statement.kind {
            "evidence" if statement.level >= EVIDENCE_RANK as usize => true,
            "complaint" => false,
            _ => return,
        };
        for name in &statement.about {
            let judged = |target: &Statement, line| (target.kind == "product" && target.by != statement.by, line);
            if let Some((true, product)) = self.get(name, judged) {
                self.market.judge(product, statement.by, Voice { at, good }, take_back);
            }
        }
    }

    /// Who speaks for a product, and who against it?
    pub fn rating(&self, product: &str) -> Option<(Vec<&str>, Vec<&str>)> {
        self.get(product, |_, at| at).map(|at| self.market.rating(at))
    }

    /// The products that meet a need, or else the things that nobody makes.
    pub fn plan(&self, need: &Statement) -> Result<Plan, Vec<String>> {
        self.market.plan(&self.text, &need.has, &need.wants, need.liked)
    }

    /// What a line says, if it can be the next one.
    fn parse<'a>(&self, line: &'a str) -> Result<Option<Statement<'a>>, String> {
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
            Some(_) if statement.kind != "retract" => Err(format!("{} is defined already", statement.name)),
            _ => Ok(Some(statement)),
        }
    }
}

impl lines::Document for Document {
    fn new(text: Text) -> Self {
        let (starts, retracted) = (Vec::new(), HashSet::new());
        Document { text, starts, names: Table::default(), retracted, market: Market::default() }
    }

    fn text(&mut self) -> &mut Text {
        &mut self.text
    }

    fn check(&self, line: &str) -> Result<(), String> {
        self.parse(line).map(|_| ())
    }

    fn signer<'a>(&self, line: &'a str) -> Signer<'a> {
        match parse_line(line) {
            Ok(Some(statement)) => Signer::Name(statement.by),
            _ => Signer::Nobody,
        }
    }

    fn add(&mut self, at: u64, line: &str) -> Result<(), String> {
        let Some(statement) = self.parse(line)? else { return Ok(()) };
        if at + line.len() as u64 >= u32::MAX.into() {
            return Err("a document can't be larger than 4 GiB".into());
        }
        if statement.kind == "retract" {
            let number = self.number(statement.name).ok_or("the file changed meanwhile")?;
            let target = self.text.line(self.starts[number as usize].into()).map_err(|e| e.to_string())?;
            if self.retracted.insert(number)
                && let Some(target) = parse_line(&target)?
            {
                if target.kind == "product" {
                    self.market.retract(self.starts[number as usize].into());
                }
                self.judge(&target, self.starts[number as usize], true);
            }
            return Ok(());
        }
        self.judge(&statement, at as u32, false);
        if statement.kind == "product" {
            self.market.add(at, line, &statement);
        }
        self.names.push(statement.name);
        self.starts.push(at as u32);
        Ok(())
    }
}

fn parse_line(text: &str) -> Result<Option<Statement<'_>>, String> {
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
    let mut statement = Statement { kind, name, text, ..Statement::default() };
    let mut section = "";
    for word in words {
        if ["by", "from", "about", "has", "wants", "takes", "gives"].contains(&word) {
            section = word;
        } else if let Some(limit) = word.strip_prefix("cost<=") {
            statement.budget = Some(number(limit)?);
        } else if let Some(cost) = word.strip_prefix("cost=") {
            statement.cost = Some(number(cost)?);
        } else if let Some(liked) = word.strip_prefix("liked=") {
            statement.liked = Some(number(liked)?);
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
fn name(word: &str) -> Result<&str, String> {
    if word.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '.') {
        return Ok(word);
    }
    Err(format!("{word} isn't a name: use letters, digits, `-` and `.`"))
}

fn number(digits: &str) -> Result<u64, String> {
    // (small enough that sums of costs can't overflow)
    digits.parse().ok().filter(|n| *n <= 1_000_000_000).ok_or(format!("{digits} isn't a whole number up to 1000000000"))
}
