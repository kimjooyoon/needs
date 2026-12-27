use std::collections::HashSet;

#[path = "demand_plans.rs"]
mod plans;
#[path = "demand_selection.rs"]
mod selection;
#[cfg(test)]
#[path = "demand_tests.rs"]
mod tests;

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

    pub(crate) fn owner(&self, need: usize) -> u32 {
        self.needs[need].owner()
    }

    pub(crate) fn owner_id(&self, who: &str) -> Option<u32> {
        self.owners.get(who)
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
}
