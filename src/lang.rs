use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::thread;

use lines::events::{self, LONG_NAME, NAME};
use lines::{Array, Part, Signer, Table, Text};

use crate::ask::Known;
use crate::demand::{ADDED, Demand, JUDGED, Outcome, RETRACTED};
use crate::market::{Market, MissingIds, Plan};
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

    fn outcomes(&self, needs: &[usize]) -> Vec<Vec<(usize, Outcome, u64)>> {
        if needs.is_empty() {
            return Vec::new();
        }
        let plan = |need: usize, s: &Statement| {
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
            let mut last: Option<(u32, MissingIds)> = None;
            let outcome = |need: &usize| {
                let number = self.demand.number(*need);
                if self.retracted[number as usize] != 0 {
                    return None;
                }
                let id = self.demand.list_id(*need);
                if let Some((prior, lacking)) = &last
                    && *prior == id
                {
                    return (!self.demand.lacks(*need, lacking))
                        .then(|| (*need, Outcome::Lacks(lacking.clone()), u64::MAX));
                }
                let (has, wants) = self.demand.need(*need);
                let Some(lacking) = walk.lacking(has, wants) else {
                    return self.show(number, |s, _| plan(*need, s));
                };
                let (_, lacking) = last.insert((id, lacking));
                (!self.demand.lacks(*need, lacking)).then(|| (*need, Outcome::Lacks(lacking.clone()), u64::MAX))
            };
            needs.iter().filter_map(outcome).collect()
        };
        if needs.len() < 64 {
            return vec![work(needs)];
        }
        side_by_side(needs.len(), |share| work(&needs[share]))
    }

    #[cfg(test)]
    pub fn opened(&self) -> (Option<usize>, Vec<usize>, Vec<usize>, [std::time::Duration; 2]) {
        let changed = self.demand.changed();
        let reach = (!changed.is_empty()).then(|| self.market.reach_of(&changed));
        let cost = |product| self.market.cost(product);
        let start = std::time::Instant::now();
        let open = self.demand.open(reach.as_ref(), cost);
        let indexed = start.elapsed();
        let scanned = self.demand.open_by_scan(reach.as_ref(), cost);
        let times = [indexed, start.elapsed() - indexed];
        (reach.and_then(|reach| self.demand.candidate_count(&reach)), open, scanned, times)
    }

    #[cfg(test)]
    pub fn known(&self) -> Vec<(Option<Outcome>, u64)> {
        (0..self.demand.len()).map(|need| (self.demand.known(need), self.plan_cost(need))).collect()
    }

    #[cfg(test)]
    pub fn index_bytes(&self) -> usize {
        self.demand.index_bytes()
    }

    fn settle(&mut self, for_diff: bool) -> usize {
        let changed = self.demand.changed();
        let reach = (!changed.is_empty()).then(|| self.market.reach_of(&changed));
        let open = self.demand.open(reach.as_ref(), |product| self.market.cost(product));
        let outcomes = self.outcomes(&open);
        if for_diff {
            self.before = outcomes
                .iter()
                .flatten()
                .map(|&(need, ..)| {
                    let prior = if self.demand.is_unknown(need) {
                        Prior::New
                    } else if self.demand.is_solved(need) {
                        Prior::Met(self.plan_cost(need))
                    } else if self.demand.is_too_dear(need) {
                        Prior::TooDear(self.plan_cost(need))
                    } else {
                        Prior::Unmet(self.demand.lacking(need).len())
                    };
                    (need, prior)
                })
                .collect();
        }
        if outcomes.iter().any(|batch| !batch.is_empty()) || !changed.is_empty() {
            self.demand.settle(outcomes.into_iter().flatten());
            if !changed.is_empty() || !self.extend_totals(&open) {
                self.totals.take();
            }
        }
        open.len() + changed.len()
    }

    fn extend_totals(&mut self, open: &[usize]) -> bool {
        let Some(totals) = self.totals.get_mut() else { return true };
        if open.len() > 64 || open.iter().any(|&i| i < totals.through && !self.demand.is_unknown(i)) {
            return false;
        }
        let active = |i| self.retracted[self.demand.number(i) as usize] == 0;
        let mut budget = MAX_GAP_IDS * 2;
        for i in (totals.through..self.demand.len()).filter(|&i| active(i)) {
            totals.too_dear += usize::from(self.demand.is_too_dear(i));
            let Some(added) = self.demand.new_missing(i, active, &mut budget) else { return false };
            for id in added {
                let at = id as usize;
                if at >= MAX_GAP_IDS {
                    return false;
                }
                if at >= totals.counts.len() {
                    totals.counts.resize(at + 1, 0);
                }
                totals.counts[at] += 1;
            }
        }
        totals.through = self.demand.len();
        true
    }

    fn gap_counts(&self) -> (Vec<(u32, usize)>, usize) {
        if let Some(totals) = self.totals.get() {
            let people = totals
                .counts
                .iter()
                .enumerate()
                .filter_map(|(i, &n)| (n > 0).then_some((i as u32, n as usize)))
                .collect();
            return (people, totals.too_dear);
        }
        let (people, too_dear) = self.demand.people(|i| self.retracted[self.demand.number(i) as usize] == 0);
        let width = people.iter().map(|&(id, _)| id as usize + 1).max().unwrap_or(0);
        if width <= MAX_GAP_IDS {
            let mut counts = vec![0; width];
            for &(id, n) in &people {
                counts[id as usize] = n as u32;
            }
            let _ = self.totals.set(GapTotals { through: self.demand.len(), counts, too_dear });
        }
        (people, too_dear)
    }

    pub fn gaps(&self, shown: usize, each: usize) -> Gaps {
        let active = |need| self.retracted[self.demand.number(need) as usize] == 0;
        let needs = || (0..self.demand.len()).filter(|&i| active(i));
        let (mut most, too_dear_count) = self.gap_counts();
        let missing_count = most.len();
        let rank = |(thing, count): &(u32, usize)| (Reverse(*count), *thing);
        if shown < missing_count {
            most.select_nth_unstable_by_key(shown, rank);
            most.truncate(shown);
        }
        most.sort_unstable_by_key(rank);
        let places = (most.len() > 4)
            .then(|| most.iter().enumerate().map(|(at, (thing, _))| (*thing, at)).collect::<HashMap<_, _>>());
        let place = |thing: u32| match &places {
            None => most.iter().position(|&(id, _)| id == thing),
            Some(index) => index.get(&thing).copied(),
        };
        let mut missing: Vec<Missing> = most
            .iter()
            .map(|(thing, count)| Missing { thing: self.market.name(*thing), people: *count, needs: Vec::new() })
            .collect();
        let name = |need: usize| self.show(self.demand.number(need), |s, _| s.name.to_string()).unwrap_or_default();
        let mut remaining = if each == 0 { 0 } else { missing.len() };
        let mut scan = 0..self.demand.len();
        let narrow = |scan: &mut Range<usize>, missing: &[Missing]| {
            if scan.len() >= 1024
                && let Some(i) = missing.iter().position(|m| m.needs.len() < each)
                && let Some(run) = self.demand.only_run(most[i].0)
            {
                scan.start = scan.start.max(run.start);
                scan.end = run.end;
            }
        };
        if remaining == 1 {
            narrow(&mut scan, &missing);
        }
        while remaining != 0
            && let Some(need) = scan.find(|&i| active(i))
        {
            let mut sample = None;
            let mut lacking = self.demand.lacking(need);
            while let Some(thing) = lacking.next() {
                if let Some(at) = place(thing)
                    && missing[at].needs.len() < each
                {
                    let item = if lacking.len() == 0 {
                        sample.take().unwrap_or_else(|| name(need))
                    } else {
                        sample.get_or_insert_with(|| name(need)).clone()
                    };
                    missing[at].needs.push(item);
                    if missing[at].needs.len() == each {
                        remaining -= 1;
                        if remaining == 1 {
                            narrow(&mut scan, &missing);
                        }
                    }
                }
            }
        }
        let mut too_dear = Vec::new();
        for need in needs().filter(|&i| self.demand.is_too_dear(i)).take(shown.min(too_dear_count)) {
            let cost = self.plan_cost(need);
            if let Some(Some(item)) =
                self.show(self.demand.number(need), |s, _| Some((s.name.to_string(), cost, s.budget?)))
            {
                too_dear.push(item);
            }
        }
        Gaps { missing_count, missing, too_dear_count, too_dear }
    }

    pub(crate) fn impacts(&self) -> impl Iterator<Item = Impact> {
        self.before.iter().filter_map(|&(index, before)| {
            let (mut met, mut too_dear, mut lacks) = ([None; 2], [None; 2], [0; 2]);
            match before {
                Prior::New => {}
                Prior::Met(cost) => met[0] = Some(cost),
                Prior::TooDear(cost) => too_dear[0] = Some(cost),
                Prior::Unmet(count) => lacks[0] = count,
            }
            met[1] = self.demand.is_solved(index).then(|| self.plan_cost(index));
            too_dear[1] = self.demand.is_too_dear(index).then(|| self.plan_cost(index));
            lacks[1] = self.demand.lacking(index).len();
            let is_new = matches!(before, Prior::New);
            if met[0] == met[1] && too_dear[0] == too_dear[1] && lacks[0] == lacks[1] && !is_new {
                return None;
            }
            let number = self.demand.number(index);
            if self.retracted[number as usize] != 0 {
                return None;
            }
            Some(Impact { number, is_new, met, too_dear, lacks })
        })
    }

    pub(crate) fn describe(&self, impact: &Impact) -> Option<Changed> {
        let (need, budget) = self.show(impact.number, |s, _| (s.name.to_string(), s.budget))?;
        Some(Changed { need, budget, met: impact.met, too_dear: impact.too_dear, lacks: impact.lacks })
    }

    pub fn changed(&self) -> Vec<Changed> {
        self.impacts().filter_map(|impact| self.describe(&impact)).collect()
    }

    fn plan_cost(&self, need: usize) -> u64 {
        self.demand
            .buys(need)
            .map(|product| match self.market.cost(product) {
                u64::MAX => self.product(product, |s| s.cost).flatten().unwrap_or(0),
                cost => cost,
            })
            .sum()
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

    pub fn says(&self, who: &str, product: &str) -> Option<bool> {
        self.market.says(who, self.market.product(self.get(product, |_, at| at)?))
    }

    pub fn against(&self, product: &str) -> u32 {
        self.get(product, |_, at| at).map_or(0, |at| self.market.people(self.market.product(at))[0])
    }

    pub fn plan(&self, need: &Statement) -> Result<Plan, Vec<String>> {
        let is_liked = |product| need.liked.is_none_or(|least| self.said(product) >= least as i64);
        self.market.plan(&self.text, need, is_liked)
    }

    pub fn score(&self, product: u32, enough: i64, praise: impl Fn(&Statement, i64) -> Option<i64>) -> i64 {
        self.product(product, |s| praise(s, enough)).flatten().unwrap_or_else(|| self.said(product))
    }

    fn said(&self, product: u32) -> i64 {
        let [against, for_it] = self.market.people(product).map(i64::from);
        for_it - against
    }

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

pub(crate) fn number(digits: &str) -> Result<u64, String> {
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

#[test]
fn gap_totals_follow_appends_and_rebuild_after_invalidations() {
    use lines::Document as _;
    let mut doc = Document::new(Text::Memory(String::new()));
    let mut text = String::new();
    let mut apply = |batch: &str, kept: bool| {
        let mut at = text.len() as u64;
        text.push_str(batch);
        *doc.text() = Text::Memory(text.clone());
        for line in batch.lines() {
            doc.add(at, line).unwrap();
            at += line.len() as u64 + 1;
        }
        doc.prepare("gaps").unwrap();
        assert_eq!(doc.totals.get().is_some(), kept);
        let mut fresh = Document::new(Text::Memory(text.clone()));
        Text::Memory(text.clone()).lines(0..u64::MAX, |at, line| fresh.add(at, line).unwrap()).unwrap();
        fresh.prepare("gaps").unwrap();
        let summary = |d: &Document| {
            let g = d.gaps(100, 10);
            (
                g.missing_count,
                g.too_dear_count,
                g.missing.into_iter().map(|m| (m.thing, m.people, m.needs)).collect::<Vec<_>>(),
                g.too_dear,
            )
        };
        assert_eq!(summary(&doc), summary(&fresh));
        assert_eq!(doc.gaps(0, 0).missing_count, fresh.gaps(0, 0).missing_count);
    };
    apply("product p by m gives paid cost=5\nneed a by ann wants x y\n", false);
    apply(
        "need b by ann wants y z\nneed c by bob wants z\nneed d by bob wants z x\nneed e by cy wants paid cost<=1\n",
        true,
    );
    apply("retract b by ann\n", false);
    apply("need f by ann wants z x\n", true);
    apply("product q by m gives z cost=1\n", false);
    apply("retract q by m\n", false);
    apply("retract e by cy\n", false);
    let batch = |n: usize, prefix: &str| {
        (0..n).map(|i| format!("need {prefix}{i} by {prefix}agent{i} wants x z\n")).collect::<String>()
    };
    apply(&batch(64, "small"), true);
    apply(&batch(65, "large"), false);
    apply("retract small9 by smallagent9\nretract large63 by largeagent63\n", false);
    apply("need next by largeagent63 wants z\n", true);
}

#[test]
fn gap_updates_bound_owner_history_and_sparse_storage() {
    use lines::Document as _;
    let mut doc = Document::new(Text::Memory(String::new()));
    let mut append = |line: &str| {
        let Text::Memory(text) = doc.text() else { unreachable!() };
        let at = text.len();
        text.push_str(line);
        text.push('\n');
        doc.add(at as u64, line).unwrap();
        doc.prepare("gaps").unwrap();
        let kept = doc.totals.get().is_some();
        let n = doc.gaps(0, 0).missing_count;
        (kept, n, doc.totals.get().is_some())
    };
    let goals = (0..MAX_GAP_IDS).map(|i| format!("g{i}")).collect::<Vec<_>>().join(" ");
    assert_eq!(append(&format!("need a by ann wants {goals}")), (false, MAX_GAP_IDS, true));
    assert_eq!(append(&format!("need b by ann wants {goals}")), (false, MAX_GAP_IDS, true));
    assert_eq!(append("need c by cy wants extra"), (false, MAX_GAP_IDS + 1, false));
}
