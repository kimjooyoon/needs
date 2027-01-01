use std::collections::BTreeSet;
use std::ops::Range;
use std::thread;

#[path = "lang_outcomes.rs"]
mod outcomes;
#[path = "lang_pricing.rs"]
mod pricing;
#[path = "lang_statements.rs"]
mod statements;
use statements::parse_line;
#[cfg(test)]
#[path = "lang_tests.rs"]
mod tests;

use lines::{Array, Part, Signer, Table, Text};

use crate::demand::{ADDED, Demand, JUDGED, RETRACTED};
use crate::market::Market;
use crate::names::EVIDENCE_RANK;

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
    pub every: Option<u64>,
    pub level: usize,
    pub text: &'a str,
    pub retracted: bool,
}

impl Statement<'_> {
    pub(crate) fn unbound(&self) -> bool {
        self.from.is_empty() && self.about.is_empty() && self.text.is_empty() && self.level == 0
    }

    pub(crate) fn exchangeable(&self, line: &str, bound: fn(&str) -> bool) -> bool {
        matches!(parse_line(line), Ok(Some(p)) if p.kind == "product" && p.unbound()
            && p.by != self.by && p.cost.unwrap_or(0) > 0
            && !p.takes.iter().chain(&p.gives).any(|item| bound(item)))
    }
}

pub struct Document {
    pub text: Text,
    starts: Array<u32>,
    wide: Array<[u32; 2]>,
    names: Table,
    retracted: Array<u8>,
    last_about: Array<u32>,
    about: Array<[u32; 2]>,
    market: Market,
    demand: Demand,
    before: Vec<(usize, Prior)>,
    pub(crate) external_listed: Option<Box<outcomes::ExternalListed>>,
    totals: std::sync::OnceLock<GapTotals>,
}

#[derive(Clone, Copy)]
enum Prior {
    New,
    Met(u64),
    TooDear(u64),
    Unmet(usize),
}

pub(crate) struct Impact {
    number: u32,
    pub is_new: bool,
    pub met: [Option<u64>; 2],
    pub too_dear: [Option<u64>; 2],
    pub lacks: [usize; 2],
}

pub struct Changed {
    pub need: String,
    pub budget: Option<u64>,
    pub met: [Option<u64>; 2],
    pub too_dear: [Option<u64>; 2],
    pub lacks: [usize; 2],
}

const MAX_GAP_IDS: usize = 4096;

struct GapTotals {
    through: usize,
    counts: Vec<u32>,
    too_dear: usize,
}

pub struct Gaps {
    pub missing_count: usize,
    pub missing: Vec<Missing>,
    pub too_dear_count: usize,
    pub too_dear: Vec<(String, u64, u64)>,
}

pub struct Missing {
    pub thing: String,
    pub people: usize,
    pub needs: Vec<String>,
}

impl Document {
    fn number(&self, name: &str) -> Option<u32> {
        self.named(name).map(|(number, _)| number)
    }

    fn named(&self, name: &str) -> Option<(u32, String)> {
        let mut found = None;
        let number = self.names.find(name, |number| {
            found = self
                .text
                .line(self.starts[number as usize].into())
                .ok()
                .filter(|line| line.split_whitespace().nth(1) == Some(name));
            found.is_some()
        })?;
        Some((number, found?))
    }

    pub fn get<T>(&self, name: &str, look: impl FnOnce(&Statement, u64) -> T) -> Option<T> {
        let (number, line) = self.named(name)?;
        self.show_line(number, &line, look)
    }

    fn show<T>(&self, number: u32, look: impl FnOnce(&Statement, u64) -> T) -> Option<T> {
        let at = self.starts[number as usize];
        self.show_line(number, &self.text.line(at.into()).ok()?, look)
    }

    fn show_line<T>(&self, number: u32, line: &str, look: impl FnOnce(&Statement, u64) -> T) -> Option<T> {
        let at = self.starts[number as usize];
        let mut statement = self.indexed(at, line)?;
        statement.retracted = self.retracted[number as usize] != 0;
        Some(look(&statement, at.into()))
    }

