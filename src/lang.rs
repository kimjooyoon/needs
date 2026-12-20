//! The Needs Language: one statement on a line.
//!
//! ```text
//! KIND NAME by WHO [from NAME..] [about NAME..] [has THING..] [wants THING..]
//!     [takes THING..] [gives THING..] [cost=N] [cost<=N] [liked=N] [every=DAYS] [level=LEVEL] ["TEXT"]
//! retract NAME by WHO ["TEXT"]
//! ```
//!
//! A need with `liked=N` takes only products that N more people speak for than against. A person
//! speaks for a product by evidence about it that is at least `executed`, and against it by a
//! complaint about it; their last word counts, unless they take it back, and that of its maker doesn't. This is asked when a need is solved or
//! ordered, not to find out what is missing: a new product wouldn't be liked yet.
//! Nobody's needs are met by a product that they speak against themselves.
//!
//! A need with `every=N` comes back N days after it was met. This language knows no days: who buys counts them.
//!
//! A document only grows. A statement refers to earlier ones, and a wrong one is
//! retracted by a later one.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::thread;

use lines::events::{self, LONG_NAME, NAME};
use lines::{Array, Part, Signer, Table, Text};

use crate::ask::Known;
use crate::demand::{ADDED, Demand, JUDGED, Outcome, RETRACTED};
use crate::market::{Market, Plan};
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
    pub every: Option<u64>,
    pub level: usize,
    pub text: &'a str,
    pub retracted: bool,
}

/// What is known of a document. The statements stay in the text, and are read from it when they are needed.
pub struct Document {
    pub text: Text,
    /// Where each statement's line starts. A statement's number is its place here.
    starts: Array<u32>,
    // Line offset and product number for large listings whose remaining
    // fields are fully represented by their header, price and links.
    wide: Array<[u32; 2]>,
    names: Table,
    /// For each statement, 1 if it is retracted.
    retracted: Array<u8>,
    /// For each statement, the place in `about` after the last mention of it, or 0.
    last_about: Array<u32>,
    /// The number of a statement about another one, and the place after the mention before, or 0.
    about: Array<[u32; 2]>,
    market: Market,
    demand: Demand,
    /// What was known of the needs before they were last settled for a `diff`.
    before: Vec<(usize, Option<Outcome>)>,
}

/// What statements change for a need. The costs are before and after them, if it could be met.
pub struct Changed {
    pub need: String,
    pub budget: Option<u64>,
    pub met: [Option<u64>; 2],
    /// What it costs now, if that is too much, and how many things it lacks.
    pub too_dear: Option<u64>,
    pub lacks: [usize; 2],
}

/// What can't be had, by how many people wait for it: one who writes many needs isn't more demand.
pub struct Gaps {
    pub missing_count: usize,
    pub missing: Vec<Missing>,
    pub too_dear_count: usize,
    /// Needs, what they would cost, and what they may.
    pub too_dear: Vec<(String, u64, u64)>,
}

pub struct Missing {
    pub thing: String,
    pub people: usize,
    /// The first of the needs.
    pub needs: Vec<String>,
}

impl Document {
    /// The number of a statement.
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

    /// Shows a statement to `look`, if there is one with this name, with the position of its line.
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

    /// Shows the last statements about this one to `look`, in order. Returns how many there are too.
    pub fn about<T>(&self, name: &str, most: usize, mut look: impl FnMut(&Statement) -> T) -> (usize, Vec<T>) {
        let last = self.number(name).map_or(0, |number| self.last_about[number as usize]);
        let link = |at: u32| (at > 0).then(|| self.about[at as usize - 1]);
        let all = || std::iter::successors(link(last), |[_, before]| link(*before)).map(|[number, _]| number);
        let mut shown: Vec<T> = all().take(most).filter_map(|number| self.show(number, |s, _| look(s))).collect();
        shown.reverse();
        (all().count(), shown)
    }

    /// Works on all statements, side by side. `look` gets the number and the line of each, and puts together
    /// what is to be known of them. The results are in the order of the document.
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

