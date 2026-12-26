use super::{Array, Demand, END, LACKS, Outcome, SINGLE, SOLVED, TOO_DEAR, UNKNOWN};

impl Demand {
    fn numbers(&self, head: u32) -> &[u32] {
        let at = head as usize;
        self.plans.slice(at + 2..at + 2 + self.plans[at + 1] as usize)
    }

    pub(super) fn compact_plans(&mut self) {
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
