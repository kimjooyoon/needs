//! What the needs of a document lack. It is kept, and after a change of the market only the needs that the change
//! can concern are planned again.

use std::collections::HashSet;

use bytemuck::{Pod, Zeroable};
use lines::{Array, Part, Whole};

use crate::market::Reach;

#[derive(Default)]
pub struct Demand {
    /// In the order of the text.
    needs: Array<Need>,
    // Block-local offsets keep reverse lookup at two bytes per need plus the bucket heads.
    heads: Array<u16>,
    previous: Array<u16>,
    /// What the needs have and want, each need's after those of the one before it.
    things: Array<u32>,
    /// What the plans buy and what the needs lack, as chains.
    links: Array<Link>,
    /// What became of products since the last time.
    changed: Array<Change>,
    /// For each wanted thing, the head and length of its chain of needs.
    wanted: Array<[u32; 2]>,
    requests: Array<Link>,
    /// New needs form a suffix. Older ones without an outcome are kept separately.
    settled: Whole<usize>,
    pending: Array<u32>,
    /// Links left behind by replaced plans.
    stale: Whole<usize>,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Change {
    product: u32,
    /// [`ADDED`], [`RETRACTED`] or [`JUDGED`].
    what: u32,
    /// A hash of who did that.
    who: u32,
}

pub const ADDED: u32 = 0;
pub const RETRACTED: u32 = 1;
pub const JUDGED: u32 = 2;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Need {
    /// The number of the statement.
    number: u32,
    has: u32,
    wants: u32,
    /// The outcome tag, plus SINGLE when the value fits here.
    outcome: u32,
    /// One product or missing thing, or the head of its chain.
    plan: u32,
    /// A hash of who needs it.
    by: u32,
    /// What the dearest of the things cost that it wants. A product that costs more changes nothing for it.
    horizon: u32,
}

const BLOCK: usize = 4096;
const BUCKETS: usize = 256;
const END: u32 = u32::MAX;
const UNKNOWN: u32 = 0;
const SOLVED: u32 = 1;
const TOO_DEAR: u32 = 2;
const LACKS: u32 = 3;
const SINGLE: u32 = 4;

impl Need {
    fn kind(self) -> u32 {
        self.outcome & !SINGLE
    }
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Link {
    /// A thing, or a product.
    number: u32,
    /// Another one of the same chain, or [`END`], its end.
    next: u32,
}

#[cfg_attr(test, derive(Debug, PartialEq))]
pub enum Outcome {
    /// With the products to buy.
    Solved(Vec<u32>),
    TooDear(Vec<u32>),
    Lacks(Vec<u32>),
}

/// FNV-1a.
pub(crate) fn hash(who: &str) -> u32 {
    who.bytes().fold(0x811c_9dc5, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193))
}

impl Demand {
    pub fn parts(&mut self) -> Vec<&mut dyn Part> {
        vec![
            &mut self.needs,
            &mut self.heads,
            &mut self.previous,
            &mut self.things,
            &mut self.links,
            &mut self.changed,
            &mut self.wanted,
            &mut self.requests,
            &mut self.settled,
            &mut self.pending,
            &mut self.stale,
        ]
    }

    pub fn add(&mut self, number: u32, by: &str, has: &[u32], wants: &[u32]) {
        let at = self.things.len() as u32;
        self.things.extend(has);
        self.things.extend(wants);
        let need = self.needs.len() as u32;
        for &thing in wants {
            let index = thing as usize;
            while self.wanted.len() <= index {
                self.wanted.push([END, 0]);
            }
            let [next, count] = self.wanted[index];
            self.wanted[index] = [self.requests.len() as u32, count + 1];
            self.requests.push(Link { number: need, next });
        }
        let by = hash(by);
        let offset = self.needs.len() % BLOCK;
        if offset == 0 {
            self.heads.extend(&[u16::MAX; BUCKETS]);
        }
        let bucket = self.heads.len() - BUCKETS + by as usize % BUCKETS;
        self.previous.push(self.heads[bucket]);
        self.heads[bucket] = offset as u16;
        self.needs.push(Need {
            by,
            number,
            has: at,
            wants: at + has.len() as u32,
            outcome: UNKNOWN,
            plan: END,
            horizon: u32::MAX,
        });
    }

    /// The needs of somebody, the last one first, and maybe a few of others.
    pub fn of(&self, who: &str) -> impl Iterator<Item = usize> {
        let by = hash(who);
        let bucket = by as usize % BUCKETS;
        (0..self.heads.len() / BUCKETS).rev().flat_map(move |block| {
            let mut offset = self.heads[block * BUCKETS + bucket];
            std::iter::from_fn(move || {
                while offset != u16::MAX {
                    let at = block * BLOCK + usize::from(offset);
                    offset = self.previous[at];
                    if self.needs[at].by == by {
                        return Some(at);
                    }
                }
                None
            })
        })
    }