    /// Plans these needs, side by side. Gives those for which something else comes out than is known.
    fn outcomes(&self, needs: &[usize]) -> Vec<(usize, Outcome, u64)> {
        let plan = |need: usize, s: &Statement| {
            // (how liked a product is counts when it is bought: no new one would be liked any more)
            let plan = self.market.plan(&self.text, s, |_| true);
            let horizon = plan.as_ref().map_or(u64::MAX, |plan| plan.horizon);
            let outcome = match plan {
                Err(lacking) => Outcome::Lacks(lacking.iter().filter_map(|thing| self.market.find(thing)).collect()),
                Ok(plan) if s.budget.is_some_and(|budget| plan.cost > budget) => Outcome::TooDear(plan.products),
                Ok(plan) => Outcome::Solved(plan.products),
            };
            (need, outcome, horizon)
        };
        let work = |needs: &[usize]| -> Vec<_> {
            let mut walk = self.market.walk();
            let outcome = |need: &usize| {
                let number = self.demand.number(*need);
                if self.retracted[number as usize] != 0 {
                    return None;
                }
                let (has, wants) = self.demand.need(*need);
                match walk.lacking(has, wants) {
                    Some(lacking) if self.demand.lacks(*need, &lacking) => None,
                    Some(lacking) => Some((*need, Outcome::Lacks(lacking), u64::MAX)),
                    None => self.show(number, |s, _| plan(*need, s)),
                }
            };
            needs.iter().filter_map(outcome).collect()
        };
        if needs.len() < 64 {
            return work(needs);
        }
        side_by_side(needs.len(), |share| work(&needs[share])).into_iter().flatten().collect()
    }

    /// Finds out again what the needs lack that have changed, or whose market has. Returns how much work that was.
    fn settle(&mut self, for_diff: bool) -> usize {
        let changed = self.demand.changed();
        let reach = (!changed.is_empty()).then(|| self.market.reach_of(&changed));
        let open = self.demand.open(reach.as_ref(), |product| self.market.cost(product));
        let outcomes = self.outcomes(&open);
        if for_diff {
            self.before = outcomes.iter().map(|(need, ..)| (*need, self.demand.known(*need))).collect();
        }
        if !outcomes.is_empty() || !changed.is_empty() {
            self.demand.settle(outcomes);
        }
        open.len() + changed.len()
    }

    /// What the needs lacked when they were last settled.
    pub fn gaps(&self, shown: usize, each: usize) -> Gaps {
        let needs = || {
            let is_there = |need: &usize| self.retracted[self.demand.number(*need) as usize] == 0;
            (0..self.demand.len()).filter(is_there)
        };
        let waits = |need| self.demand.lacking(need).map(move |thing| (thing, self.demand.who(need)));
        let mut waits: Vec<(u32, u32)> = needs().flat_map(waits).collect();
        waits.sort_unstable();
        waits.dedup();
        let mut most: Vec<(u32, usize)> = waits.chunk_by(|a, b| a.0 == b.0).map(|all| (all[0].0, all.len())).collect();
        let missing_count = most.len();
        most.sort_by_key(|(thing, count)| (Reverse(*count), *thing));
        most.truncate(shown);
        let places: HashMap<u32, usize> = most.iter().enumerate().map(|(at, (thing, _))| (*thing, at)).collect();
        let mut missing: Vec<Missing> = most
            .iter()
            .map(|(thing, count)| Missing { thing: self.market.name(*thing), people: *count, needs: Vec::new() })
            .collect();
        let name = |need: usize| self.show(self.demand.number(need), |s, _| s.name.to_string()).unwrap_or_default();
        for need in needs() {
            for thing in self.demand.lacking(need) {
                if let Some(at) = places.get(&thing)
                    && missing[*at].needs.len() < each
                {
                    missing[*at].needs.push(name(need));
                }
            }
        }
        let dear: Vec<usize> = needs().filter(|need| self.demand.is_too_dear(*need)).collect();
        let show = |need: &usize| {
            let cost = self.demand.buys(*need).map(|product| self.cost(product)).sum();
            self.show(self.demand.number(*need), |s, _| Some((s.name.to_string(), cost, s.budget?)))?
        };
        let too_dear = dear.iter().take(shown).filter_map(show).collect();
        Gaps { missing_count, missing, too_dear_count: dear.len(), too_dear }
    }

