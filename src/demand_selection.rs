use super::{Change, Demand, HashSet, JUDGED, LACKS, RETRACTED, Reach, UNKNOWN};
#[cfg(test)]
use super::{Link, Posting};

impl Demand {
    pub(super) fn unknown(&self) -> impl Iterator<Item = usize> {
        (0..self.pending.len()).map(|i| self.pending[i] as usize).chain(*self.settled..self.needs.len())
    }

    pub(super) fn candidates(&self, reach: &Reach) -> Option<Vec<usize>> {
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
}
