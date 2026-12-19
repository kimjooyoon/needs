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
use lines::{Array, Part, Table, Text};

use crate::lang::Statement;

/// See [`Market::reach_of`].
pub struct Reach {
    before: Vec<bool>,
    /// Can somebody get there who has nothing?
    from_nothing: bool,
    after: Vec<bool>,
}

impl Reach {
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
    /// Who said something of a product. There is an entry for each person and product.
    judges: Table,
    people: Array<Person>,
    voices: Array<Said>,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Thing {
    /// Where its name ends in the names.
    end: u32,
    /// The last links by which a product takes it and gives it, or [`NONE`].
    taken: u32,
    given: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Person {
    product: u32,
    /// Where the person's name stands in the text.
    name: u32,
    /// The last thing that they said of the product, or [`NONE`].
    said: u32,
    /// Another one who said something of it, or [`NONE`].
    next: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Said {
    /// The position of the statement.
    at: u32,
    /// 1 for the product, -1 against it, and 0 if it was taken back.
    worth: i32,
    /// What the same person said before, or [`NONE`].
    before: u32,
}

/// What a statement says of a product.
pub struct Voice<'a> {
    pub who: &'a str,
    /// The positions of that name and of the statement.
    pub who_at: u32,
    pub at: u32,
    pub good: bool,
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
    /// The last one who said something of it, or [`NONE`].
    people: u32,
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
/// Whoever says more than this about one product is heard only for the last of it.
const LOOKED_AT: usize = 100;
const RETRACTED: u32 = u32::MAX;

#[derive(Debug, PartialEq)]
pub struct Plan {
    /// The products to use, in order.
    pub steps: Vec<String>,
    /// The numbers of the same products.
    pub products: Vec<u32>,
    pub cost: u64,
    /// What the dearest of the wanted things costs by itself.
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
                if product.people != NONE {
                    return None; // It depends on who said what.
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

    pub fn name(&self, thing: u32) -> String {
        let start = if thing == 0 { 0 } else { self.ends[thing as usize - 1].end as usize };
        String::from_utf8_lossy(self.names.slice(start..self.ends[thing as usize].end as usize)).into()
    }

    pub fn parts(&mut self) -> Vec<&mut dyn Part> {
        let mut parts: Vec<&mut dyn Part> = vec![&mut self.products, &mut self.links, &mut self.names, &mut self.ends];
        parts.extend([&mut self.sources as &mut dyn Part, &mut self.people, &mut self.voices]);
        parts.extend(self.things.parts().into_iter().chain(self.judges.parts()));
        parts
    }

    /// Takes in a product, whose line starts at this position of the text, and gives its number.
    pub fn add(&mut self, at: u64, product: &Statement) -> u32 {
        let number = self.products.len() as u32;
        let takes = self.links.len();
        for word in &product.takes {
            let thing = self.number(word);
            let next = std::mem::replace(&mut self.ends[thing as usize].taken, self.links.len() as u32);
            self.links.push(Link { thing, product: number, next });
        }
        let gives = self.links.len();
        for word in &product.gives {
            let thing = self.number(word);
            let next = std::mem::replace(&mut self.ends[thing as usize].given, self.links.len() as u32);
            self.links.push(Link { thing, product: number, next });
        }
        if takes == gives {
            self.sources.push(number);
        }
        let cost = product.cost.unwrap_or(0) as u32;
        let (line, takes, gives) = (at as u32, takes as u32, gives as u32);
        self.products.push(Product { line, cost, takes, gives, people: NONE });
        number
    }

    /// Sells the product whose line starts here no more.
    pub fn retract(&mut self, at: u64) {
        let product = self.product(at) as usize;
        self.products[product].cost = RETRACTED;
    }

    /// The number of the product whose line starts here.
    pub fn product(&self, at: u64) -> u32 {
        self.products.partition_point(|product| u64::from(product.line) < at) as u32
    }

    /// Takes in, or takes back, what somebody says of the product whose line starts here. Only the
    /// last thing that they say counts.
    pub fn judge(&mut self, text: &Text, product: u64, voice: &Voice, take_back: bool) {
        let product = self.product(product);
        let key = format!("{product} {}", voice.who);
        let person = self.find_person(text, product, voice.who, &key).unwrap_or_else(|| {
            let next = std::mem::replace(&mut self.products[product as usize].people, self.people.len() as u32);
            self.people.push(Person { product, name: voice.who_at, said: NONE, next });
            self.judges.push(&key)
        });
        let last = self.people[person as usize].said;
        if take_back {
            let mut said = last;
            while said != NONE && self.voices[said as usize].at != voice.at {
                said = self.voices[said as usize].before;
            }
            if said != NONE {
                self.voices[said as usize].worth = 0;
            }
        } else {
            self.people[person as usize].said = self.voices.len() as u32;
            self.voices.push(Said { at: voice.at, worth: if voice.good { 1 } else { -1 }, before: last });
        }
    }

    /// What the last of these that wasn't taken back is worth.
    fn worth(&self, mut said: u32) -> i32 {
        while said != NONE {
            let Said { worth, before, .. } = self.voices[said as usize];
            if worth != 0 {
                return worth;
            }
            said = before;
        }
        0
    }

    /// Was the last thing that they said of the product whose line starts here good?
    pub fn praises(&self, text: &Text, who: &str, product: u64) -> bool {
        self.person(text, self.product(product), who).is_some_and(|said| self.worth(said) > 0)
    }

    /// How many more people speak for a product than against it. `counts` is asked where each statement starts: who said
    /// something that is `Some(true)` is heard, whatever they said last, and after `Some(false)` only against it.
    pub fn score(&self, product: u32, counts: impl Fn(u64) -> Option<bool>) -> i64 {
        self.judges_of(product).map(|person| self.heard(&person, &counts)).sum()
    }

    /// Is the score at least this? Asks only until that is clear: first those who speak against it.
    pub fn is_liked(&self, product: u32, least: i64, counts: impl Fn(u64) -> Option<bool>) -> bool {
        let (against, others): (Vec<Person>, Vec<Person>) = self
            .judges_of(product)
            .filter(|person| self.worth(person.said) != 0)
            .partition(|person| self.worth(person.said) < 0);
        let mut score: i64 = against.iter().map(|person| self.heard(person, &counts)).sum();
        for (asked, person) in others.iter().enumerate() {
            if score >= least || score + ((others.len() - asked) as i64) < least {
                break;
            }
            score += self.heard(person, &counts);
        }
        score >= least
    }

    /// All who said something of a product.
    fn judges_of(&self, product: u32) -> impl Iterator<Item = Person> {
        let people = |at: u32| (at != NONE).then(|| self.people[at as usize]);
        let first = people(self.products[product as usize].people);
        std::iter::successors(first, move |person| people(person.next))
    }

    /// What somebody adds to the score.
    fn heard(&self, person: &Person, counts: impl Fn(u64) -> Option<bool>) -> i64 {
        let voice = |at: u32| (at != NONE).then(|| self.voices[at as usize]);
        let voices =
            std::iter::successors(voice(person.said), |said| voice(said.before)).filter(|said| said.worth != 0);
        let heard = voices.take(LOOKED_AT).filter_map(|said| counts(said.at.into())).max();
        heard.map_or(0, |heard| self.worth(person.said).min(heard.into()).into())
    }

    /// Is it sold, and not one that the buyer speaks against?
    fn fits(&self, text: &Text, number: u32, need: &Statement) -> bool {
        let product = self.products[number as usize];
        product.cost != RETRACTED
            && (product.people == NONE || self.person(text, number, need.by).is_none_or(|said| self.worth(said) >= 0))
    }

    /// The last thing that somebody said of a product.
    fn person(&self, text: &Text, product: u32, who: &str) -> Option<u32> {
        self.find_person(text, product, who, &format!("{product} {who}")).map(|at| self.people[at as usize].said)
    }

    fn find_person(&self, text: &Text, product: u32, who: &str, key: &str) -> Option<u32> {
        self.judges.find(key, |person| {
            let Person { product: judged, name, .. } = self.people[person as usize];
            judged == product && text.word(name.into()).is_ok_and(|name| name == who)
        })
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
            self.ends.push(Thing { end: self.names.len() as u32, taken: NONE, given: NONE });
            self.things.push(name)
        })
    }

    pub fn find(&self, name: &str) -> Option<u32> {
        self.things.find(name, |thing| {
            let end = self.ends[thing as usize].end as usize;
            let start = if thing == 0 { 0 } else { self.ends[thing as usize - 1].end as usize };
            self.names.slice(start..end) == name.as_bytes()
        })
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
        let link = |at: u32| (at != NONE).then_some(at);
        let links = std::iter::successors(link(last), move |at| link(self.links[*at as usize].next));
        links.map(|at| self.links[at as usize].product)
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
        let Statement { has, wants, .. } = need;
        let wanted: Vec<&str> = wants.iter().filter(|thing| !has.contains(thing)).copied().collect();
        let made = |thing: &u32| self.ends[*thing as usize].given != NONE;
        let goals: Vec<Option<u32>> = wanted.iter().map(|thing| self.find(thing).filter(made)).collect();
        let known: Vec<u32> = goals.iter().flatten().copied().collect();
        let best = self.reach(has.iter().filter_map(|thing| self.find(thing)), &known, |product| {
            self.fits(text, product, need) && takes(product)
        });
        let lacking = wanted.iter().zip(&goals).filter(|(_, goal)| goal.is_none_or(|goal| !best.contains_key(&goal)));
        let lacking: Vec<String> = lacking.map(|(thing, _)| thing.to_string()).collect();
        if !lacking.is_empty() {
            return Err(lacking);
        }
        let horizon = known.iter().map(|goal| best[goal].0).max().unwrap_or(0);
        let order = self.order(&best, known);
        let cost = order.iter().map(|at| u64::from(self.products[*at as usize].cost)).sum();
        let second = |line: String| line.split_whitespace().nth(1).map(str::to_string);
        let name = |product: &u32| text.line(self.line(*product)).ok().and_then(second).unwrap_or_default();
        Ok(Plan { steps: order.iter().map(name).collect(), products: order, cost, horizon })
    }

    /// Finds the cheapest way to each of `goals`, for someone who has these things.
    fn reach(&self, has: impl Iterator<Item = u32>, goals: &[u32], fits: impl Fn(u32) -> bool) -> Best {
        let mut best = Best::new();
        // For each product, how many of the things that it takes were found, and what they cost.
        let mut found: HashMap<u32, (usize, u64)> = HashMap::new();
        let mut queue: BinaryHeap<_> = has.map(|thing| Reverse((0, thing, None))).collect();
        let offer = |queue: &mut BinaryHeap<_>, product: u32, paid: u64| {
            let cost = paid.saturating_add(self.products[product as usize].cost.into());
            let gives = self.links.slice(self.gives(product));
            queue.extend(gives.iter().map(|link| Reverse((cost, link.thing, Some(product)))));
        };
        let useful = self.behind(goals);
        let is_useful = |product: &u32| useful.as_ref().is_none_or(|useful| useful.contains(product));
        let sources: Vec<u32> = match &useful {
            Some(useful) => useful.iter().copied().filter(|product| self.takes(*product).is_empty()).collect(),
            None => (0..self.sources.len()).map(|at| self.sources[at]).collect(),
        };
        sources.into_iter().for_each(|source| offer(&mut queue, source, 0));
        let mut open: HashSet<u32> = goals.iter().copied().collect();
        while !open.is_empty()
            && let Some(Reverse((cost, thing, giver))) = queue.pop()
        {
            // (this reads what a product says, so only the cheapest ones are asked)
            if best.contains_key(&thing) || giver.is_some_and(|product| !fits(product)) {
                continue;
            }
            best.insert(thing, (cost, giver));
            open.remove(&thing);
            for taker in self.takers(thing).filter(is_useful) {
                let (count, paid) = found.entry(taker).or_default();
                *count += 1;
                *paid = paid.saturating_add(cost);
                if *count == self.takes(taker).len() {
                    offer(&mut queue, taker, *paid);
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
            if products.len() > self.sources.len() {
                return None;
            }
            if things.insert(thing) {
                let new = self.linked(self.ends[thing as usize].given).filter(|product| products.insert(*product));
                new.for_each(|product| {
                    left.extend(self.links.slice(self.takes(product)).iter().map(|link| link.thing))
                });
            }
        }
        Some(products)
    }

    /// The products behind `goals`, each after those that it builds on.
    fn order(&self, best: &Best, goals: Vec<u32>) -> Vec<u32> {
        let giver = |thing: u32| Some((best.get(&thing)?.1?, false));
        let (mut order, mut done) = (Vec::new(), HashSet::new());
        let mut stack: Vec<(u32, bool)> = goals.into_iter().filter_map(giver).collect();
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
