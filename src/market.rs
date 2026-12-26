use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use lines::{Array, Map, Part, Table, Text};

use crate::lang::Statement;

pub struct Reach {
    before: Vec<bool>,
    from_nothing: bool,
    after: Vec<bool>,
}

impl Reach {
    pub fn affected(&self, end: usize) -> impl Iterator<Item = usize> + '_ {
        (0..end).filter(|&thing| self.after[thing])
    }

    pub fn concerns(&self, mut has: impl Iterator<Item = u32>, mut wants: impl Iterator<Item = u32>) -> bool {
        wants.any(|id| self.after[id as usize]) && (self.from_nothing || has.any(|id| self.before[id as usize]))
    }
}

#[derive(Default)]
pub struct Market {
    products: Array<Product>,
    links: Array<Link>,
    things: Table,
    names: Array<u8>,
    ends: Array<Thing>,
    sources: Array<u32>,
    sellers: Array<[u16; 64]>,
    masks: Array<u64>,
    said: Map<(u32, bool)>,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Thing {
    end: u32,
    taken: u32,
    given: u32,
    first: u32,
    bound: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Product {
    line: u32,
    cost: u32,
    takes: u32,
    gives: u32,
    people: [u32; 2],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Link {
    thing: u32,
    product: u32,
    next: u32,
}

const NONE: u32 = u32::MAX;
const RETRACTED: u32 = u32::MAX;

#[derive(Debug, PartialEq)]
pub struct Plan {
    pub steps: Vec<String>,
    pub products: Vec<u32>,
    pub cost: u64,
    pub horizon: u64,
    pub(crate) stable_from: Option<u64>,
    /// The most that waited at once in the search for the cheapest way: 0 when the first sellers answered without one.
    pub queued: usize,
    #[cfg(test)]
    pub looks: usize,
}

type Best = HashMap<u32, (u64, Option<u32>)>;

#[derive(Clone)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub enum MissingIds {
    Inline { ids: [u32; 3], len: u8 },
    Shared(std::sync::Arc<[u32]>),
}

impl FromIterator<u32> for MissingIds {
    fn from_iter<T: IntoIterator<Item = u32>>(source: T) -> Self {
        let mut iter = source.into_iter();
        let mut ids = [0; 3];
        for (i, slot) in ids.iter_mut().enumerate() {
            let Some(id) = iter.next() else {
                return Self::Inline { ids, len: i as u8 };
            };
            *slot = id;
        }
        match iter.next() {
            None => Self::Inline { ids, len: 3 },
            Some(next) => Self::Shared(ids.into_iter().chain([next]).chain(iter).collect()),
        }
    }
}

impl std::ops::Deref for MissingIds {
    type Target = [u32];

    fn deref(&self) -> &[u32] {
        match self {
            Self::Inline { ids, len } => &ids[..*len as usize],
            Self::Shared(ids) => ids,
        }
    }
}

pub struct Walk<'a> {
    market: &'a Market,
    seen: Vec<bool>,
    found: Vec<u32>,
    things: Vec<u32>,
    processed: usize,
    held: Vec<u32>,
    complete: bool,
    base_complete: bool,
}

impl Walk<'_> {
    pub fn lacking(
        &mut self,
        has: impl Iterator<Item = u32> + Clone,
        wants: impl Iterator<Item = u32>,
    ) -> Option<MissingIds> {
        if !self.base_complete {
            return None;
        }
        if !has.clone().eq(self.held.iter().copied()) {
            for &thing in &self.things[..self.processed] {
                for taker in self.market.takers(thing) {
                    self.found[taker as usize] -= 1;
                }
            }
            for thing in self.things.drain(..) {
                self.seen[thing as usize] = false;
            }
            self.processed = 0;
            self.held.clear();
            for thing in has {
                self.held.push(thing);
                self.get(thing);
            }
            self.complete = self.explore(Vec::new());
        }
        if !self.complete {
            return None;
        }
        let lacking: MissingIds = wants.filter(|thing| !self.seen[*thing as usize]).collect();
        (!lacking.is_empty()).then_some(lacking)
    }

    fn get(&mut self, thing: u32) {
        if !std::mem::replace(&mut self.seen[thing as usize], true) {
            self.things.push(thing);
        }
    }

    fn explore(&mut self, mut ready: Vec<u32>) -> bool {
        let market = self.market;
        loop {
            for number in ready.drain(..) {
                let product = market.products[number as usize];
                if product.cost == RETRACTED {
                    continue;
                }
                if product.people[0] > 0 {
                    return false;
                }
                for link in market.links.slice(market.gives(number)) {
                    self.get(link.thing);
                }
            }
            let Some(&thing) = self.things.get(self.processed) else { return true };
            self.processed += 1;
            for taker in market.takers(thing) {
                let count = &mut self.found[taker as usize];
                *count += 1;
                if *count as usize == market.takes(taker).len() {
                    ready.push(taker);
                }
            }
        }
    }
}

const LOOKS: usize = 1 << 16;
const PARTS: u64 = 5040;

struct Offer {
    cost: u64,
    product: u32,
    takes: u128,
    gives: u128,
}

struct Fit {
    offers: Vec<Offer>,
    givers: Vec<Vec<usize>>,
    shares: Vec<u64>,
    widest: u64,
    looks: usize,
    chosen: Vec<usize>,
    tried: Vec<bool>,
    under: u64,
    found: Option<(u64, Vec<u32>)>,
}