    /// What the statements of a `diff` change for the needs.
    pub fn changed(&self) -> Vec<Changed> {
        let cost = |products: &[u32]| products.iter().map(|product| self.cost(*product)).sum::<u64>();
        let met = |outcome: &Option<Outcome>| match outcome {
            Some(Outcome::Solved(products)) => Some(cost(products)),
            _ => None,
        };
        let lacks = |outcome: &Option<Outcome>| match outcome {
            Some(Outcome::Lacks(things)) => things.len(),
            _ => 0,
        };
        let change = |(need, before): &(usize, Option<Outcome>)| {
            let after = self.demand.known(*need);
            let too_dear = match &after {
                Some(Outcome::TooDear(products)) => Some(cost(products)),
                _ => None,
            };
            let name = |s: &Statement, _| (!s.retracted).then(|| (s.name.to_string(), s.budget));
            let (need, budget) = self.show(self.demand.number(*need), name)??;
            let (met, lacks) = ([met(before), met(&after)], [lacks(before), lacks(&after)]);
            let is_new = before.is_none();
            let is_changed = met[0] != met[1] || lacks[0] != lacks[1] || is_new;
            is_changed.then_some(Changed { need, budget, met, too_dear, lacks })
        };
        self.before.iter().filter_map(change).collect()
    }

    /// The cost of a product, even if it is retracted.
    fn cost(&self, product: u32) -> u64 {
        self.product(product, |s| s.cost).flatten().unwrap_or(0)
    }

    fn product<T>(&self, product: u32, look: impl FnOnce(&Statement) -> T) -> Option<T> {
        let at = self.market.line(product);
        Some(look(&self.indexed(at as u32, &self.text.line(at).ok()?)?))
    }

    /// For each thing in a line that nobody spoke of before: the things that others call by some of its words, or by
    /// more. Who gives `german-translation` doesn't meet who wants `german`.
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

    /// The needs of somebody, the last one first: all that could be met when they were last settled, or so many
    /// of the others.
    pub fn needs_of(&self, who: &str, met: bool, most: usize) -> impl Iterator<Item = String> {
        let wanted = move |need: &usize| self.demand.is_solved(*need) == met;
        let name = move |need| {
            let name = |s: &Statement, _| (s.by == who && !s.retracted).then(|| s.name.to_string());
            self.show(self.demand.number(need), name)?
        };
        self.demand.of(who).filter(wanted).filter_map(name).take(most)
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
                let product = self.market.product(product);
                self.demand.change(product, JUDGED, statement.by);
                self.market.judge(product, statement.by, (at, good), take_back);
            }
        }
    }

    /// Does somebody speak for this product, or against it?
    pub fn says(&self, who: &str, product: &str) -> Option<bool> {
        self.market.says(who, self.market.product(self.get(product, |_, at| at)?))
    }

    /// How many people speak against this product.
    pub fn against(&self, product: &str) -> u32 {
        self.get(product, |_, at| at).map_or(0, |at| self.market.people(self.market.product(at))[0])
    }

    /// The products that meet a need, or else the things that nobody makes.
    pub fn plan(&self, need: &Statement) -> Result<Plan, Vec<String>> {
        let is_liked = |product| need.liked.is_none_or(|least| self.said(product) >= least as i64);
        self.market.plan(&self.text, need, is_liked)
    }

    /// How liked a product is: what `praise` says, or else how many more people speak for it than against it. It can stop to
    /// count when it has `enough`.
    pub fn score(&self, product: u32, enough: i64, praise: impl Fn(&Statement, i64) -> Option<i64>) -> i64 {
        self.product(product, |s| praise(s, enough)).flatten().unwrap_or_else(|| self.said(product))
    }

    fn said(&self, product: u32) -> i64 {
        let [against, for_it] = self.market.people(product).map(i64::from);
        for_it - against
    }

    /// The same, with only some of the products, and with other praise. What is known of each product is kept for the next
    /// needs of the same person.
    pub fn plan_with(
        &self,
        need: &Statement,
        known: &Known,
        takes: impl Fn(&Statement) -> bool,
        praise: impl Fn(&Statement, i64) -> Option<i64>,
    ) -> Result<Plan, Vec<String>> {
        self.plan_at_least(need, known, takes, praise, 0)
    }

    pub(crate) fn plan_at_least(
        &self,
        need: &Statement,
        known: &Known,
        takes: impl Fn(&Statement) -> bool,
        praise: impl Fn(&Statement, i64) -> Option<i64>,
        minimum: u32,
    ) -> Result<Plan, Vec<String>> {
        let is_liked = |product, least| self.score(product, least, &praise) >= least;
        let takes = |product| {
            let look = || {
                self.product(product, &takes).unwrap_or(false)
                    && need.liked.is_none_or(|least| is_liked(product, least as i64))
            };
            *known.borrow_mut().entry((product, need.liked)).or_insert_with(look)
        };
        if minimum <= 1 {
            return self.market.plan(&self.text, need, takes);
        }
        let buyer = crate::demand::hash(need.by) as u16;
        let price = |p| {
            let listed = self.market.cost(p);
            // Free and buyer-owned products do not create a paid offer.
            if listed > 0
                && listed < u64::from(minimum)
                && (!self.market.seller_matches(p, buyer) || self.product(p, |s| s.by != need.by) == Some(true))
            {
                u64::from(minimum)
            } else {
                listed
            }
        };
        self.market.plan_priced(&self.text, need, takes, price, Some(buyer))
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
            Some(_) if statement.kind != "retract" => Err(format!(
                "{} is defined already: take another name, also if that is of another kind or retracted",
                statement.name
            )),
            _ => Ok(Some(statement)),
        }
    }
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

