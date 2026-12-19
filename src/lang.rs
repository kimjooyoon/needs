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

use std::collections::BTreeSet;
use std::thread;

use lines::{Array, Part, Signer, Table, Text};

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
    starts: Array<u32>,
    names: Table,
    /// For each statement, 1 if it is retracted.
    retracted: Array<u8>,
    /// How many statements of each kind there are.
    counts: Array<u64>,
    /// For each statement, the place in `about` after the last mention of it, or 0.
    last_about: Array<u32>,
    /// The number of a statement about another one, and the place after the mention before, or 0.
    about: Array<[u32; 2]>,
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
        statement.retracted = self.retracted[number as usize] != 0;
        Some(look(&statement, at))
    }

    /// How many statements of each kind there are, without the retracted ones.
    pub fn counts(&self) -> impl Iterator<Item = (&'static str, u64)> {
        KINDS.into_iter().enumerate().map(|(kind, name)| (name, self.counts[kind]))
    }

    /// Shows the statements about this one to `look`, in order.
    pub fn about<T>(&self, name: &str, mut look: impl FnMut(&Statement) -> T) -> Vec<T> {
        let mut next = self.number(name).map_or(0, |number| self.last_about[number as usize]);
        let mut shown = Vec::new();
        while next > 0 {
            let [number, before] = self.about[next as usize - 1];
            let line = self.text.line(self.starts[number as usize].into()).unwrap_or_default();
            if let Ok(Some(mut statement)) = parse_line(&line) {
                statement.retracted = self.retracted[number as usize] != 0;
                shown.push(look(&statement));
            }
            next = before;
        }
        shown.reverse();
        shown
    }

    /// Works on all statements, side by side. `look` gets the number and the line of each, and puts together
    /// what is to be known of them. The results are in the order of the document.
    fn each<T: Send + Default>(&self, look: impl Fn(&mut T, usize, &str) + Sync) -> Result<Vec<T>, String> {
        let workers = thread::available_parallelism().map_or(1, |n| n.get());
        let share = self.starts.len().div_ceil(workers).max(1);
        let work = |start: usize| {
            let (mut made, mut number) = (T::default(), start);
            let end = if start + share < self.starts.len() { self.starts[start + share].into() } else { u64::MAX };
            let read = self.text.lines(self.starts[start].into()..end, |at, line| {
                if number < self.starts.len() && u64::from(self.starts[number]) == at {
                    look(&mut made, number, line);
                    number += 1;
                }
            });
            read.map(|_| made).map_err(|e| e.to_string())
        };
        thread::scope(|scope| {
            let starts = (0..self.starts.len()).step_by(share);
            let running: Vec<_> = starts.map(|start| scope.spawn(move || work(start))).collect();
            running.into_iter().map(|part| part.join().expect("no panic")).collect()
        })
    }

    /// Shows `look` the statements whose lines hold all of these words, which are in small letters.
    pub fn search<T: Send + Default>(
        &self,
        words: &[String],
        look: impl Fn(&mut T, &Statement) + Sync,
    ) -> Result<Vec<T>, String> {
        self.each(|made, number, line| {
            let small = line.to_lowercase();
            if words.iter().all(|word| small.contains(word))
                && let Ok(Some(mut statement)) = parse_line(line)
            {
                statement.retracted = self.retracted[number] != 0;
                look(made, &statement);
            }
        })
    }

    /// Plans for every need that isn't retracted, side by side. `look` puts together what is to be known of
    /// them, and the results are in the order of the document.
    pub fn plans<T: Send + Default>(
        &self,
        look: impl Fn(&mut T, &Statement, Result<Plan, Vec<String>>) + Sync,
    ) -> Result<Vec<T>, String> {
        self.each(|made, number, line| {
            if self.retracted[number] == 0
                && line.trim_start().starts_with("need")
                && let Ok(Some(need)) = parse_line(line)
                && need.kind == "need"
            {
                look(made, &need, self.plan(&need));
            }
        })
    }

    /// Takes in, or takes back, what a statement says of products.
    fn judge(&mut self, statement: &Statement, line: &str, at: u32, take_back: bool) {
        let good = match statement.kind {
            "evidence" if statement.level >= EVIDENCE_RANK as usize => true,
            "complaint" => false,
            _ => return,
        };
        let who = statement.by;
        let who_at = at + (who.as_ptr() as usize - line.as_ptr() as usize) as u32;
        for name in &statement.about {
            let judged = |target: &Statement, line| (target.kind == "product" && target.by != statement.by, line);
            if let Some((true, product)) = self.get(name, judged) {
                self.market.judge(&self.text, product, &Voice { who, who_at, at, good }, take_back);
            }
        }
    }

    /// Who speaks for a product, and who against it?
    pub fn rating(&self, product: &str) -> Option<(Vec<String>, Vec<String>)> {
        self.get(product, |_, at| at).map(|at| self.market.rating(&self.text, at))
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
        Document {
            text,
            starts: Array::default(),
            names: Table::default(),
            retracted: Array::default(),
            counts: Array::filled(0, KINDS.len()),
            last_about: Array::default(),
            about: Array::default(),
            market: Market::default(),
        }
    }

    fn text(&mut self) -> &mut Text {
        &mut self.text
    }

    fn check(&self, line: &str) -> Result<(), String> {
        self.parse(line).map(|_| ())
    }

    fn parts(&mut self) -> Vec<&mut dyn Part> {
        let mut parts: Vec<&mut dyn Part> =
            vec![&mut self.starts, &mut self.retracted, &mut self.counts, &mut self.last_about, &mut self.about];
        parts.extend(self.names.parts());
        parts.extend(self.market.parts());
        parts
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
            let target_line = self.text.line(self.starts[number as usize].into()).map_err(|e| e.to_string())?;
            if std::mem::replace(&mut self.retracted[number as usize], 1) == 0
                && let Some(target) = parse_line(&target_line)?
            {
                self.counts[rank(target.kind)] -= 1;
                if target.kind == "product" {
                    self.market.retract(self.starts[number as usize].into());
                }
                self.judge(&target, &target_line, self.starts[number as usize], true);
            }
            return Ok(());
        }
        self.judge(&statement, line, at as u32, false);
        if statement.kind == "product" {
            self.market.add(at, line, &statement);
        }
        let number = self.starts.len() as u32;
        for target in statement.about.iter().filter_map(|name| self.number(name)).collect::<BTreeSet<_>>() {
            self.about.push([number, self.last_about[target as usize]]);
            self.last_about[target as usize] = self.about.len() as u32;
        }
        self.counts[rank(statement.kind)] += 1;
        self.last_about.push(0);
        self.names.push(statement.name);
        self.starts.push(at as u32);
        self.retracted.push(0);
        Ok(())
    }
}

/// The place of a kind among all.
fn rank(kind: &str) -> usize {
    KINDS.iter().position(|known| *known == kind).expect("parsed kinds are known")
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
