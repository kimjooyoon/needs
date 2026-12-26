use std::collections::HashMap;
use std::ops::Range;

#[path = "market_walk.rs"]
mod walk;
pub use walk::{MissingIds, Reach};
#[path = "market_budget.rs"]
mod budget;
#[path = "market_planning.rs"]
mod planning;
#[path = "market_search.rs"]
mod search;

use bytemuck::{Pod, Zeroable};
use lines::{Array, Map, Part, Table};

use crate::lang::Statement;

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

const LOOKS: usize = 1 << 16;

impl Market {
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
}
