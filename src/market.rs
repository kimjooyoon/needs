//! The one search that answers every question about a document.
//!
//! A product turns the things that it takes into the things that it gives. From
//! what a need has, the search finds the cheapest way to every thing that products
//! can make, alone or one after another (Knuth's version of Dijkstra's algorithm).
//! It stops at what the need wants, and costs nothing for the rest of the market.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use lines::{Array, Map, Part, Table, Text};

use crate::lang::Statement;

/// See [`Market::reach_of`].
pub struct Reach {
    before: Vec<bool>,
    /// Can somebody get there who has nothing?
    from_nothing: bool,
    after: Vec<bool>,
}

impl Reach {
    pub fn affected(&self, end: usize) -> impl Iterator<Item = usize> + '_ {
        (0..end).filter(|&thing| self.after[thing])
    }

    pub fn concerns(&self, has: &[u32], wants: &[u32]) -> bool {
        let any = |things: &[u32], seen: &[bool]| things.iter().any(|thing| seen[*thing as usize]);
        any(wants, &self.after) && (self.from_nothing || any(has, &self.before))
    }
}

/// The products of a document, ready to search. It grows with the document.
/// The names of products aren't in it, but where their lines start in the text.
#[derive(Default)]
pub struct Market {
    /// In the order of the text.
    products: Array<Product>,
    /// What the products take and give, each product's after those of the one before it.
    links: Array<Link>,
    things: Table,
    /// The names of all things, one after another.
    names: Array<u8>,
    ends: Array<Thing>,
    /// The products that take nothing.
    sources: Array<u32>,
    /// Only matching tags need an exact name check. Each mask skips
    /// a block of 64 products when none can belong to the buyer.
    sellers: Array<[u16; 64]>,
    masks: Array<u64>,
    /// The last thing that somebody said of a product, under `PRODUCT WHO`: where, and whether it was for it.
    said: Map<(u32, bool)>,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Thing {
    /// Where its name ends in the names.
    end: u32,
    /// The last links by which a product takes it and gives it, or [`NONE`].
    taken: u32,
    given: u32,
    /// Earliest cheapest listing when every seller is direct. Retractions can leave a stale candidate.
    first: u32,
    /// At this price an earlier listing can tie or a bundle can queue another output.
    bound: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Product {
    line: u32,
    /// [`RETRACTED`], if it is sold no more.
    cost: u32,
    /// Where its links begin: first what it takes, then what it gives.
    takes: u32,
    gives: u32,
    /// How many people speak against it, and for it.
    people: [u32; 2],
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Link {
    thing: u32,
    product: u32,
    /// The link before this one by which a product takes, or gives, the same thing, or [`NONE`].
    next: u32,
}

const NONE: u32 = u32::MAX;
const RETRACTED: u32 = u32::MAX;

#[derive(Debug, PartialEq)]
pub struct Plan {
    /// The products to use, in order.
    pub steps: Vec<String>,
    /// The numbers of the same products.
    pub products: Vec<u32>,
    pub cost: u64,
    /// Price up to which a new product could change this choice.
    pub horizon: u64,
}

/// The cheapest way to each thing that was found: its cost, and the product that gives it, if any has to.
type Best = HashMap<u32, (u64, Option<u32>)>;

/// Finds out what can be had at all, whatever it costs. That needs no more than a look at some numbers.
pub struct Walk<'a> {
    market: &'a Market,
    /// The number of this walk, which tells what was found in it from what was found before.
    round: u32,
    /// In which walk each thing was found last.
    seen: Vec<u32>,
    /// For each product, in which walk something that it takes was found last, and how many of those things.
    found: Vec<[u32; 2]>,
    things: Vec<u32>,
}

impl Walk<'_> {
    /// What somebody who has some things lacks of what they want, or `None` if it takes a search to say that.
    pub fn lacking(&mut self, has: &[u32], wants: &[u32]) -> Option<Vec<u32>> {
        let market = self.market;
        self.round += 1;
        self.things.clear();
        let get = |things: &mut Vec<u32>, seen: &mut [u32], round: u32, thing: u32| {
            if std::mem::replace(&mut seen[thing as usize], round) != round {
                things.push(thing);
            }
        };
        has.iter().for_each(|thing| get(&mut self.things, &mut self.seen, self.round, *thing));
        let mut ready: Vec<u32> = (0..market.sources.len()).map(|at| market.sources[at]).collect();
        loop {
            for number in ready.drain(..) {
                let product = market.products[number as usize];
                if product.cost == RETRACTED {
                    continue;
                }
                if product.people[0] > 0 {
                    return None; // It depends on who speaks against it.
                }
                for link in market.links.slice(market.gives(number)) {
                    get(&mut self.things, &mut self.seen, self.round, link.thing);
                }
            }
            let Some(thing) = self.things.pop() else { break };
            for taker in market.takers(thing) {
                let [round, count] = &mut self.found[taker as usize];
                *count = if *round == self.round { *count + 1 } else { 1 };
                *round = self.round;
                if *count as usize == market.takes(taker).len() {
                    ready.push(taker);
                }
            }
        }
        let lacking: Vec<u32> =
            wants.iter().filter(|thing| self.seen[**thing as usize] != self.round).copied().collect();
        (!lacking.is_empty()).then_some(lacking)
    }
}

impl Market {
    pub fn walk(&self) -> Walk<'_> {
        let (seen, found) = (vec![0; self.ends.len()], vec![[0; 2]; self.products.len()]);
        Walk { market: self, round: 0, seen, found, things: Vec::new() }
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