    fn indexed<'a>(&'a self, at: u32, line: &'a str) -> Option<Statement<'a>> {
        if !self.wide.is_empty() {
            let i = self.wide.partition_point(|row| row[0] < at);
            if i < self.wide.len() && self.wide[i][0] == at {
                let mut words = line.split_whitespace();
                let name = words.nth(1)?;
                let by = words.nth(1)?;
                if let Some(product) = self.market.listing(self.wide[i][1], name, by) {
                    return Some(product);
                }
            }
        }
        parse_line(line).ok()?
    }

    pub fn about<T>(&self, name: &str, most: usize, mut look: impl FnMut(&Statement) -> T) -> (usize, Vec<T>) {
        let last = self.number(name).map_or(0, |number| self.last_about[number as usize]);
        let link = |at: u32| (at > 0).then(|| self.about[at as usize - 1]);
        let all = || std::iter::successors(link(last), |[_, before]| link(*before)).map(|[number, _]| number);
        let mut shown: Vec<T> = all().take(most).filter_map(|number| self.show(number, |s, _| look(s))).collect();
        shown.reverse();
        (all().count(), shown)
    }

    fn each<T: Send + Default>(&self, look: impl Fn(&mut T, usize, &str) + Sync) -> Result<Vec<T>, String> {
        let work = |share: Range<usize>| {
            let (mut made, mut number) = (T::default(), share.start);
            let end = if share.end < self.starts.len() { self.starts[share.end].into() } else { u64::MAX };
            let read = self.text.lines(self.starts[share.start].into()..end, |at, line| {
                if number < self.starts.len() && u64::from(self.starts[number]) == at {
                    look(&mut made, number, line);
                    number += 1;
                }
            });
            read.map(|_| made).map_err(|e| e.to_string())
        };
        side_by_side(self.starts.len(), work).into_iter().collect()
    }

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

    fn product<T>(&self, product: u32, look: impl FnOnce(&Statement) -> T) -> Option<T> {
        let at = self.market.line(product);
        Some(look(&self.indexed(at as u32, &self.text.line(at).ok()?)?))
    }

    pub fn misnamed(&self, line: &str) -> Vec<(String, Vec<String>)> {
        let Ok(Some(statement)) = parse_line(line) else { return Vec::new() };
        let words = |name: &str| -> BTreeSet<String> { name.split(['-', '.']).map(str::to_lowercase).collect() };
        let things = statement.gives.iter().chain(&statement.wants);
        let new = things.filter(|thing| self.market.find(thing).is_none()).map(|thing| (thing, words(thing)));
        let like = |(thing, own): (&&str, BTreeSet<String>)| {
            let is_like = |other: &String| {
                let others = words(other);
                own.is_subset(&others) || others.is_subset(&own)
            };
            (thing.to_string(), self.market.names().filter(is_like).take(3).collect())
        };
        new.map(like).filter(|(_, others): &(_, Vec<_>)| !others.is_empty()).collect()
    }

    pub fn needs_of(&self, who: &str, met: bool, most: usize) -> impl Iterator<Item = String> {
        let wanted = move |need: &usize| self.demand.is_solved(*need) == met;
        let name = move |need| {
            let name = |s: &Statement, _| (s.by == who && !s.retracted).then(|| s.name.to_string());
            self.show(self.demand.number(need), name)?
        };
        self.demand.of(who).filter(wanted).filter_map(name).take(most)
    }

    fn judge(&mut self, statement: &Statement, at: u32, take_back: bool) {
        let good = match statement.kind {
            "evidence" if statement.level >= EVIDENCE_RANK as usize => true,
            "complaint" => false,
            _ => return,
        };
        for name in &statement.about {
            let judged = |target: &Statement, line| (target.kind == "product" && target.by != statement.by, line);
            if let Some((true, product)) = self.get(name, judged) {
                let product = self.market.product(product);
                self.demand.change(product, JUDGED, statement.by);
                self.market.judge(product, statement.by, (at, good), take_back);
            }
        }
    }
}

