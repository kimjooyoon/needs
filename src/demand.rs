use std::collections::HashSet;

use bytemuck::{Pod, Zeroable};
use lines::{Array, Part, Whole};

use crate::market::Reach;

#[derive(Default)]
pub struct Demand {
    needs: Array<Need>,
    owners: lines::Map<u32>,
    heads: Array<u32>,
    things: Array<u8>,
    plans: Array<u32>,
    changed: Array<Change>,
    wanted: Array<Posting>,
    requests: Array<Link>,
    settled: Whole<usize>,
    pending: Array<u32>,
    stale: Whole<usize>,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Posting {
    first: u32,
    mask: u32,
    next: u32,
    count: u32,
}

impl Posting {
    fn add(&mut self, need: u32, older: &mut Array<Link>) {
        let bit = need - self.first;
        if self.mask == 0 || bit >= u32::BITS {
            if self.mask != 0 {
                older.push(Link { number: self.first, next: self.next });
                if self.mask != 1 {
                    older.push(Link { number: END, next: self.mask });
                }
                self.next = (older.len() - 1) as u32;
            }
            self.first = need;
            self.mask = 1;
        } else {
            self.mask |= 1 << bit;
        }
        self.count += 1;
    }

    fn previous(&mut self, older: &Array<Link>) -> bool {
        if self.next == END {
            return false;
        }
        let at = self.next as usize;
        let link = older[at];
        let (link, mask) = if link.number == END { (older[at - 1], link.next) } else { (link, 1) };
        self.first = link.number;
        self.mask = mask;
        self.next = link.next;
        true
    }
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Change {
    product: u32,
    what: u32,
    who: u32,
}

pub const ADDED: u32 = 0;
pub const RETRACTED: u32 = 1;
pub const JUDGED: u32 = 2;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Need {
    number: u32,
    offset_words: u32,
    owned: u32,
    previous: u32,
    plan: u32,
    owner_and_outcome: u32,
    horizon: u32,
}

const END: u32 = u32::MAX;
const UNKNOWN: u32 = 0;
const SOLVED: u32 = 1;
const TOO_DEAR: u32 = 2;
const LACKS: u32 = 3;
const SINGLE: u32 = 4;

const TAGS: u32 = 8;

impl Need {
    fn owner(self) -> u32 {
        self.owner_and_outcome / TAGS
    }

    fn outcome(self) -> u32 {
        self.owner_and_outcome % TAGS
    }

    fn set_plan(&mut self, tag: u32, plan: u32) {
        debug_assert!(tag < TAGS);
        self.owner_and_outcome = (self.owner() * TAGS) | tag;
        self.plan = plan;
    }

    fn kind(self) -> u32 {
        self.outcome() & !SINGLE
    }
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Link {
    number: u32,
    next: u32,
}

#[cfg_attr(test, derive(Debug, PartialEq))]
pub enum Outcome {
    Solved(Vec<u32>),
    TooDear(Vec<u32>),
    Lacks(crate::market::MissingIds),
}

pub(crate) fn hash(who: &str) -> u32 {
    who.bytes().fold(0x811c_9dc5, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193))
}

impl Demand {
    pub fn parts(&mut self) -> Vec<&mut dyn Part> {
        let mut parts: Vec<&mut dyn Part> = vec![
            &mut self.needs,
            &mut self.heads,
            &mut self.things,
            &mut self.plans,
            &mut self.changed,
            &mut self.wanted,
            &mut self.requests,
            &mut self.settled,
            &mut self.pending,
            &mut self.stale,
        ];
        parts.extend(self.owners.parts());
        parts
    }