    /// Takes in a product, whose line starts at this position of the text, and gives its number.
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
            if link.next == NONE {
                thing.first = number;
            } else if thing.first != NONE {
                let previous = self.products[thing.first as usize].cost;
                if cost < previous {
                    thing.bound = thing.bound.min(previous);
                    thing.first = number;
                }
            }
            if takes != gives {
                thing.first = NONE;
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

    /// Links a product to all that it takes, or gives. `last` is where a thing has its last link of that kind. Returns
    /// where these links begin.
    fn link(&mut self, product: u32, things: &[&str], last: fn(&mut Thing) -> &mut u32) -> u32 {
        let start = self.links.len() as u32;
        for word in things {
            let thing = self.number(word);
            let next = std::mem::replace(last(&mut self.ends[thing as usize]), self.links.len() as u32);
            self.links.push(Link { thing, product, next });
        }
        start
    }

    /// Sells this product no more.
    pub fn retract(&mut self, product: u32) {
        self.products[product as usize].cost = RETRACTED;
    }

    /// The number of the product whose line starts here.
    pub fn product(&self, at: u64) -> u32 {
        self.products.partition_point(|product| u64::from(product.line) < at) as u32
    }

    /// Takes in, or takes back, what somebody says of a product. Only the last thing that they say counts, and whoever
    /// takes that back says nothing.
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

    /// Does somebody speak for this product, or against it?
    pub fn says(&self, who: &str, product: u32) -> Option<bool> {
        self.said.get(&format!("{product} {who}")).map(|said| said.1)
    }

    /// How many people speak against a product, and for it.
    pub fn people(&self, product: u32) -> [u32; 2] {
        self.products[product as usize].people
    }

    /// Is it sold, and not one that the buyer speaks against?
    fn fits(&self, number: u32, need: &Statement) -> bool {
        let product = self.products[number as usize];
        product.cost != RETRACTED && (product.people[0] == 0 || self.says(need.by, number) != Some(false))
    }

    /// More than anything, if it is sold no more.
    pub fn cost(&self, product: u32) -> u64 {
        match self.products[product as usize].cost {
            RETRACTED => u64::MAX,
            cost => cost.into(),
        }
    }

    /// The number of a thing, which may be new.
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

    /// The products of this link and of those before it.
    fn linked(&self, last: u32) -> impl Iterator<Item = u32> {
        let link = |at: u32| (at != NONE).then(|| self.links[at as usize]);
        std::iter::successors(link(last), move |found| link(found.next)).map(|found| found.product)
    }

    /// The products that take a thing.
    fn takers(&self, thing: u32) -> impl Iterator<Item = u32> {
        self.linked(self.ends[thing as usize].taken)
    }

    /// Where the line of a product starts in the text.
    pub fn line(&self, product: u32) -> u64 {
        self.products[product as usize].line.into()
    }

    /// Whom a change of these products can concern: those who have something that can lead to them, and want
    /// something that they can lead to.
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

    /// The products that get someone who has `has` to all of `wants`, or else the
    /// things that nobody makes. A product that several steps build on is paid
    /// once, so the plan costs at most what the search added up, and may not be
    /// the cheapest of all.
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
        let best = self
            .direct(&known, &price, &fits, buyer)
            .unwrap_or_else(|| self.reach(has.iter().filter_map(|thing| self.find(thing)), &known, &price, fits));
        let lacking = wanted.iter().zip(&goals).filter(|(_, goal)| goal.is_none_or(|goal| !best.contains_key(&goal)));
        let lacking: Vec<String> = lacking.map(|(thing, _)| thing.to_string()).collect();
        if !lacking.is_empty() {
            return Err(lacking);
        }
        let mut horizon = known.iter().map(|goal| best[goal].0).max().unwrap_or(0);
        let mut order = self.order(&best, &known);
        let mut cost = order.iter().copied().map(&price).sum();
        if known.len() > 1
            && let Some(budget) = need.budget.filter(|budget| cost > *budget)
        {
            // A newly added bundle can exceed the price of any one goal.
            horizon = horizon.max(budget);
            if let Some((price, plan)) = self.shared_plan(need, &known, budget, &takes, &price) {
                cost = price;
                order = plan;
            } else if known.len() > 2 && known.iter().any(|g| best[g].0 == 0) {
                // Independent free goals need not be covered by the paid bundle.
                let (free, paid): (Vec<_>, Vec<_>) = known.iter().copied().partition(|g| best[g].0 == 0);
                if paid.len() > 1
                    && let Some((total, plan)) = self.shared_plan(need, &paid, budget, takes, &price)
                {
                    cost = total;
                    order = self.order(&best, &free);
                    for p in plan {
                        if !order.contains(&p) {
                            order.push(p);
                        }
                    }
                }
            }
        }
        if order.len() > 1 && order.iter().any(|&p| self.gives(p).len() > 1) {
            let before = order.len();
            self.prune(&mut order, &known);
            if order.len() != before {
                // A withdrawn step can change the search even if the final
                // plan no longer buys it. Recheck relevant changes in Demand.
                horizon = u64::MAX;
                cost = order.iter().copied().map(&price).sum();
            }
        }
        let second = |line: String| line.split_whitespace().nth(1).map(str::to_string);
        let name = |product: &u32| text.line(self.line(*product)).ok().and_then(second).unwrap_or_default();
        Ok(Plan { steps: order.iter().map(name).collect(), products: order, cost, horizon })
    }