    /// Whether the products to buy are known, and not too dear.
    pub fn is_solved(&self, need: usize) -> bool {
        self.needs[need].kind() == SOLVED
    }

    /// Takes in what somebody did to a product: [`ADDED`], [`RETRACTED`] or [`JUDGED`].
    pub fn change(&mut self, product: u32, what: u32, who: &str) {
        self.changed.push(Change { product, what, who: hash(who) });
    }

    pub fn changed(&self) -> Vec<u32> {
        (0..self.changed.len()).map(|at| self.changed[at].product).collect()
    }

    pub fn len(&self) -> usize {
        self.needs.len()
    }

    /// Stands for whoever has this need.
    pub fn who(&self, need: usize) -> u32 {
        self.needs[need].by
    }

    /// The number of the statement of a need.
    pub fn number(&self, need: usize) -> u32 {
        self.needs[need].number
    }

    /// What a need has and wants.
    pub fn need(&self, need: usize) -> (&[u32], &[u32]) {
        let Need { has, wants, .. } = self.needs[need];
        let end = if need + 1 < self.needs.len() { self.needs[need + 1].has as usize } else { self.things.len() };
        (self.things.slice(has as usize..wants as usize), self.things.slice(wants as usize..end))
    }

    fn unknown(&self) -> impl Iterator<Item = usize> {
        (0..self.pending.len()).map(|i| self.pending[i] as usize).chain(*self.settled..self.needs.len())
    }

    /// Use the full scan if collecting and sorting the candidates would cost more.
    fn candidates(&self, reach: &Reach) -> Option<Vec<usize>> {
        let limit = self.needs.len() / 16;
        if self.pending.len() + (self.needs.len() - *self.settled) >= limit || self.wanted.len() > self.needs.len() {
            return None;
        }
        let mut found: Vec<_> = self.unknown().collect();
        for thing in reach.affected(self.wanted.len()) {
            let [mut at, count] = self.wanted[thing];
            if found.len() + count as usize >= limit {
                return None;
            }
            while at != END {
                let link = self.requests[at as usize];
                found.push(link.number as usize);
                at = link.next;
            }
        }
        found.sort_unstable();
        found.dedup();
        Some(found)
    }

    /// The needs whose outcome isn't known, or may be another since the last time.
    pub fn open(&self, reach: Option<&Reach>, cost: impl Fn(u32) -> u64) -> Vec<usize> {
        let Some(reach) = reach else { return self.unknown().collect() };
        // Among additions only the cheapest can change whether the cost fits a horizon.
        let (mut judges, mut removed) = (HashSet::new(), HashSet::new());
        let mut cheapest: Option<u64> = None;
        for i in 0..self.changed.len() {
            let Change { product, what, who } = self.changed[i];
            match what {
                JUDGED => {
                    judges.insert(who);
                }
                RETRACTED => {
                    removed.insert(product);
                }
                _ => {
                    cheapest = Some(cost(product).min(cheapest.unwrap_or(u64::MAX)));
                }
            }
        }
        let is_open = |&need: &usize| {
            let entry = self.needs[need];
            if entry.kind() == UNKNOWN {
                return true;
            }
            let (has, wants) = self.need(need);
            reach.concerns(has, wants)
                && (judges.contains(&entry.by)
                    || (entry.kind() == LACKS && (cheapest.is_some() || !removed.is_empty()))
                    || cheapest.is_some_and(|cost| entry.horizon == u32::MAX || cost <= entry.horizon.into())
                    || (!removed.is_empty()
                        && (entry.horizon == u32::MAX || self.buys(need).any(|product| removed.contains(&product)))))
        };
        if let Some(mut candidates) = self.candidates(reach) {
            candidates.retain(is_open);
            return candidates;
        }
        (0..self.needs.len()).filter(is_open).collect()
    }

    fn follow(&self, head: u32) -> impl Iterator<Item = u32> {
        let link = |at: u32| (at != END).then(|| self.links[at as usize]);
        std::iter::successors(link(head), move |found| link(found.next)).map(|found| found.number)
    }

    fn keep(&mut self, need: usize, outcome: Outcome) {
        let (kind, numbers) = match outcome {
            Outcome::Solved(products) => (SOLVED, products),
            Outcome::TooDear(products) => (TOO_DEAR, products),
            Outcome::Lacks(things) => (LACKS, things),
        };
        let (tag, plan) = if let [one] = numbers.as_slice() {
            (kind | SINGLE, *one)
        } else {
            let head = numbers.into_iter().rev().fold(END, |next, number| {
                self.links.push(Link { number, next });
                self.links.len() as u32 - 1
            });
            (kind, head)
        };
        (self.needs[need].outcome, self.needs[need].plan) = (tag, plan);
    }