    pub fn add(&mut self, number: u32, by: &str, has: &[u32], wants: &[u32]) {
        let need = self.needs.len();
        let offset_words = if need > 0 && self.same_list(need - 1, has, wants) {
            self.needs[need - 1].offset_words
        } else {
            let at = (self.things.len() / 2) as u32;
            let width = match has.iter().chain(wants).copied().max().unwrap_or(0) {
                0..=255 => 1,
                256..=65535 => 2,
                _ => 4,
            };
            if ((has.len() + wants.len()) * width).is_multiple_of(2) {
                self.things.push(0);
            }
            self.things.push(width as u8);
            for id in has.iter().chain(wants) {
                self.things.extend(&id.to_le_bytes()[..width]);
            }
            for &thing in wants {
                let index = thing as usize;
                while self.wanted.len() <= index {
                    self.wanted.push(Posting { first: 0, mask: 0, next: END, count: 0 });
                }
                self.wanted[index].add(need as u32, &mut self.requests);
            }
            at
        };
        let by = self.owners.get(by).unwrap_or_else(|| {
            let id = self.heads.len() as u32;
            self.owners.insert(by.into(), id);
            self.heads.push(END);
            id
        });
        let previous = std::mem::replace(&mut self.heads[by as usize], need as u32);
        self.needs.push(Need {
            owner_and_outcome: by.checked_mul(TAGS).expect("owner limit"),
            number,
            offset_words,
            owned: has.len() as u32,
            previous,
            plan: END,
            horizon: u32::MAX,
        });
    }

    fn chain(&self, head: u32) -> impl Iterator<Item = usize> {
        std::iter::successors((head != END).then_some(head as usize), |&i| {
            let prev = self.needs[i].previous;
            (prev != END).then_some(prev as usize)
        })
    }

    pub fn of(&self, who: &str) -> impl Iterator<Item = usize> {
        self.chain(self.owners.get(who).map_or(END, |id| self.heads[id as usize]))
    }

    pub fn new_missing(&self, need: usize, active: impl Fn(usize) -> bool, budget: &mut usize) -> Option<HashSet<u32>> {
        *budget = budget.checked_sub(self.lacking(need).len())?;
        let mut added: HashSet<_> = self.lacking(need).collect();
        for older in self.chain(self.needs[need].previous) {
            if added.is_empty() {
                break;
            }
            *budget = budget.checked_sub(1)?;
            if active(older) {
                *budget = budget.checked_sub(self.lacking(older).len())?;
                for item in self.lacking(older) {
                    added.remove(&item);
                }
            }
        }
        Some(added)
    }

    pub fn people(&self, active: impl Fn(usize) -> bool) -> (Vec<(u32, usize)>, usize) {
        let mut too_dear = 0;
        let mut common = vec![(END, 0u32); self.wanted.len().min(4096)];
        let mut counts = std::collections::HashMap::new();
        let mut owners = (0..self.heads.len()).peekable();
        while let Some(owner) = owners.next() {
            let mut previous = None;
            for need in self.chain(self.heads[owner]).filter(|&i| active(i)) {
                let entry = self.needs[need];
                too_dear += usize::from(entry.kind() == TOO_DEAR);
                if entry.kind() != LACKS || previous == Some((entry.outcome(), entry.plan)) {
                    continue;
                }
                previous = Some((entry.outcome(), entry.plan));
                let mut copies = 1;
                if entry.previous == END && need == self.heads[owner] as usize {
                    while let Some(&next) = owners.peek() {
                        let index = self.heads[next] as usize;
                        let other = self.needs[index];
                        if other.previous != END || other.outcome() != entry.outcome() || other.plan != entry.plan {
                            break;
                        }
                        copies += u32::from(active(index));
                        owners.next();
                    }
                }
                for thing in self.lacking(need) {
                    let (last, count) =
                        common.get_mut(thing as usize).unwrap_or_else(|| counts.entry(thing).or_insert((END, 0)));
                    if *last != owner as u32 {
                        *last = owner as u32;
                        *count += copies;
                    }
                }
            }
        }
        let people = common
            .into_iter()
            .enumerate()
            .filter_map(|(id, (_, n))| (n > 0).then_some((id as u32, n as usize)))
            .chain(counts.into_iter().map(|(id, (_, n))| (id, n as usize)))
            .collect();
        (people, too_dear)
    }

    pub fn is_solved(&self, need: usize) -> bool {
        self.needs[need].kind() == SOLVED
    }

