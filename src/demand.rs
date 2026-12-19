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
    lacks: Array<Lack>,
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
}

const UNKNOWN: u32 = u32::MAX;
const SOLVED: u32 = u32::MAX - 1;
const TOO_DEAR: u32 = u32::MAX - 2;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Lack {
    thing: u32,
    /// Another one that the same need lacks, or [`SOLVED`].
    next: u32,
}

#[derive(Clone)]
pub enum Outcome {
    Solved,
    TooDear,
    Lacks(Vec<u32>),
}

impl Demand {
    pub fn parts(&mut self) -> Vec<&mut dyn Part> {
        vec![&mut self.needs, &mut self.things, &mut self.lacks, &mut self.changed]
    }

    pub fn add(&mut self, number: u32, has: &[u32], wants: &[u32]) {
        let at = self.things.len() as u32;
        self.things.extend(has);
        self.things.extend(wants);
        self.needs.push(Need { number, has: at, wants: at + has.len() as u32, outcome: UNKNOWN });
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

    /// The needs that this can concern.
    pub fn concerned(&self, reach: &Reach) -> Vec<usize> {
        (0..self.needs.len()).filter(|need| self.concerns(*need, reach)).collect()
    }

    /// The needs whose outcome isn't known, or may be another since the last time.
    pub fn open(&self, reach: Option<&Reach>) -> Vec<usize> {
        let is_open = |need: &usize| {
            self.needs[*need].outcome == UNKNOWN || reach.is_some_and(|reach| self.concerns(*need, reach))
        };
        (0..self.needs.len()).filter(is_open).collect()
    }

    /// Keeps what came out for all that were open.
    pub fn settle(&mut self, outcomes: impl IntoIterator<Item = (usize, Outcome)>) {
        for (need, outcome) in outcomes {
            self.needs[need].outcome = match outcome {
                Outcome::Solved => SOLVED,
                Outcome::TooDear => TOO_DEAR,
                Outcome::Lacks(things) => things.into_iter().rev().fold(SOLVED, |next, thing| {
                    self.lacks.push(Lack { thing, next });
                    self.lacks.len() as u32 - 1
                }),
            };
        }
        self.changed = Array::default();
        // What earlier outcomes left is dropped when it is most of the list.
        if self.lacks.len() > 2 * self.needs.len() + self.things.len() {
            let all: Vec<Outcome> = (0..self.needs.len()).map(|need| self.outcome(need)).collect();
            self.lacks = Array::default();
            self.settle(all.into_iter().enumerate());
        }
    }

    /// What came out the last time.
    pub fn outcome(&self, need: usize) -> Outcome {
        match self.needs[need].outcome {
            SOLVED | UNKNOWN => Outcome::Solved,
            TOO_DEAR => Outcome::TooDear,
            _ => Outcome::Lacks(self.lacking(need).collect()),
        }
    }

    /// The things that a need lacks, without those that cost too much.
    pub fn lacking(&self, need: usize) -> impl Iterator<Item = u32> {
        let lack = |at: u32| (at < TOO_DEAR).then(|| self.lacks[at as usize]);
        std::iter::successors(lack(self.needs[need].outcome), move |found| lack(found.next)).map(|found| found.thing)
    }

    pub fn is_too_dear(&self, need: usize) -> bool {
        self.needs[need].outcome == TOO_DEAR
    }
}