fn bits(mut mask: u128) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let bit = (mask != 0).then(|| mask.trailing_zeros() as usize)?;
        mask &= mask - 1;
        Some(bit)
    })
}

impl Fit {
    fn new(offers: Vec<Offer>, things: usize, budget: u64) -> Self {
        let mut givers = vec![Vec::new(); things];
        for (at, offer) in offers.iter().enumerate() {
            bits(offer.gives).for_each(|thing| givers[thing].push(at));
        }
        Fit {
            givers,
            shares: vec![0; things],
            widest: offers.iter().map(|offer| offer.gives.count_ones()).max().unwrap_or(1).into(),
            looks: LOOKS,
            chosen: Vec::new(),
            tried: vec![false; offers.len()],
            under: (budget + 1) * PARTS,
            found: None,
            offers,
        }
    }

    fn look(&mut self) -> bool {
        self.looks = self.looks.saturating_sub(1);
        self.looks > 0
    }

    fn run(&self) -> (Vec<u32>, u128) {
        let (mut order, mut owned, mut left) = (Vec::new(), 0, self.chosen.clone());
        loop {
            let before = left.len();
            left.retain(|&at| {
                let offer = &self.offers[at];
                let waits = offer.takes & !owned != 0;
                if !waits {
                    owned |= offer.gives;
                    order.push(offer.product);
                }
                waits
            });
            if left.len() == before {
                return (order, owned);
            }
        }
    }

    fn share(&mut self, thing: usize, pending: u128) -> u64 {
        let mut share = u64::MAX;
        for i in 0..self.givers[thing].len() {
            let at = self.givers[thing][i];
            let Offer { cost, gives, .. } = self.offers[at];
            if cost / self.widest >= share || !self.look() {
                break;
            }
            if !self.tried[at] {
                share = share.min(cost / u64::from((gives & pending).count_ones()));
            }
        }
        share
    }

    fn step(&mut self, needed: u128, made: u128, cost: u64) {
        let pending = needed & !made;
        let (mut targets, mut least, mut few) = (0u128, cost, u64::MAX);
        for thing in bits(pending) {
            let share = self.share(thing, pending);
            least = least.saturating_add(share);
            if least >= self.under {
                return;
            }
            self.shares[thing] = share;
            let effort = share.saturating_mul(self.givers[thing].len() as u64);
            if effort < few {
                (targets, few) = (1 << thing, effort);
            }
        }
        if pending == 0 {
            let (order, owned) = self.run();
            if order.len() == self.chosen.len() {
                self.under = cost;
                self.found = Some((cost / PARTS, order));
                return;
            }
            targets = needed & !owned;
        }
        let mut next = Vec::new();
        for thing in bits(targets) {
            for i in 0..self.givers[thing].len() {
                let at = self.givers[thing][i];
                let offer = &self.offers[at];
                if cost + offer.cost >= self.under {
                    break;
                }
                let spared: u64 = bits(offer.gives & pending).map(|thing| self.shares[thing]).sum();
                if !self.tried[at] && least + offer.cost - spared < self.under {
                    next.push((least + offer.cost - spared, at));
                }
                if !self.look() {
                    return;
                }
            }
        }
        next.sort_unstable();
        next.dedup();
        for &(least, at) in &next {
            let Offer { cost: more, takes, gives, .. } = self.offers[at];
            if least < self.under && self.looks > 0 {
                self.tried[at] = true;
                self.chosen.push(at);
                self.step(needed | takes, made | gives, cost + more);
                self.chosen.pop();
            }
        }
        next.into_iter().for_each(|(_, at)| self.tried[at] = false);
    }
}