impl lines::records::RecordDocument for Document {
    const DOMAIN: &'static str = "kimjooyoon/needs";
}

impl lines::Document for Document {
    const SOURCE: &'static str = env!("SOURCE");

    fn new(text: Text) -> Self {
        Document {
            text,
            starts: Array::default(),
            wide: Array::default(),
            names: Table::default(),
            retracted: Array::default(),
            last_about: Array::default(),
            about: Array::default(),
            market: Market::default(),
            demand: Demand::default(),
            before: Vec::new(),
            external_listed: None,
            totals: Default::default(),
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
            vec![&mut self.starts, &mut self.wide, &mut self.retracted, &mut self.last_about, &mut self.about];
        parts.extend(self.names.parts());
        parts.extend(self.market.parts());
        parts.extend(self.demand.parts());
        parts
    }

    fn prepare(&mut self, question: &str) -> Result<usize, String> {
        Ok(if matches!(question, "gaps" | "diff") { self.settle(question == "diff") } else { 0 })
    }

    fn supposes(question: &str) -> bool {
        question == "diff"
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
            self.totals.take();
            let target_line = self.text.line(self.starts[number as usize].into()).map_err(|e| e.to_string())?;
            if std::mem::replace(&mut self.retracted[number as usize], 1) == 0
                && let Some(target) = parse_line(&target_line)?
            {
                if target.kind == "product" {
                    let product = self.market.product(self.starts[number as usize].into());
                    self.market.retract(product);
                    self.demand.change(product, RETRACTED, statement.by);
                }
                self.judge(&target, self.starts[number as usize], true);
            }
            return Ok(());
        }
        self.judge(&statement, at as u32, false);
        if statement.kind == "product" {
            let product = self.market.add(at, &statement);
            if statement.takes.len() + statement.gives.len() >= 64
                && statement.cost.is_some()
                && statement.from.is_empty()
                && statement.about.is_empty()
                && statement.wants.is_empty()
                && statement.budget.is_none()
                && statement.liked.is_none()
                && statement.level == 0
                && statement.text.is_empty()
                && line.split_whitespace().skip(2).take(2).eq(["by", statement.by])
            {
                self.wide.push([at as u32, product]);
            }
            self.demand.change(product, ADDED, statement.by);
        }
        let number = self.starts.len() as u32;
        for target in statement.about.iter().filter_map(|name| self.number(name)).collect::<BTreeSet<_>>() {
            self.about.push([number, self.last_about[target as usize]]);
            self.last_about[target as usize] = self.about.len() as u32;
        }
        if statement.kind == "need" {
            let mut numbers = |things: &[&str]| -> Vec<u32> { things.iter().map(|s| self.market.number(s)).collect() };
            let (has, wants) = (numbers(&statement.has), numbers(&statement.wants));
            self.demand.add(number, statement.by, &has, &wants);
        }
        self.last_about.push(0);
        self.names.push(statement.name);
        self.starts.push(at as u32);
        self.retracted.push(0);
        Ok(())
    }
}

fn side_by_side<T: Send>(count: usize, work: impl Fn(Range<usize>) -> T + Sync) -> Vec<T> {
    let workers = thread::available_parallelism().map_or(1, |n| n.get());
    let share = count.div_ceil(workers).max(1);
    let work = &work;
    thread::scope(|scope| {
        let shares = (0..count).step_by(share).map(|start| start..count.min(start + share));
        let running: Vec<_> = shares.map(|share| scope.spawn(move || work(share))).collect();
        running.into_iter().map(|part| part.join().expect("no panic")).collect()
    })
}

pub(crate) fn number(digits: &str) -> Result<u64, String> {
    digits.parse().ok().filter(|n| *n <= 1_000_000_000).ok_or(format!("{digits} isn't a whole number up to 1000000000"))
}
