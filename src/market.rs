//! The one search that answers every question about a document.
//!
//! A product turns the things that it takes into the things that it gives. From
//! what a need has, the search finds the cheapest way to every thing that products
//! can make, alone or one after another (Knuth's version of Dijkstra's algorithm).
//! It stops at what the need wants, and costs nothing for the rest of the market.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};
use std::ops::Range;

use lines::{Table, Text};

use crate::lang::Statement;

/// The products of a document, ready to search. It grows with the document.
/// The names of products aren't in it, but their positions in the text.
#[derive(Default)]
pub struct Market {
    /// In the order of the text.
    products: Vec<Product>,
    /// What the products take and give, each product's after those of the one before it.
    links: Vec<Link>,
    things: Table,
    /// The names of all things, one after another.
    names: String,
    /// For each thing, where its name ends there, and the last link by which a product takes it.
    ends: Vec<(u32, u32)>,
    /// The products that take nothing.
    sources: Vec<u32>,
    /// For each product that people judged, what each of them said, the latest last.
    voices: HashMap<u32, BTreeMap<String, Vec<Voice>>>,
    /// For each of those, how many more speak for it than against it.
    scores: HashMap<u32, i64>,
}

/// What a statement says of a product.
#[derive(Clone, Copy, PartialEq)]
pub struct Voice {
    /// The position of the statement.
    pub at: u32,
    pub good: bool,
}

struct Product {
    name: u32,
    /// [`RETRACTED`], if it is sold no more.
    cost: u32,
    /// Where its links begin: first what it takes, then what it gives.
    takes: u32,
    gives: u32,
}

struct Link {
    thing: u32,
    /// The link before this one by which a product takes the same thing, or [`NONE`].
    next: u32,
}

const NONE: u32 = u32::MAX;
const RETRACTED: u32 = u32::MAX;

#[derive(Debug, PartialEq)]
pub struct Plan {
    /// The products to use, in order.
    pub steps: Vec<String>,
    pub cost: u64,
}

/// The cheapest way to each thing that was found: its cost, and the product that gives it, if any has to.
type Best = HashMap<u32, (u64, Option<u32>)>;

impl Market {
    /// Takes in a product, whose line starts at this position of the text.
    pub fn add(&mut self, at: u64, line: &str, product: &Statement) {
        let name = at + (product.name.as_ptr() as usize - line.as_ptr() as usize) as u64;
        let number = self.products.len() as u32;
        let takes = self.links.len();
        for word in &product.takes {
            let thing = self.number(word);
            if !self.links[takes..].iter().any(|link| link.thing == thing) {
                let next = std::mem::replace(&mut self.ends[thing as usize].1, self.links.len() as u32);
                self.links.push(Link { thing, next });
            }
        }
        let gives = self.links.len();
        for word in &product.gives {
            let thing = self.number(word);
            self.links.push(Link { thing, next: NONE });
        }
        if takes == gives {
            self.sources.push(number);
        }
        let cost = product.cost.unwrap_or(0) as u32;
        self.products.push(Product { name: name as u32, cost, takes: takes as u32, gives: gives as u32 });
    }

    /// Sells the product whose line starts here no more.
    pub fn retract(&mut self, at: u64) {
        let product = self.product(at) as usize;
        self.products[product].cost = RETRACTED;
    }

    /// The number of the product whose line starts here.
    fn product(&self, at: u64) -> u32 {
        self.products.partition_point(|product| u64::from(product.name) < at) as u32
    }

    /// Takes in, or takes back, what somebody says of the product whose line starts here. Only the
    /// last thing that they say counts.
    pub fn judge(&mut self, product: u64, who: &str, voice: Voice, take_back: bool) {
        let product = self.product(product);
        let said = self.voices.entry(product).or_default().entry(who.into()).or_default();
        let worth = |said: &[Voice]| said.last().map_or(0, |voice| if voice.good { 1 } else { -1 });
        let before = worth(said);
        if take_back {
            said.retain(|other| *other != voice);
        } else {
            said.push(voice);
        }
        *self.scores.entry(product).or_default() += worth(said) - before;
    }

    /// Who speaks for the product whose line starts here, and who against it.
    pub fn rating(&self, product: u64) -> (Vec<&str>, Vec<&str>) {
        let voices = self.voices.get(&self.product(product)).into_iter().flatten();
        let last = voices.filter_map(|(who, said)| Some((who.as_str(), said.last()?.good)));
        let (good, bad): (Vec<_>, Vec<_>) = last.partition(|(_, good)| *good);
        let names = |part: Vec<(_, _)>| part.into_iter().map(|(who, _)| who).collect();
        (names(good), names(bad))
    }