impl Market {
    pub fn walk(&self) -> Walk<'_> {
        let mut walk = Walk {
            market: self,
            seen: vec![false; self.ends.len()],
            found: vec![0; self.products.len()],
            things: Vec::new(),
            processed: 0,
            held: Vec::new(),
            complete: true,
            base_complete: true,
        };
        walk.base_complete = walk.explore((0..self.sources.len()).map(|i| self.sources[i]).collect());
        walk.things = Vec::new();
        walk.processed = 0;
        walk
    }

    fn letters(&self, thing: u32) -> &[u8] {
        let start = if thing == 0 { 0 } else { self.ends[thing as usize - 1].end as usize };
        self.names.slice(start..self.ends[thing as usize].end as usize)
    }

    pub(crate) fn listing<'a>(&'a self, product: u32, name: &'a str, by: &'a str) -> Option<Statement<'a>> {
        let cost = self.cost(product);
        if cost == u64::MAX {
            return None;
        }
        let words = |range| {
            let links = self.links.slice(range);
            let mut names = Vec::with_capacity(links.len());
            for link in links {
                names.push(std::str::from_utf8(self.letters(link.thing)).ok()?);
            }
            Some(names)
        };
        Some(Statement {
            kind: "product",
            name,
            by,
            cost: Some(cost),
            takes: words(self.takes(product))?,
            gives: words(self.gives(product))?,
            ..Statement::default()
        })
    }

    pub fn name(&self, thing: u32) -> String {
        String::from_utf8_lossy(self.letters(thing)).into()
    }

    pub fn names(&self) -> impl Iterator<Item = String> {
        (0..self.ends.len() as u32).map(|thing| self.name(thing))
    }

    pub fn parts(&mut self) -> Vec<&mut dyn Part> {
        let mut parts: Vec<&mut dyn Part> =
            vec![&mut self.products, &mut self.links, &mut self.names, &mut self.ends, &mut self.sources];
        parts.push(&mut self.sellers);
        parts.push(&mut self.masks);
        parts.extend(self.things.parts().into_iter().chain(self.said.parts()));
        parts
    }

    pub fn add(&mut self, at: u64, product: &Statement) -> u32 {
        let number = self.products.len() as u32;
        let takes = self.link(number, &product.takes, |thing| &mut thing.taken);
        let gives = self.link(number, &product.gives, |thing| &mut thing.given);
        if takes == gives {
            self.sources.push(number);
        }
        let (line, cost) = (at as u32, product.cost.unwrap_or(0) as u32);
        let seller = crate::demand::hash(product.by) as u16;
        let block = number as usize / 64;
        if number.is_multiple_of(64) {
            self.masks.push(0);
            self.sellers.push([0; 64]);
        }
        self.sellers[block][number as usize % 64] = seller;
        if cost > 0 {
            self.masks[block] |= 1u64 << (seller >> 10);
        }
        for link in self.links.slice(gives as usize..self.links.len()) {
            let thing = &mut self.ends[link.thing as usize];
            if takes != gives {
                thing.bound = thing.bound.min(cost);
                continue;
            }
            if thing.first == NONE {
                thing.first = number;
            } else {
                let previous = self.products[thing.first as usize].cost;
                if cost < previous {
                    thing.bound = thing.bound.min(previous);
                    thing.first = number;
                }
            }
            if product.gives.len() > 1 {
                thing.bound = thing.bound.min(cost);
            }
        }
        self.products.push(Product { line, cost, takes, gives, people: [0; 2] });
        number
    }

    pub(crate) fn seller_matches(&self, p: u32, tag: u16) -> bool {
        self.sellers[p as usize / 64][p as usize % 64] == tag
    }

    fn possible_owners(&self, tag: u16) -> impl Iterator<Item = u32> + '_ {
        let bit = 1u64 << (tag >> 10);
        (0..self.masks.len()).filter(move |&i| self.masks[i] & bit != 0).flat_map(move |i| {
            let start = i * 64;
            let tags = &self.sellers[i][..(self.products.len() - start).min(64)];
            tags.iter()
                .enumerate()
                .filter_map(move |(offset, &stored)| (stored == tag).then_some((start + offset) as u32))
        })
    }

    fn link(&mut self, product: u32, things: &[&str], last: fn(&mut Thing) -> &mut u32) -> u32 {
        let start = self.links.len() as u32;
        for word in things {
            let thing = self.number(word);
            let next = std::mem::replace(last(&mut self.ends[thing as usize]), self.links.len() as u32);
            self.links.push(Link { thing, product, next });
        }
        start
    }

    pub fn retract(&mut self, product: u32) {
        self.products[product as usize].cost = RETRACTED;
    }

    pub fn product(&self, at: u64) -> u32 {
        self.products.partition_point(|product| u64::from(product.line) < at) as u32
    }

    pub fn judge(&mut self, product: u32, who: &str, says: (u32, bool), take_back: bool) {
        let people = &mut self.products[product as usize].people;
        self.said.update(format!("{product} {who}").into(), |last| {
            if take_back && *last != Some(says) {
                return;
            }
            last.iter().for_each(|last| people[usize::from(last.1)] -= 1);
            *last = (!take_back).then_some(says);
            last.iter().for_each(|last| people[usize::from(last.1)] += 1);
        });
    }

    pub fn says(&self, who: &str, product: u32) -> Option<bool> {
        self.said.get(&format!("{product} {who}")).map(|said| said.1)
    }

    pub fn people(&self, product: u32) -> [u32; 2] {
        self.products[product as usize].people
    }

    fn fits(&self, number: u32, need: &Statement) -> bool {
        let product = self.products[number as usize];
        product.cost != RETRACTED && (product.people[0] == 0 || self.says(need.by, number) != Some(false))
    }

    pub fn cost(&self, product: u32) -> u64 {
        match self.products[product as usize].cost {
            RETRACTED => u64::MAX,
            cost => cost.into(),
        }
    }

    pub fn number(&mut self, name: &str) -> u32 {
        self.find(name).unwrap_or_else(|| {
            self.names.extend(name.as_bytes());
            self.ends.push(Thing {
                end: self.names.len() as u32,
                taken: NONE,
                given: NONE,
                first: NONE,
                bound: RETRACTED,
            });
            self.things.push(name)
        })
    }

    pub fn find(&self, name: &str) -> Option<u32> {
        self.things.find(name, |thing| self.letters(thing) == name.as_bytes())
    }

    fn takes(&self, product: u32) -> Range<usize> {
        let product = self.products[product as usize];
        product.takes as usize..product.gives as usize
    }

    fn gives(&self, product: u32) -> Range<usize> {
        let next = product as usize + 1;
        let end = if next < self.products.len() { self.products[next].takes as usize } else { self.links.len() };
        self.products[product as usize].gives as usize..end
    }

    fn linked(&self, last: u32) -> impl Iterator<Item = u32> {
        let link = |at: u32| (at != NONE).then(|| self.links[at as usize]);
        std::iter::successors(link(last), move |found| link(found.next)).map(|found| found.product)
    }

    fn takers(&self, thing: u32) -> impl Iterator<Item = u32> {
        self.linked(self.ends[thing as usize].taken)
    }

    pub fn line(&self, product: u32) -> u64 {
        self.products[product as usize].line.into()
    }

    pub fn reach_of(&self, products: &[u32]) -> Reach {
        let walk = |back: bool| {
            let (mut seen, mut from_nothing) = (vec![false; self.ends.len()], false);
            let (mut products, mut things) = (products.to_vec(), Vec::new());
            loop {
                for product in products.drain(..) {
                    let links = if back { self.takes(product) } else { self.gives(product) };
                    from_nothing |= back && links.is_empty();
                    for link in self.links.slice(links) {
                        if !std::mem::replace(&mut seen[link.thing as usize], true) {
                            things.push(link.thing);
                        }
                    }
                }
                let Some(thing) = things.pop() else { return (seen, from_nothing) };
                let Thing { taken, given, .. } = self.ends[thing as usize];
                products.extend(self.linked(if back { given } else { taken }));
            }
        };
        let (before, from_nothing) = walk(true);
        Reach { before, from_nothing, after: walk(false).0 }
    }

    pub fn plan(&self, text: &Text, need: &Statement, takes: impl Fn(u32) -> bool) -> Result<Plan, Vec<String>> {
        self.plan_priced(text, need, takes, |p| self.cost(p), None)
    }

    pub(crate) fn plan_priced(
        &self,
        text: &Text,
        need: &Statement,
        takes: impl Fn(u32) -> bool,
        price: impl Fn(u32) -> u64,
        buyer: Option<u16>,
    ) -> Result<Plan, Vec<String>> {
        let Statement { has, wants, .. } = need;
        let wanted: Vec<&str> = wants.iter().filter(|thing| !has.contains(thing)).copied().collect();
        let made = |thing: &u32| self.ends[*thing as usize].given != NONE;
        let goals: Vec<Option<u32>> = wanted.iter().map(|thing| self.find(thing).filter(made)).collect();
        let known: Vec<u32> = goals.iter().flatten().copied().collect();
        let fits = |product| self.fits(product, need) && takes(product);
        let mut queued = 0;
        let best = self.direct(&known, &price, &fits, buyer).unwrap_or_else(|| {
            self.reach(has.iter().filter_map(|thing| self.find(thing)), &known, &price, fits, &mut queued)
        });
        let lacking = wanted.iter().zip(&goals).filter(|(_, goal)| goal.is_none_or(|goal| !best.contains_key(&goal)));
        let lacking: Vec<String> = lacking.map(|(thing, _)| thing.to_string()).collect();
        if !lacking.is_empty() {
            return Err(lacking);
        }
        let mut horizon = known.iter().map(|goal| best[goal].0).max().unwrap_or(0);
        let mut order = self.order(&best, &known);
        let mut cost = order.iter().copied().map(&price).sum();
        let stable_from = need.budget.is_none_or(|limit| cost <= limit).then_some(cost);
        #[cfg(test)]
        let mut looks = 0;
        if let Some(budget) = need.budget.filter(|budget| cost > *budget) {
            horizon = horizon.max(budget);
            let is_least = known.iter().all(|&goal| {
                let end = self.ends[goal as usize];
                end.first != NONE
                    && self
                        .linked(end.given)
                        .all(|p| self.takes(p).is_empty() && (known.len() == 1 || self.gives(p).len() == 1))
            });
            if !is_least {
                let (mut found, left) = self.fit(need, &known, budget, &takes, &price);
                #[cfg(test)]
                {
                    looks = LOOKS - left;
                    crate::tests::LOOKED[0].fetch_add(looks, std::sync::atomic::Ordering::Relaxed);
                    crate::tests::LOOKED[1].fetch_add(usize::from(left == 0), std::sync::atomic::Ordering::Relaxed);
                }
                if found.is_none() && left == 0 {
                    found = self.shared_plan(need, &known, budget, &takes, &price).or_else(|| {
                        let (mut order, paid): (Vec<_>, Vec<_>) = known.iter().partition(|g| best[g].0 == 0);
                        let (total, plan) = self.shared_plan(need, &paid, budget, &takes, &price)?;
                        order = self.order(&best, &order);
                        order.extend(plan.into_iter().filter(|p| !order.contains(p)).collect::<Vec<_>>());
                        Some((total, order))
                    });
                }
                if found.is_some() || left == 0 {
                    horizon = u64::MAX;
                }
                if let Some((total, plan)) = found {
                    cost = total;
                    order = plan;
                }
            }
        }
        if order.len() > 1 && order.iter().any(|&p| self.gives(p).len() > 1) {
            let before = order.len();
            self.prune(&mut order, &known);
            if order.len() != before {
                horizon = u64::MAX;
                cost = order.iter().copied().map(&price).sum();
            }
        }
        if known.len() > 1 && order.len() > 1 && cost > 0 && need.budget.is_none_or(|limit| cost <= limit) {
            horizon = horizon.max(cost - 1);
            if let Some((total, p)) = self.cheaper_bundle(&known, has, cost, &price, fits) {
                cost = total;
                order.clear();
                order.push(p);
            }
        }
        let second = |line: String| line.split_whitespace().nth(1).map(str::to_string);
        let name = |product: &u32| text.line(self.line(*product)).ok().and_then(second).unwrap_or_default();
        Ok(Plan {
            steps: order.iter().map(name).collect(),
            products: order,
            cost,
            horizon,
            stable_from,
            queued,
            #[cfg(test)]
            looks,
        })
    }

    fn cheaper_bundle(
        &self,
        goals: &[u32],
        has: &[&str],
        limit: u64,
        charge: impl Fn(u32) -> u64,
        fits: impl Fn(u32) -> bool,
    ) -> Option<(u64, u32)> {
        let anchor = goals.iter().map(|&g| self.ends[g as usize]).max_by_key(|t| t.bound)?;
        if u64::from(anchor.bound) >= limit {
            return None;
        }
        let candidates = || {
            self.linked(anchor.given).filter_map(|p| {
                if (has.is_empty() && !self.takes(p).is_empty()) || self.gives(p).len() < 2 {
                    return None;
                }
                let cost = charge(p);
                (cost < limit).then_some((cost, p))
            })
        };
        let mut held = None;
        let mut eligible = |p| {
            let gives = self.links.slice(self.gives(p));
            if !goals.iter().all(|g| gives.iter().any(|link| link.thing == *g)) {
                return false;
            }
            let inputs = self.links.slice(self.takes(p));
            if !inputs.is_empty() {
                let available =
                    held.get_or_insert_with(|| has.iter().filter_map(|name| self.find(name)).collect::<HashSet<_>>());
                if !inputs.iter().all(|link| available.contains(&link.thing)) {
                    return false;
                }
            }
            fits(p)
        };
        let best = candidates().min()?;
        if eligible(best.1) {
            return Some(best);
        }
        candidates().filter(|&(_, p)| p != best.1 && eligible(p)).min()
    }

    fn prune(&self, order: &mut Vec<u32>, goals: &[u32]) {
        let outputs = |p| self.links.slice(self.gives(p)).iter().map(|link| link.thing);
        if order.len() == 2 && goals.len() == 2 && order.iter().all(|&p| self.takes(p).is_empty()) {
            if let Some(&p) = order.iter().find(|&&p| goals.iter().all(|&g| outputs(p).any(|t| t == g))) {
                order[0] = p;
                order.truncate(1);
            }
            return;
        }
        let mut required: HashMap<_, _> = goals.iter().map(|&g| (g, (NONE, true))).collect();
        let inputs = |p| self.links.slice(self.takes(p)).iter().map(|link| link.thing);
        for &p in order.iter() {
            for thing in inputs(p) {
                required.entry(thing).or_insert((NONE, false));
            }
        }
        for &p in order.iter().rev() {
            for thing in outputs(p) {
                if let Some((first, _)) = required.get_mut(&thing) {
                    *first = p;
                }
            }
        }
        order.reverse();
        order.retain(|&p| {
            if !outputs(p).any(|thing| required.get(&thing) == Some(&(p, true))) {
                return false;
            }
            for thing in outputs(p) {
                if let Some((_, needed)) = required.get_mut(&thing) {
                    *needed = false;
                }
            }
            for thing in inputs(p) {
                required.get_mut(&thing).unwrap().1 = true;
            }
            true
        });
        order.reverse();
    }

    fn shared_plan(
        &self,
        need: &Statement,
        goals: &[u32],
        budget: u64,
        takes: impl Fn(u32) -> bool,
        charge: impl Fn(u32) -> u64,
    ) -> Option<(u64, Vec<u32>)> {
        let held: HashSet<_> = need.has.iter().filter_map(|thing| self.find(thing)).collect();
        let sellers = |thing: u32| self.linked(self.ends[thing as usize].given);
        let usable = |p: u32| charge(p) <= budget && self.fits(p, need) && takes(p);
        if let [a, b] = goals
            && [a, b].iter().all(|&&g| sellers(g).all(|p| self.takes(p).is_empty()))
        {
            let mut right = sellers(*b).peekable();
            let mut best = None;
            for p in sellers(*a) {
                while right.next_if(|q| *q > p).is_some() {}
                let Some(&q) = right.peek() else { break };
                if p == q && usable(p) {
                    let pair = (charge(p), p);
                    if best.is_none_or(|old| pair < old) {
                        best = Some(pair);
                    }
                }
            }
            return best.map(|(cost, p)| (cost, vec![p]));
        }
        let inputs =
            |p: u32| self.links.slice(self.takes(p)).iter().map(|link| link.thing).filter(|t| !held.contains(t));
        let mut groups = HashMap::<Option<u32>, HashMap<u32, (u64, u32)>>::new();
        let mut bundles = HashMap::new();
        let mut direct = None;
        for &goal in goals {
            for product in sellers(goal) {
                let mut required = inputs(product);
                let key = required.next();
                if required.next().is_some() {
                    continue;
                }
                let offer = (charge(product), product);
                if key.is_none() && goals.len() == 2 {
                    if goal == goals[0]
                        && self.links.slice(self.gives(product)).iter().any(|x| x.thing == goals[1])
                        && usable(product)
                        && direct.is_none_or(|old| offer < old)
                    {
                        direct = Some(offer);
                    }
                    continue;
                }
                if !usable(product) {
                    continue;
                }
                let group = groups.entry(key).or_default();
                let best = group.entry(goal).or_insert(offer);
                *best = (*best).min(offer);
                if goal == goals[0] {
                    let gives = self.links.slice(self.gives(product));
                    if goals.iter().all(|g| gives.iter().any(|x| x.thing == *g)) {
                        let best = bundles.entry(key).or_insert(offer);
                        *best = (*best).min(offer);
                    }
                }
            }
            if groups.is_empty() {
                break;
            }
        }
        groups
            .into_iter()
            .filter_map(|(key, group)| {
                if group.len() != goals.len() && !goals.iter().all(|goal| group.contains_key(goal)) {
                    return None;
                }
                let mut plan = Vec::new();
                if let Some(input) = key {
                    let (_, source) = sellers(input)
                        .filter(|p| inputs(*p).next().is_none() && usable(*p))
                        .map(|p| (charge(p), p))
                        .min()?;
                    plan.push(source);
                }
                let mut steps: Vec<_> = group.values().map(|&(_, p)| p).collect();
                steps.sort_unstable();
                steps.dedup();
                if let Some(&(price, single)) = bundles.get(&key)
                    && price <= steps.iter().map(|&p| charge(p)).sum::<u64>()
                {
                    steps = vec![single];
                }
                plan.extend(steps);
                let cost = plan.iter().map(|&p| charge(p)).sum::<u64>();
                (cost <= budget).then_some((cost, plan))
            })
            .chain(direct.map(|(price, product)| (price, vec![product])))
            .min()
    }

    fn fit(
        &self,
        need: &Statement,
        goals: &[u32],
        budget: u64,
        takes: impl Fn(u32) -> bool,
        charge: impl Fn(u32) -> u64,
    ) -> (Option<(u64, Vec<u32>)>, usize) {
        let held: HashSet<_> = need.has.iter().filter_map(|thing| self.find(thing)).collect();
        let mut goals = goals.to_vec();
        goals.sort_unstable();
        goals.dedup();
        let links = |range| self.links.slice(range).iter().map(|link| link.thing);
        let sellers = |thing: u32| {
            let priced = self.linked(self.ends[thing as usize].given).map(|p| (charge(p), p));
            priced.filter(|&(cost, _)| cost <= budget)
        };
        let is_usable = |p| self.fits(p, need) && takes(p);
        let wanted = |p| links(self.gives(p)).filter_map(|thing| goals.binary_search(&thing).ok());
        let share = |&goal: &u32| {
            sellers(goal).fold(u64::MAX, |least, (cost, p)| {
                let share = cost * PARTS / wanted(p).count() as u64;
                if share < least && is_usable(p) { share } else { least }
            })
        };
        let shares: Vec<_> = goals.iter().map(share).collect();
        let least = shares.iter().fold(0, |all: u64, share| all.saturating_add(*share));
        let Some(spare) = (budget * PARTS).checked_sub(least) else { return (None, LOOKS) };
        let mut queue: BinaryHeap<_> = goals.iter().map(|&goal| Reverse((0, goal))).collect();
        let (mut places, mut usable) = (Vec::new(), Vec::new());
        while let Some(Reverse((spent, thing))) = queue.pop() {
            if held.contains(&thing) || places.contains(&thing) {
                continue;
            }
            if places.len() == u128::BITS as usize {
                return (None, 0);
            }
            places.push(thing);
            for (cost, product) in sellers(thing) {
                let spared: u64 = wanted(product).map(|at| shares[at]).sum();
                let extra = (spent + cost * PARTS).saturating_sub(spared);
                if extra <= spare && is_usable(product) {
                    usable.push((cost * PARTS, product));
                    queue.extend(links(self.takes(product)).map(|thing| Reverse((extra, thing))));
                }
            }
        }
        let mask = |things: &mut dyn Iterator<Item = u32>| {
            things
                .filter_map(|thing| places.iter().position(|place| *place == thing))
                .fold(0, |all, at| all | 1u128 << at)
        };
        let offer = |(cost, product)| {
            let (takes, gives) = (mask(&mut links(self.takes(product))), mask(&mut links(self.gives(product))));
            Offer { cost, product, takes, gives }
        };
        let mut offers: Vec<_> = usable.into_iter().map(offer).collect();
        offers.sort_unstable_by_key(|o| (o.takes, o.gives, o.cost, o.product));
        offers.dedup_by_key(|o| (o.takes, o.gives));
        offers.sort_unstable_by_key(|o| (o.cost, o.product));
        let mut fit = Fit::new(offers, places.len(), budget);
        fit.step(mask(&mut goals.iter().copied()), 0, 0);
        (fit.found, fit.looks)
    }

    fn direct(
        &self,
        goals: &[u32],
        charge: &impl Fn(u32) -> u64,
        fits: &impl Fn(u32) -> bool,
        buyer: Option<u16>,
    ) -> Option<Best> {
        if goals.is_empty() || goals.len() > 2 {
            return None;
        }
        let mut first = [(0, 0, 0); 2];
        let mut bound = u64::MAX;
        for (row, &goal) in first.iter_mut().zip(goals) {
            let t = self.ends[goal as usize];
            if t.first == NONE {
                return None;
            }
            let cost = charge(t.first);
            if cost == u64::MAX {
                return None;
            }
            bound = bound.min(u64::from(t.bound));
            *row = (cost, goal, t.first);
        }
        let chosen = &mut first[..goals.len()];
        if chosen.iter().any(|row| row.0 >= bound) {
            return None;
        }
        if let Some(tag) = buyer
            && chosen.iter().any(|&(cost, _, p)| cost > self.cost(p))
        {
            for p in self.possible_owners(tag) {
                let listed = self.cost(p);
                for row in chosen.iter_mut() {
                    if listed < row.0 && self.links.slice(self.gives(p)).iter().any(|link| link.thing == row.1) {
                        *row = (*row).min((charge(p), row.1, p));
                    }
                }
            }
        }
        chosen.sort_unstable();
        let mut best = Best::new();
        for &(cost, goal, p) in chosen.iter() {
            if !fits(p) {
                return None;
            }
            best.insert(goal, (cost, Some(p)));
        }
        Some(best)
    }

    fn partner(&self, p: u32, input: u32) -> Option<u32> {
        match self.links.slice(self.takes(p)) {
            [_] => Some(NONE),
            [a, b] => Some(if a.thing == input { b.thing } else { a.thing }),
            _ => None,
        }
    }

    fn only_output(&self, p: u32) -> Option<u32> {
        let gives = self.gives(p);
        (gives.len() == 1).then(|| self.links[gives.start].thing)
    }

    fn reach(
        &self,
        has: impl Iterator<Item = u32>,
        goals: &[u32],
        charge: impl Fn(u32) -> u64,
        fits: impl Fn(u32) -> bool,
        queued: &mut usize,
    ) -> Best {
        let mut best = Best::new();
        let mut found: HashMap<u32, (usize, u64)> = HashMap::new();
        let mut queue: BinaryHeap<_> = has.map(|thing| Reverse((0, thing, None, NONE))).collect();
        let mut open: HashSet<u32> = goals.iter().copied().collect();
        let no_inventory = queue.is_empty();
        let offer = |queue: &mut BinaryHeap<_>, product: u32, paid: u64, open: &HashSet<u32>| {
            let cost = paid.saturating_add(charge(product));
            let gives = self.links.slice(self.gives(product));
            let entry = |thing| Reverse((cost, thing, Some(product), NONE));
            if !no_inventory || gives.len() <= open.len().max(2) {
                queue.extend(gives.iter().map(|link| entry(link.thing)));
                return;
            }
            let mut earliest = NONE;
            for link in gives {
                let thing = link.thing;
                let t = self.ends[thing as usize];
                if t.taken == NONE
                    && link.next == NONE
                    && self.links[t.given as usize].product == product
                    && !open.contains(&thing)
                {
                    earliest = earliest.min(thing);
                } else {
                    queue.push(entry(thing));
                }
            }
            if earliest != NONE {
                queue.push(entry(earliest));
            }
        };
        let useful = self.behind(goals);
        let is_useful = |product: &u32| useful.as_ref().is_none_or(|useful| useful.contains(product));
        if let Some(useful) = &useful {
            for &source in useful {
                if self.takes(source).is_empty() {
                    offer(&mut queue, source, 0, &open);
                }
            }
        } else {
            for at in 0..self.sources.len() {
                offer(&mut queue, self.sources[at], 0, &open);
            }
        }
        while !open.is_empty()
            && let Some(Reverse((cost, thing, giver, retry))) = queue.pop()
        {
            // It only grows between two takes, so it is longest just before one.
            *queued = (*queued).max(queue.len() + 1);
            if best.contains_key(&thing) {
                continue;
            }
            if let Some(rejected) = giver
                && !fits(rejected)
            {
                if retry != NONE {
                    let partner = self.partner(rejected, retry).unwrap();
                    let extra = if partner == NONE { 0 } else { best[&partner].0 };
                    let paid = best[&retry].0.saturating_add(extra);
                    for p in self.takers(retry).filter(is_useful) {
                        if self.partner(p, retry) == Some(partner) && self.only_output(p) == Some(thing) {
                            let total = paid.saturating_add(charge(p));
                            if (total, p) > (cost, rejected) {
                                queue.push(Reverse((total, thing, Some(p), NONE)));
                            }
                        }
                    }
                }
                continue;
            }
            best.insert(thing, (cost, giver));
            open.remove(&thing);
            if open.is_empty() {
                break;
            }
            let mut group = None;
            let mut first = (u64::MAX, NONE);
            let mut second = first;
            let mut retry = NONE;
            let mut last = (NONE, Some(cost));
            for taker in self.takers(thing).filter(is_useful) {
                if let Some(partner) = self.partner(taker, thing) {
                    if last.0 != partner {
                        last = (
                            partner,
                            if partner == NONE {
                                Some(cost)
                            } else {
                                best.get(&partner).map(|v| cost.saturating_add(v.0))
                            },
                        );
                    }
                    let Some(paid) = last.1 else { continue };
                    if let Some(output) = self.only_output(taker)
                        && *group.get_or_insert((partner, output)) == (partner, output)
                    {
                        if second.1 != NONE {
                            retry = thing;
                        }
                        let pair = (paid.saturating_add(charge(taker)), taker);
                        if pair < first {
                            second = first;
                            first = pair;
                        } else {
                            second = second.min(pair);
                        }
                    } else {
                        offer(&mut queue, taker, paid, &open);
                    }
                    continue;
                }
                let (count, paid) = found.entry(taker).or_default();
                *count += 1;
                *paid = paid.saturating_add(cost);
                if *count == self.takes(taker).len() {
                    offer(&mut queue, taker, *paid, &open);
                }
            }
            if let Some((_, target)) = group {
                queue.push(Reverse((first.0, target, Some(first.1), NONE)));
                if second.1 != NONE {
                    queue.push(Reverse((second.0, target, Some(second.1), retry)));
                }
            }
        }
        best
    }

    fn behind(&self, goals: &[u32]) -> Option<HashSet<u32>> {
        let (mut products, mut things) = (HashSet::new(), HashSet::new());
        let mut left = goals.to_vec();
        while let Some(thing) = left.pop() {
            if !things.insert(thing) {
                continue;
            }
            for product in self.linked(self.ends[thing as usize].given) {
                if products.insert(product) {
                    left.extend(self.links.slice(self.takes(product)).iter().map(|link| link.thing));
                    if !left.is_empty() && products.len() > self.sources.len() {
                        return None;
                    }
                }
            }
        }
        Some(products)
    }

    fn order(&self, best: &Best, goals: &[u32]) -> Vec<u32> {
        let giver = |thing: u32| Some((best.get(&thing)?.1?, false));
        let (mut order, mut done) = (Vec::new(), HashSet::new());
        let mut stack: Vec<(u32, bool)> = goals.iter().copied().filter_map(giver).collect();
        while let Some((product, ready)) = stack.pop() {
            if done.contains(&product) {
                continue;
            }
            if ready {
                done.insert(product);
                order.push(product);
            } else {
                stack.push((product, true));
                stack.extend(self.links.slice(self.takes(product)).iter().filter_map(|link| giver(link.thing)));
            }
        }
        order
    }
}