/// Does work on so many things in shares, on all cores. The results are in order.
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

fn parse_line(line: &str) -> Result<Option<Statement<'_>>, String> {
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
    // (what is bought has the name of the need and of the product in it, and what is said of it has that one)
    let most = if ["need", "product"].contains(&kind) { NAME } else { LONG_NAME };
    let name = events::name(words.next().ok_or("a name is missing")?, most)?;
    let mut statement = Statement { kind, name, text, ..Statement::default() };
    let mut section = "";
    // (as in `deals`, what follows a `#` is for whoever reads it)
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
    // Who says a thing twice has said it once.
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

fn number(digits: &str) -> Result<u64, String> {
    // (small enough that sums of costs can't overflow)
    digits.parse().ok().filter(|n| *n <= 1_000_000_000).ok_or(format!("{digits} isn't a whole number up to 1000000000"))
}

#[test]
fn sparse_changes_match_fresh_plans() {
    use lines::Document as _;
    let mut text: String = (0..256).map(|i| format!("need n{i} by ann wants other\n")).collect();
    text += "need a by ann wants x y\nneed b by bob wants y cost<=3\n";
    let mut doc = Document::new(Text::Memory(text.clone()));
    let mut at = 0;
    for line in text.lines() {
        doc.add(at, line).unwrap();
        at += line.len() as u64 + 1;
    }
    doc.prepare("gaps").unwrap();
    for line in [
        "product p by cy takes x gives y cost=2",
        "product loop by cy takes y gives x cost=1",
        "product source by cy gives x cost=2",
        "complaint bad by ann about p level=executed",
        "retract bad by ann",
        "retract source by cy",
        "product alt by cy gives y cost=1",
        "retract p by cy",
    ] {
        let at = text.len() as u64;
        text += &format!("{line}\n");
        *doc.text() = Text::Memory(text.clone());
        doc.add(at, line).unwrap();
        doc.prepare("gaps").unwrap();
        let mut fresh = Document::new(Text::Memory(text.clone()));
        let mut offset = 0;
        for statement in text.lines() {
            fresh.add(offset, statement).unwrap();
            offset += statement.len() as u64 + 1;
        }
        fresh.prepare("gaps").unwrap();
        for i in 0..doc.demand.len() {
            assert_eq!(doc.demand.known(i), fresh.demand.known(i), "{i} after {line}");
        }
    }
}

#[test]
fn wide_listings_match_full_parsing_including_fallbacks() {
    use lines::Document as _;
    let names = (0..64).map(|i| format!("재료{i}")).collect::<Vec<_>>();
    let all = names.join(" ");
    let data = format!(
        "product base by worker gives one cost=1\nproduct small by worker gives {} cost=2\nproduct full by 공급자 takes 재료1 재료1 gives {all} 재료1 cost=0 # description\nproduct wide by bob takes {all} gives one two cost=3\nproduct note by bob gives {all} cost=3 \"description\"\nproduct later gives {all} by bob cost=4\nproduct free by bob gives {all}\nproduct meta by bob from base about wide gives {all} cost=4 liked=2 cost<=5\nproduct gone by bob gives {all} cost=8\nretract gone by bob\n",
        names[..63].join(" ")
    );
    let mut doc = Document::new(Text::Memory(data.clone()));
    Text::Memory(data.clone()).lines(0..u64::MAX, |at, line| doc.add(at, line).unwrap()).unwrap();
    assert_eq!(doc.wide.len(), 3);
    let mut start = 0;
    for line in data.lines().take(9) {
        let mut expected = parse_line(line).unwrap().unwrap();
        expected.retracted = expected.name == "gone";
        doc.get(expected.name, |s, at| {
            assert_eq!(start, at);
            assert_eq!(s, &expected);
        })
        .unwrap();
        expected.retracted = false;
        doc.product(doc.market.product(start), |s| assert_eq!(s, &expected)).unwrap();
        start += line.len() as u64 + 1;
    }
}