    // A selected bundle can also supply another goal or prerequisite.
    // Walk backwards so an input must still be made before its consumer.
    fn prune(&self, order: &mut Vec<u32>, goals: &[u32]) {
        let outputs = |p| self.links.slice(self.gives(p)).iter().map(|link| link.thing);
        if order.len() == 2 && goals.len() == 2 && order.iter().all(|&p| self.takes(p).is_empty()) {
            if let Some(&p) = order.iter().find(|&&p| goals.iter().all(|&g| outputs(p).any(|t| t == g))) {
                order[0] = p;
                order.truncate(1);
            }
            return;
        }
        // Only goals and inputs can become necessary. A bundle may
        // produce many other things we never have to remember.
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

    // Consider a bundle or several offers sharing a single missing input.
    // Each candidate is executable from what the buyer owns plus at most
    // one directly purchasable prerequisite. No recursion over cycles.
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
        // Both lists contain direct products only. Intersect in reverse
        // insertion order and stop as soon as either list is exhausted.
        if let [a, b] = goals
            && [a, b].iter().all(|&&g| self.ends[g as usize].first != NONE)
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
                // For two goals, distinct direct sellers cannot beat the
                // separate minima. Only a bundle can save a payment.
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
                // Outstanding purchases can require an already-listed goal.
                // Preserve input order for the normal plan and its quote ID.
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

    // A floor may bring a cheaper listing level with an earlier one. When
    // another output could reach the queue first, keep the normal traversal
    // so seller checks and diagnostics occur in their original order.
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
        // Only a buyer-owned product can undercut a raised minimum.
        // Compare the actual charge and the original insertion order.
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

    // Products are linked once per distinct input. For a pair, the
    // second input to settle can read the first one's final price.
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

    /// Finds the cheapest way to each of `goals`, for someone who has these things.
    fn reach(
        &self,
        has: impl Iterator<Item = u32>,
        goals: &[u32],
        charge: impl Fn(u32) -> u64,
        fits: impl Fn(u32) -> bool,
    ) -> Best {
        let mut best = Best::new();
        // For each product, how many of the things that it takes were found, and what they cost.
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
            // Private terminal outputs cannot unlock another step or
            // compete with another seller. Keep their earliest event so
            // the first seller check still occurs in the same order.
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
            // (this reads what a product says, so only the cheapest ones are asked)
            if best.contains_key(&thing) {
                continue;
            }
            if let Some(rejected) = giver
                && !fits(rejected)
            {
                // Only the runner-up can reopen a group. Both cheaper
                // candidates have already failed in global queue order.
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
            // Keep the two cheapest alternatives with identical inputs
            // and output. Other paths still compete in the same heap.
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

    /// All products that can be of use for these things, also through others, so that whoever buys looks only at these.
    /// Nothing, if they are more than those to start from: then it is faster to look at all of those.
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
                    // Stop inside high fan-out lists, as soon as the next
                    // traversal step would fall back to the source scan.
                    if !left.is_empty() && products.len() > self.sources.len() {
                        return None;
                    }
                }
            }
        }
        Some(products)
    }

    /// The products behind `goals`, each after those that it builds on.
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