#[test]
fn reach_is_reused_only_for_identical_inputs_in_one_market() {
    let mut m = Market::default();
    let add = |market: &mut Market, takes, gives| market.add(0, &Statement { takes, gives, ..Default::default() });
    let root = add(&mut m, vec![], vec!["source"]);
    let gated = add(&mut m, vec!["source", "key"], vec!["access"]);
    add(&mut m, vec!["access"], vec!["report"]);
    add(&mut m, vec!["report"], vec!["access"]);
    let [source, key, access, report, other] = ["source", "key", "access", "report", "other"].map(|s| m.number(s));
    let mut walk = m.walk();
    for (has, wants) in [
        (vec![], vec![source, other]),
        (vec![], vec![access, report]),
        (vec![key], vec![report, other]),
        (vec![key], vec![source, access]),
        (vec![other], vec![report, other]),
        (vec![], vec![report]),
    ] {
        let query = |w: &mut Walk| w.lacking(has.iter().copied(), wants.iter().copied());
        assert_eq!(query(&mut walk), query(&mut m.walk()));
    }
    assert!(walk.things.is_empty());
    m.judge(gated, "alice", (12, false), false);
    let mut walk = m.walk();
    for _ in 0..2 {
        assert_eq!(walk.lacking([key, other].into_iter(), [report].into_iter()), None);
    }
    assert!(!walk.complete);
    assert_eq!(walk.lacking([].into_iter(), [report].into_iter()), Some([report].into_iter().collect()));
    m.judge(gated, "alice", (12, false), true);
    assert_eq!(m.walk().lacking([key].into_iter(), [report, other].into_iter()), Some([other].into_iter().collect()));
    let mut walk = m.walk();
    for n in 0..256 {
        let has = [key, access, report, other, source, key, source, other]
            .into_iter()
            .enumerate()
            .filter_map(|(bit, id)| (n & (1 << bit) != 0).then_some(id));
        let chain = n & 39 != 0;
        let expected = [(key, n & 33 != 0), (access, chain), (report, chain), (other, n & 136 != 0), (source, true)]
            .into_iter()
            .filter_map(|(id, ok)| (!ok).then_some(id))
            .collect::<Vec<_>>();
        assert_eq!(
            walk.lacking(has, [key, access, report, other, source].into_iter()),
            (!expected.is_empty()).then(|| expected.into_iter().collect())
        );
    }
    m.judge(root, "alice", (13, false), false);
    let mut walk = m.walk();
    assert_eq!(walk.lacking([].into_iter(), [other].into_iter()), None);
    assert_eq!(walk.lacking([key].into_iter(), [other].into_iter()), None);
}

#[test]
fn missing_ids_preserve_order_across_storage_boundary() {
    for len in [0, 1, 2, 3, 4, 5, 1024] {
        let expected: Vec<_> = [0, 65536, 0, u32::MAX, 1].into_iter().cycle().take(len).collect();
        let ids: MissingIds = expected.iter().copied().collect();
        assert_eq!(matches!(ids, MissingIds::Inline { .. }), len <= 3);
        let copy = ids.clone();
        if len > 3 {
            assert_eq!(ids.as_ptr(), copy.as_ptr());
        }
        drop(ids);
        assert_eq!(&*copy, expected);
    }
    assert!(
        std::mem::size_of::<crate::demand::Outcome>() <= std::mem::size_of::<Vec<u32>>() + std::mem::size_of::<usize>()
    );
}