    pub fn change(&mut self, product: u32, what: u32, who: &str) {
        let who = if what == JUDGED { self.owners.get(who).unwrap_or(END) } else { END };
        self.changed.push(Change { product, what, who });
    }

    pub fn changed(&self) -> Vec<u32> {
        (0..self.changed.len()).map(|at| self.changed[at].product).collect()
    }

    pub fn len(&self) -> usize {
        self.needs.len()
    }

    pub fn number(&self, need: usize) -> u32 {
        self.needs[need].number
    }

    pub fn list_id(&self, need: usize) -> u32 {
        self.needs[need].offset_words
    }

    pub(super) fn only_run(&self, thing: u32) -> Option<std::ops::Range<usize>> {
        let index = thing as usize;
        if index >= self.wanted.len() {
            return None;
        }
        let posting = self.wanted[index];
        let first = posting.first as usize;
        (posting.mask == 1 && posting.next == END).then(|| first..self.run_end(first))
    }

    fn run_end(&self, need: usize) -> usize {
        let start = self.needs[need].offset_words;
        if need + 1 == self.len() || self.needs[need + 1].offset_words != start {
            need + 1
        } else {
            self.needs.partition_point(|n| n.offset_words <= start)
        }
    }

    fn same_list(&self, need: usize, has: &[u32], wants: &[u32]) -> bool {
        let (owned, requested) = self.need(need);
        owned.eq(has.iter().copied()) && requested.eq(wants.iter().copied())
    }

    pub fn need(&self, need: usize) -> (impl Iterator<Item = u32> + Clone + '_, impl Iterator<Item = u32> + '_) {
        fn ids(bytes: &[u8], width: usize) -> impl Iterator<Item = u32> + Clone + '_ {
            bytes.chunks_exact(width).map(|id| match id {
                [a] => u32::from(*a),
                [a, b] => u32::from(u16::from_le_bytes([*a, *b])),
                _ => u32::from_le_bytes(id.try_into().unwrap()),
            })
        }
        let Need { offset_words, owned, .. } = self.needs[need];
        let next = self.run_end(need);
        let end = if next < self.len() { self.needs[next].offset_words as usize * 2 } else { self.things.len() };
        let row = self.things.slice(offset_words as usize * 2..end);
        let row = row.strip_prefix(&[0]).unwrap_or(row);
        let width = row[0] as usize;
        let (has, wants) = row[1..].split_at(owned as usize * width);
        (ids(has, width), ids(wants, width))
    }

    fn unknown(&self) -> impl Iterator<Item = usize> {
        (0..self.pending.len()).map(|i| self.pending[i] as usize).chain(*self.settled..self.needs.len())
    }

    fn candidates(&self, reach: &Reach) -> Option<Vec<usize>> {
        let limit = self.needs.len() / 16;
        if self.pending.len() + (self.needs.len() - *self.settled) >= limit || self.wanted.len() > self.needs.len() {
            return None;
        }
        let mut found: Vec<_> = self.unknown().collect();
        for thing in reach.affected(self.wanted.len()) {
            let mut link = self.wanted[thing];
            if found.len() + link.count as usize >= limit {
                return None;
            }
            loop {
                while link.mask != 0 {
                    let start = (link.first + link.mask.trailing_zeros()) as usize;
                    let run = start..self.run_end(start);
                    if found.len() + run.len() >= limit {
                        return None;
                    }
                    found.extend(run);
                    link.mask &= link.mask - 1;
                }
                if !link.previous(&self.requests) {
                    break;
                }
            }
        }
        found.sort_unstable();
        found.dedup();
        Some(found)
    }

    pub fn open(&self, reach: Option<&Reach>, cost: impl Fn(u32) -> u64) -> Vec<usize> {
        self.open_among(reach, cost, |reach| self.candidates(reach))
    }

    #[cfg(test)]
    pub fn open_by_scan(&self, reach: Option<&Reach>, cost: impl Fn(u32) -> u64) -> Vec<usize> {
        self.open_among(reach, cost, |_| None)
    }

