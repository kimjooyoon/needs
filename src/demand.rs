//! What the needs of a document lack. It is kept, and after a change of the market only the needs that the change
//! can concern are planned again.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use lines::{Array, Part};

use crate::market::Reach;

#[derive(Default)]
pub struct Demand {
    /// In the order of the text.
    needs: Array<Need>,
    /// What the needs have and want, each need's after those of the one before it.
    things: Array<u32>,
    /// What the plans buy and what the needs lack, as chains.
    links: Array<Link>,
    /// The products that were added, retracted or judged since the last time.
    changed: Array<u32>,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Need {
    /// The number of the statement.
    number: u32,
    has: u32,
    wants: u32,
    /// What came out: the last of the things that it lacks, or one of these numbers.
    outcome: u32,
    /// The last of the products in its plan, if there is one.
    buys: u32,
    /// A hash of who needs it.
    by: u32,
}

const UNKNOWN: u32 = u32::MAX;
const SOLVED: u32 = u32::MAX - 1;
const TOO_DEAR: u32 = u32::MAX - 2;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Link {
    /// A thing, or a product.
    number: u32,
    /// Another one of the same chain, or [`SOLVED`], its end.
    next: u32,
}

pub enum Outcome {
    /// With the products to buy.
    Solved(Vec<u32>),
    TooDear(Vec<u32>),
    Lacks(Vec<u32>),
}

/// FNV-1a.
fn hash(who: &str) -> u32 {
    who.bytes().fold(0x811c_9dc5, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193))
}

impl Demand {
    pub fn parts(&mut self) -> Vec<&mut dyn Part> {
        vec![&mut self.needs, &mut self.things, &mut self.links, &mut self.changed]
    }

    pub fn add(&mut self, number: u32, by: &str, has: &[u32], wants: &[u32]) {
        let at = self.things.len() as u32;
        self.things.extend(has);
        self.things.extend(wants);
        self.needs.push(Need {
            by: hash(by),
            number,
            has: at,
            wants: at + has.len() as u32,
            outcome: UNKNOWN,
            buys: SOLVED,
        });
    }

    /// The needs of somebody, the last one first, and maybe a few of others.
    pub fn of(&self, who: &str) -> impl Iterator<Item = usize> {
        let by = hash(who);
        (0..self.needs.len()).rev().filter(move |need| self.needs[*need].by == by)
    }

    /// Whether the products to buy are known, and not too dear.
    pub fn is_solved(&self, need: usize) -> bool {
        self.needs[need].outcome == SOLVED
    }

    pub fn change(&mut self, product: u32) {
        self.changed.push(product);
    }

    pub fn changed(&self) -> Vec<u32> {
        (0..self.changed.len()).map(|at| self.changed[at]).collect()
    }

    pub fn len(&self) -> usize {
        self.needs.len()
    }

    /// The number of the statement of a need.
    pub fn number(&self, need: usize) -> u32 {
        self.needs[need].number
    }

    fn concerns(&self, need: usize, reach: &Reach) -> bool {
        let Need { has, wants, .. } = self.needs[need];
        let end = self.needs_end(need);
        let things = |range: Range<u32>| self.things.slice(range.start as usize..range.end as usize);
        reach.concerns(things(has..wants), things(wants..end))
    }

    fn needs_end(&self, need: usize) -> u32 {
        if need + 1 < self.needs.len() { self.needs[need + 1].has } else { self.things.len() as u32 }
    }

    /// The needs whose outcome isn't known, or may be another since the last time.
    pub fn open(&self, reach: Option<&Reach>) -> Vec<usize> {
        let is_open = |need: &usize| {
            self.needs[*need].outcome == UNKNOWN || reach.is_some_and(|reach| self.concerns(*need, reach))
        };
        (0..self.needs.len()).filter(is_open).collect()
    }

    fn chain(&mut self, numbers: Vec<u32>) -> u32 {
        numbers.into_iter().rev().fold(SOLVED, |next, number| {
            self.links.push(Link { number, next });
            self.links.len() as u32 - 1
        })
    }

    fn follow(&self, chain: u32) -> impl Iterator<Item = u32> {
        let link = |at: u32| (at < TOO_DEAR).then(|| self.links[at as usize]);
        std::iter::successors(link(chain), move |found| link(found.next)).map(|found| found.number)
    }

    fn keep(&mut self, need: usize, outcome: Outcome) {
        let (outcome, buys) = match outcome {
            Outcome::Solved(products) => (SOLVED, self.chain(products)),
            Outcome::TooDear(products) => (TOO_DEAR, self.chain(products)),
            Outcome::Lacks(things) => (self.chain(things), SOLVED),
        };
        (self.needs[need].outcome, self.needs[need].buys) = (outcome, buys);
    }

    /// Keeps what came out for all that were open.
    pub fn settle(&mut self, outcomes: impl IntoIterator<Item = (usize, Outcome)>) {
        outcomes.into_iter().for_each(|(need, outcome)| self.keep(need, outcome));
        self.changed = Array::default();
        // What earlier outcomes left is dropped when it is most of the list.
        let used = |need: usize| self.lacking(need).count() + self.buys(need).count();
        if self.links.len() > 2 * (0..self.needs.len()).map(used).sum::<usize>() + self.needs.len() {
            let known = (0..self.needs.len()).filter(|need| self.needs[*need].outcome != UNKNOWN);
            let all: Vec<_> = known.map(|need| (need, self.outcome(need))).collect();
            self.links = Array::default();
            all.into_iter().for_each(|(need, outcome)| self.keep(need, outcome));
        }
    }

    /// The products in the plan of a need.
    pub fn buys(&self, need: usize) -> impl Iterator<Item = u32> {
        self.follow(self.needs[need].buys)
    }

    /// What came out the last time, if anything did.
    pub fn known(&self, need: usize) -> Option<Outcome> {
        (self.needs[need].outcome != UNKNOWN).then(|| self.outcome(need))
    }

    /// What came out the last time.
    fn outcome(&self, need: usize) -> Outcome {
        match self.needs[need].outcome {
            SOLVED | UNKNOWN => Outcome::Solved(self.buys(need).collect()),
            TOO_DEAR => Outcome::TooDear(self.buys(need).collect()),
            _ => Outcome::Lacks(self.lacking(need).collect()),
        }
    }

    /// The things that a need lacks, without those that cost too much.
    pub fn lacking(&self, need: usize) -> impl Iterator<Item = u32> {
        self.follow(self.needs[need].outcome)
    }

    pub fn is_too_dear(&self, need: usize) -> bool {
        self.needs[need].outcome == TOO_DEAR
    }
}