    /// Is it sold, and well enough liked?
    fn fits(&self, product: u32, liked: Option<u64>) -> bool {
        let score = || self.scores.get(&product).copied().unwrap_or(0);
        self.products[product as usize].cost != RETRACTED && liked.is_none_or(|least| score() >= least as i64)
    }

    /// The number of a thing, which is new if no product had it before.
    fn number(&mut self, name: &str) -> u32 {
        self.find(name).unwrap_or_else(|| {
            self.names += name;
            self.ends.push((self.names.len() as u32, NONE));
            self.things.push(name)
        })
    }

    fn find(&self, name: &str) -> Option<u32> {
        self.things.find(name, |thing| {
            let end = self.ends[thing as usize].0 as usize;
            let start = if thing == 0 { 0 } else { self.ends[thing as usize - 1].0 as usize };
            self.names[start..end] == *name
        })
    }

    fn takes(&self, product: u32) -> Range<usize> {
        let product = &self.products[product as usize];
        product.takes as usize..product.gives as usize
    }

    fn gives(&self, product: u32) -> Range<usize> {
        let end = self.products.get(product as usize + 1).map_or(self.links.len(), |next| next.takes as usize);
        self.products[product as usize].gives as usize..end
    }

    /// The products that take a thing.
    fn takers(&self, thing: u32) -> impl Iterator<Item = u32> {
        let link = |at: u32| (at != NONE).then_some(at);
        let links =
            std::iter::successors(link(self.ends[thing as usize].1), move |at| link(self.links[*at as usize].next));
        links.map(|at| self.products.partition_point(|product| product.takes <= at) as u32 - 1)
    }

    /// The products that get someone who has `has` to all of `wants`, or else the
    /// things that nobody makes. A product that several steps build on is paid
    /// once, so the plan costs at most what the search added up, and may not be
    /// the cheapest of all. With `liked`, it has only products that so many more people speak for than against.
    pub fn plan(&self, text: &Text, has: &[&str], wants: &[&str], liked: Option<u64>) -> Result<Plan, Vec<String>> {
        let wanted: Vec<&str> = wants.iter().filter(|thing| !has.contains(thing)).copied().collect();
        let goals: Vec<Option<u32>> = wanted.iter().map(|thing| self.find(thing)).collect();
        let known: Vec<u32> = goals.iter().flatten().copied().collect();
        let best = self.reach(has.iter().filter_map(|thing| self.find(thing)), &known, liked);
        let lacking = wanted.iter().zip(&goals).filter(|(_, goal)| goal.is_none_or(|goal| !best.contains_key(&goal)));
        let lacking: Vec<String> = lacking.map(|(thing, _)| thing.to_string()).collect();
        if !lacking.is_empty() {
            return Err(lacking);
        }
        let order = self.order(&best, known);
        let cost = order.iter().map(|at| u64::from(self.products[*at as usize].cost)).sum();
        let name = |at: &u32| text.word(self.products[*at as usize].name.into()).unwrap_or_default();
        Ok(Plan { steps: order.iter().map(name).collect(), cost })
    }

    /// Finds the cheapest way to each of `goals`, for someone who has these things.
    fn reach(&self, has: impl Iterator<Item = u32>, goals: &[u32], liked: Option<u64>) -> Best {
        let mut best = Best::new();
        // For each product, how many of the things that it takes were found, and what they cost.
        let mut found: HashMap<u32, (usize, u64)> = HashMap::new();
        let mut queue: BinaryHeap<_> = has.map(|thing| Reverse((0, thing, None))).collect();
        let offer = |queue: &mut BinaryHeap<_>, product: u32, paid: u64| {
            let cost = paid.saturating_add(self.products[product as usize].cost.into());
            let gives = &self.links[self.gives(product)];
            queue.extend(gives.iter().map(|link| Reverse((cost, link.thing, Some(product)))));
        };
        let sold = self.sources.iter().filter(|source| self.fits(**source, liked));
        sold.for_each(|source| offer(&mut queue, *source, 0));
        let mut open: HashSet<u32> = goals.iter().copied().collect();
        while !open.is_empty()
            && let Some(Reverse((cost, thing, giver))) = queue.pop()
        {
            if best.contains_key(&thing) {
                continue;
            }
            best.insert(thing, (cost, giver));
            open.remove(&thing);
            for taker in self.takers(thing).filter(|taker| self.fits(*taker, liked)) {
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
                stack.extend(self.links[self.takes(product)].iter().filter_map(|link| giver(link.thing)));
            }
        }
        order
    }
}