    #[cfg(test)]
    pub fn candidate_count(&self, reach: &Reach) -> Option<usize> {
        self.candidates(reach).map(|found| found.len())
    }

    #[cfg(test)]
    pub fn index_bytes(&self) -> usize {
        self.wanted.len() * size_of::<Posting>() + self.requests.len() * size_of::<Link>()
    }

    fn open_among(
        &self,
        reach: Option<&Reach>,
        cost: impl Fn(u32) -> u64,
        candidates: impl Fn(&Reach) -> Option<Vec<usize>>,
    ) -> Vec<usize> {
        let Some(reach) = reach else { return self.unknown().collect() };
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
                && (judges.contains(&entry.owner())
                    || (entry.kind() == LACKS && (cheapest.is_some() || !removed.is_empty()))
                    || cheapest.is_some_and(|cost| entry.horizon == u32::MAX || cost <= entry.horizon.into())
                    || (!removed.is_empty()
                        && (entry.horizon == u32::MAX || self.buys(need).any(|product| removed.contains(&product)))))
        };
        if let Some(mut candidates) = candidates(reach) {
            candidates.retain(is_open);
            return candidates;
        }
        (0..self.needs.len()).filter(is_open).collect()
    }

    fn numbers(&self, head: u32) -> &[u32] {
        let at = head as usize;
        self.plans.slice(at + 2..at + 2 + self.plans[at + 1] as usize)
    }

    fn compact_plans(&mut self) {
        let mut old = std::mem::take(&mut self.plans);
        for i in 0..self.needs.len() {
            let entry = self.needs[i];
            if entry.outcome() & SINGLE != 0 || entry.plan == END {
                continue;
            }
            let at = entry.plan as usize;
            if old[at] != 0 {
                let next = self.plans.len() as u32;
                self.plans.extend(old.slice(at..at + 2 + old[at + 1] as usize));
                old[at] = 0;
                old[at + 1] = next;
            }
            self.needs[i].plan = old[at + 1];
        }
        *self.stale = 0;
    }

    fn keep(&mut self, need: usize, outcome: Outcome) {
        let (kind, numbers): (u32, &[u32]) = match &outcome {
            Outcome::Solved(products) => (SOLVED, products),
            Outcome::TooDear(products) => (TOO_DEAR, products),
            Outcome::Lacks(things) => (LACKS, things),
        };
        let (tag, plan) = match numbers {
            [] => (kind, END),
            [one] => (kind | SINGLE, *one),
            many => {
                let prior = need.checked_sub(1).map(|i| self.needs[i]);
                let head = if let Some(p) = prior
                    && p.outcome() & SINGLE == 0
                    && p.plan != END
                    && self.numbers(p.plan) == many
                {
                    self.plans[p.plan as usize] += 1;
                    p.plan
                } else {
                    let head = u32::try_from(self.plans.len()).expect("plan limit");
                    assert_ne!(head, END);
                    self.plans.extend(&[1, many.len() as u32]);
                    self.plans.extend(many);
                    head
                };
                (kind, head)
            }
        };
        self.needs[need].set_plan(tag, plan);
    }

    pub fn settle(&mut self, outcomes: impl IntoIterator<Item = (usize, Outcome, u64)>) {
        for (need, outcome, horizon) in outcomes {
            let old = self.needs[need];
            if old.outcome() & SINGLE == 0 && old.plan != END {
                let at = old.plan as usize;
                self.plans[at] -= 1;
                if self.plans[at] == 0 {
                    *self.stale += 2 + self.plans[at + 1] as usize;
                }
            }
            self.keep(need, outcome);
            self.needs[need].horizon = horizon.min(u32::MAX.into()) as u32;
        }
        let mut left = Array::default();
        for need in self.unknown() {
            if self.needs[need].kind() == UNKNOWN {
                left.push(need as u32);
            }
        }
        self.pending = left;
        *self.settled = self.needs.len();
        self.changed = Array::default();
        if *self.stale > self.plans.len() - *self.stale + self.needs.len() {
            self.compact_plans();
        }
    }