    /// Keeps what came out for all that were open.
    pub fn settle(&mut self, outcomes: impl IntoIterator<Item = (usize, Outcome, u64)>) {
        for (need, outcome, horizon) in outcomes {
            let old = self.needs[need];
            if old.outcome & SINGLE == 0 {
                *self.stale += self.follow(old.plan).count();
            }
            self.keep(need, outcome);
            self.needs[need].horizon = horizon.min(u32::MAX.into()) as u32;
        }
        let mut left = Array::default();
        for need in self.unknown() {
            if self.needs[need].outcome == UNKNOWN {
                left.push(need as u32);
            }
        }
        self.pending = left;
        *self.settled = self.needs.len();
        self.changed = Array::default();
        // What earlier outcomes left is dropped when it is most of the list.
        if *self.stale > self.links.len() - *self.stale + self.needs.len() {
            *self.stale = 0;
            let all: Vec<_> = (0..self.needs.len()).filter_map(|need| Some((need, self.known(need)?))).collect();
            self.links = Array::default();
            all.into_iter().for_each(|(need, outcome)| self.keep(need, outcome));
        }
    }

    fn items(&self, need: usize, missing: bool) -> impl Iterator<Item = u32> {
        let entry = self.needs[need];
        let head = if (entry.kind() == LACKS) == missing { entry.plan } else { END };
        let single = entry.outcome & SINGLE != 0;
        let one = (single && head != END).then_some(head);
        one.into_iter().chain(self.follow(if single { END } else { head }))
    }

    pub fn buys(&self, need: usize) -> impl Iterator<Item = u32> {
        self.items(need, false)
    }

    pub fn known(&self, need: usize) -> Option<Outcome> {
        match self.needs[need].kind() {
            UNKNOWN => None,
            SOLVED => Some(Outcome::Solved(self.buys(need).collect())),
            TOO_DEAR => Some(Outcome::TooDear(self.buys(need).collect())),
            _ => Some(Outcome::Lacks(self.lacking(need).collect())),
        }
    }

    pub fn lacking(&self, need: usize) -> impl Iterator<Item = u32> {
        self.items(need, true)
    }

    pub fn lacks(&self, need: usize, things: &[u32]) -> bool {
        self.needs[need].kind() == LACKS && self.lacking(need).eq(things.iter().copied())
    }

    pub fn is_too_dear(&self, need: usize) -> bool {
        self.needs[need].kind() == TOO_DEAR
    }
}

#[test]
fn candidates_keep_document_order_across_partial_settlements() {
    use crate::{Statement, market::Market};
    let mut market = Market::default();
    market.add(0, &Statement { gives: vec!["x", "y"], ..Default::default() });
    let other = market.number("other");
    let reach = market.reach_of(&[0]);
    let mut d = Demand::default();
    for i in 0..512 {
        d.add(i, "ann", &[], if matches!(i, 2 | 7 | 23) { &[0, 1] } else { std::slice::from_ref(&other) });
    }
    d.settle((0..512).filter(|&i| i != 11).map(|i| (i, Outcome::Solved(vec![i as u32]), 3)));
    d.add(512, "bob", &[], &[0]);
    assert_eq!(d.open(None, |_| 0), [11, 512]);
    assert_eq!(d.candidates(&reach).unwrap(), [2, 7, 11, 23, 512]);
    d.change(7, RETRACTED, "ann");
    d.change(0, ADDED, "ann");
    assert_eq!(d.open(Some(&reach), |_| 4), [7, 11, 512]);
    assert_eq!(d.open(Some(&reach), |_| 3), [2, 7, 11, 23, 512]);
    d.settle([(11, Outcome::Lacks(vec![other]), 0), (512, Outcome::TooDear(vec![0]), 0)]);
    assert!(d.open(None, |_| 0).is_empty());
    assert!(d.lacks(11, &[other]) && d.is_too_dear(512));
    d.change(0, JUDGED, "ann");
    assert_eq!(d.open(Some(&reach), |_| 0), [2, 7, 23]);
    for _ in 0..6 {
        d.settle((0..511).map(|i| (i, Outcome::Solved(vec![1, 2, 3]), 3)));
        assert!(d.buys(10).eq([1, 2, 3]));
        assert!(d.buys(512).eq([0]));
    }
    assert!(d.links.len() < 4 * 511 * 3);
}

#[test]
fn owner_buckets_match_reverse_scans_across_block_edges() {
    let mut demand = Demand::default();
    assert_eq!(demand.of("ann").next(), None);
    let other = (0..)
        .map(|i| format!("other{i}"))
        .find(|s| hash(s) != hash("ann") && hash(s) as usize % BUCKETS == hash("ann") as usize % BUCKETS)
        .unwrap();
    let mut expected = Vec::new();
    for i in 0..=2 * BLOCK {
        let who = if i % BLOCK < 2 || i % BLOCK == BLOCK - 1 { "ann" } else { &other };
        demand.add(i as u32, who, &[], &[]);
        if who == "ann" {
            expected.push(i);
            assert!(demand.of("ann").eq(expected.iter().copied().rev()));
        }
    }
    assert_eq!(demand.of(&other).count(), demand.len() - expected.len());
    assert_eq!(demand.of("missing").next(), None);
}