    fn items(&self, need: usize, missing: bool) -> impl ExactSizeIterator<Item = u32> {
        let entry = &self.needs[need];
        let items = if (entry.kind() == LACKS) != missing || entry.plan == END {
            &[][..]
        } else if entry.outcome() & SINGLE != 0 {
            std::slice::from_ref(&entry.plan)
        } else {
            self.numbers(entry.plan)
        };
        items.iter().copied()
    }

    pub fn buys(&self, need: usize) -> impl Iterator<Item = u32> {
        self.items(need, false)
    }

    pub fn is_unknown(&self, need: usize) -> bool {
        self.needs[need].kind() == UNKNOWN
    }

    #[cfg(test)]
    pub fn known(&self, need: usize) -> Option<Outcome> {
        match self.needs[need].kind() {
            UNKNOWN => None,
            SOLVED => Some(Outcome::Solved(self.buys(need).collect())),
            TOO_DEAR => Some(Outcome::TooDear(self.buys(need).collect())),
            _ => Some(Outcome::Lacks(self.lacking(need).collect())),
        }
    }

    pub fn lacking(&self, need: usize) -> impl ExactSizeIterator<Item = u32> {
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
    d.settle([(11, Outcome::Lacks([other].into_iter().collect()), 0), (512, Outcome::TooDear(vec![0]), 0)]);
    assert!(d.open(None, |_| 0).is_empty());
    assert!(d.lacks(11, &[other]) && d.is_too_dear(512));
    d.change(0, JUDGED, "ann");
    assert_eq!(d.open(Some(&reach), |_| 0), [2, 7, 23]);
    for _ in 0..6 {
        d.settle((0..511).map(|i| (i, Outcome::Solved(vec![1, 2, 3]), 3)));
        assert!(d.buys(10).eq([1, 2, 3]));
        assert!(d.buys(512).eq([0]));
    }
    assert!(d.plans.len() < 4 * 511 * 3);
}

#[test]
fn owner_chains_match_reverse_scans_across_block_edges() {
    const BLOCK: usize = 4096;
    let mut demand = Demand::default();
    assert_eq!(demand.of("ann").next(), None);
    let other = "bob";
    let mut expected = Vec::new();
    for i in 0..=2 * BLOCK {
        let who = if i % BLOCK < 2 || i % BLOCK == BLOCK - 1 { "ann" } else { other };
        demand.add(i as u32, who, &[], &[]);
        if who == "ann" {
            expected.push(i);
            assert!(demand.of("ann").eq(expected.iter().copied().rev()));
        }
    }
    assert_eq!(demand.of(other).count(), demand.len() - expected.len());
    assert_eq!(demand.of("missing").next(), None);
}

#[test]
fn shared_lists_keep_exact_ranges_and_distinct_owners() {
    use crate::{Statement, market::Market};
    let mut market = Market::default();
    market.add(0, &Statement { gives: vec!["x", "y"], ..Default::default() });
    for i in 2..258 {
        assert_eq!(market.number(&format!("g{i}")), i);
    }
    let reach = market.reach_of(&[0]);
    let mut d = Demand::default();
    let wide: Vec<u32> = (2..258).collect();
    for i in 0..8192 {
        d.add(i, "pool", &[], &wide);
    }
    assert_eq!((d.things.len(), d.requests.len()), (514, 0));
    assert_eq!(d.wanted[2].mask, 1);
    assert!(d.same_list(4096, &[], &wide));
    for i in 0..5 {
        d.add(8200 + i, if i % 2 == 0 { "ann" } else { "bob" }, &[2], &[0, 1]);
    }
    d.add(8300, "ann", &[2, 0], &[1]);
    d.add(8301, "bob", &[], &[]);
    d.add(8302, "bob", &[], &[1, 0]);
    assert!(d.need(8191).1.eq(wide));
    assert!(d.same_list(8195, &[2][..], &[0, 1][..]));
    assert!(d.same_list(8197, &[2, 0][..], &[1][..]));
    assert!(d.same_list(8198, &[][..], &[][..]));
    assert!(d.need(8199).1.eq([1, 0]));
    d.settle((0..8200).map(|i| (i, Outcome::Solved(vec![i as u32]), 3)));
    assert_eq!(d.candidates(&reach).unwrap(), [8192, 8193, 8194, 8195, 8196, 8197, 8199]);
    d.change(0, JUDGED, "ann");
    assert_eq!(d.open(Some(&reach), |_| 0), [8192, 8194, 8196, 8197]);
    for i in 0..1000 {
        d.add(8400 + i, "bob", &[], &[1, 0]);
    }
    assert!(d.candidates(&reach).is_none());
}

#[test]
fn posting_windows_expand_only_matching_runs() {
    use crate::{Statement, market::Market};
    let mut m = Market::default();
    m.add(0, &Statement { gives: vec!["rare"], ..Default::default() });
    let common = m.number("common");
    let reach = m.reach_of(&[0]);
    let mut d = Demand::default();
    let hits = [1, 2, 3, 31, 32, 33, 34, 35, 64, 65, 97, 4095, 4096, 4126, 4127, 8191];
    for i in 0..8192 {
        let has = if matches!(i, 2 | 33 | 34 | 4096) { &[][..] } else { &[common][..] };
        let wants = if hits.contains(&i) { &[common, 0][..] } else { &[common][..] };
        d.add(i as u32, "agent", has, wants);
    }
    d.settle((0..d.len()).map(|i| (i, Outcome::Solved(vec![0]), 3)));
    assert_eq!(d.candidates(&reach).unwrap(), hits);
    d.change(0, ADDED, "seller");
    assert_eq!(d.open(Some(&reach), |_| 2), hits);
    let mut wide = Demand::default();
    for i in 0..4096 {
        wide.add(i, "agent", &[i], &[0, 1, 2, 3]);
    }
    assert_eq!(wide.requests.len(), (4096 / 32 - 1) * 4 * 2);
}

#[test]
fn demand_ids_round_trip_width_changes_and_splits() {
    let mut d = Demand::default();
    let mut rows = Vec::new();
    for (max, width) in [(255, 1), (256, 2), (65535, 2), (65536, 4), (0, 1), (u32::MAX, 4)] {
        for len in 1..=9 {
            let mut ids = vec![0; len];
            ids[0] = max;
            for split in 1..=len {
                let (has, wants) = ids.split_at(split);
                let start = d.things.len();
                d.add(d.len() as u32, "ann", has, wants);
                assert_eq!(d.things.len() - start, (1 + width * len).next_multiple_of(2));
                let stored = d.things.len();
                d.add(d.len() as u32, "bob", has, wants);
                assert_eq!(d.things.len(), stored);
                rows.push((has.to_vec(), wants.to_vec()));
            }
        }
    }
    d.add(d.len() as u32, "ann", &[], &[65536, 65535, 256, 255, 0]);
    d.add(d.len() as u32, "bob", &[], &[]);
    for (i, (has, wants)) in rows.iter().enumerate() {
        for at in [2 * i, 2 * i + 1] {
            let (a, b) = d.need(at);
            assert!(a.eq(has.iter().copied()));
            assert!(b.eq(wants.iter().copied()));
        }
    }
    assert!(d.need(d.len() - 2).1.eq([65536, 65535, 256, 255, 0]));
    assert!(d.same_list(d.len() - 1, &[], &[]));
}

#[test]
fn demand_counts_cross_the_dense_index_boundary() {
    let mut d = Demand::default();
    d.add(0, "costarring", &[], &[4095, 4096, 4096, 10000]);
    d.add(1, "liquid", &[], &[10000, 4095]);
    d.add(2, "costarring", &[], &[4095, 4096]);
    d.settle([
        (0, Outcome::Lacks([4095, 4096, 4096, 10000].into_iter().collect()), 0),
        (1, Outcome::Lacks([10000, 4095].into_iter().collect()), 0),
        (2, Outcome::Lacks([4095, 4096].into_iter().collect()), 0),
    ]);
    assert!(d.of("costarring").eq([2, 0]));
    assert!(d.of("liquid").eq([1]));
    let mut all = d.people(|_| true).0;
    all.sort_unstable();
    assert_eq!(all, [(4095, 2), (4096, 1), (10000, 2)]);
    let mut kept = d.people(|i| i != 0).0;
    kept.sort_unstable();
    assert_eq!(kept, [(4095, 2), (4096, 1), (10000, 1)]);
}

#[test]
fn owner_survives_plan_changes() {
    for id in [0, 1, 65536, u32::MAX / TAGS] {
        let mut n = Need { owner_and_outcome: id * TAGS, previous: END, ..Need::zeroed() };
        for tag in (0..TAGS).rev() {
            n.set_plan(tag, 42);
            assert_eq!((n.owner(), n.outcome(), n.previous, n.plan), (id, tag, END, 42));
        }
    }
    let mut d = Demand::default();
    for i in 0..6 {
        d.add(i, if i % 2 == 0 { "costarring" } else { "liquid" }, &[], &[1, 2]);
    }
    for _ in 0..5 {
        d.settle((0..6).map(|i| (i, Outcome::Lacks([1, 2].into_iter().collect()), 0)));
        d.settle((0..6).map(|i| (i, Outcome::Solved(vec![3]), 0)));
        assert!(d.of("liquid").eq([5, 3, 1]));
        assert!(d.of("costarring").eq([4, 2, 0]));
        for i in 0..6 {
            assert_eq!(d.needs[i].owner(), i as u32 % 2);
            assert!(d.buys(i).eq([3]));
        }
    }
}

#[test]
fn shared_plans_survive_partial_replacement_and_compaction() {
    let mut d = Demand::default();
    for i in 0..512 {
        d.add(i, if i % 2 == 0 { "a" } else { "b" }, &[], &[0, 1]);
    }
    d.settle((0..512).map(|i| (i, Outcome::Lacks([0, 1].into_iter().collect()), 0)));
    assert_eq!(d.plans.len(), 4);
    assert_eq!(d.people(|_| true).0, [(0, 2), (1, 2)]);
    d.settle([
        (0, Outcome::Lacks([0].into_iter().collect()), 0),
        (1, Outcome::Solved(vec![]), 1),
        (2, Outcome::TooDear(vec![1, 0]), 2),
        (3, Outcome::Solved(vec![1, 0]), 3),
    ]);
    assert_eq!(d.people(|i| i < 4).0, [(0, 1)]);
    assert_eq!(d.needs[2].plan, d.needs[3].plan);
    for i in 0..32 {
        d.settle([(4, Outcome::Lacks([i; 64].into_iter().collect()), 0)]);
        assert!(d.lacks(5, &[0, 1]));
        assert!(d.lacks(4, &[i; 64]));
        assert!(d.buys(1).next().is_none());
        assert!(d.is_too_dear(2) && d.is_solved(3));
        assert!(d.buys(2).eq([1, 0]) && d.buys(3).eq([1, 0]));
    }
    d.compact_plans();
    assert_eq!(d.plans.len(), 74);
    assert_eq!(d.plans[d.needs[5].plan as usize], 507);
    assert_eq!(d.plans[d.needs[3].plan as usize], 2);
}

#[test]
fn only_one_run_can_limit_gap_samples() {
    let mut d = Demand::default();
    for i in 0..2048 {
        let wants: &[u32] = if i == 0 {
            &[1, 2][..]
        } else if i == 3 {
            &[2]
        } else if i >= 2044 {
            &[1, 3]
        } else {
            &[0]
        };
        d.add(i, "a", &[], wants);
    }
    assert_eq!(d.only_run(0), None);
    assert_eq!(d.only_run(1), None);
    assert_eq!(d.only_run(2), None);
    assert_eq!(d.only_run(3), Some(2044..2048));
    assert_eq!(d.only_run(4), None);
}
