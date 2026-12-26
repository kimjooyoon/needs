use super::{Changed, Document, GapTotals, Gaps, Impact, MAX_GAP_IDS, Missing, Prior, Range, Statement, side_by_side};
use crate::{demand::Outcome, market::MissingIds};
use std::cmp::Reverse;
use std::collections::HashMap;

impl Document {
    fn outcomes(&self, needs: &[usize]) -> Vec<Vec<(usize, Outcome, u64)>> {
        if needs.is_empty() {
            return Vec::new();
        }
        let plan = |need: usize, s: &Statement| {
            let plan = self.market.plan(&self.text, s, |_| true);
            let horizon = plan.as_ref().map_or(u64::MAX, |plan| plan.horizon);
            let outcome = match plan {
                Err(lacking) => Outcome::Lacks(lacking.iter().filter_map(|thing| self.market.find(thing)).collect()),
                Ok(plan) if s.budget.is_some_and(|budget| plan.cost > budget) => Outcome::TooDear(plan.products),
                Ok(plan) => Outcome::Solved(plan.products),
            };
            (need, outcome, horizon)
        };
        let work = |needs: &[usize]| -> Vec<_> {
            let mut walk = self.market.walk();
            let mut last: Option<(u32, MissingIds)> = None;
            let outcome = |need: &usize| {
                let number = self.demand.number(*need);
                if self.retracted[number as usize] != 0 {
                    return None;
                }
                let id = self.demand.list_id(*need);
                if let Some((prior, lacking)) = &last
                    && *prior == id
                {
                    return (!self.demand.lacks(*need, lacking))
                        .then(|| (*need, Outcome::Lacks(lacking.clone()), u64::MAX));
                }
                let (has, wants) = self.demand.need(*need);
                let Some(lacking) = walk.lacking(has, wants) else {
                    return self.show(number, |s, _| plan(*need, s));
                };
                let (_, lacking) = last.insert((id, lacking));
                (!self.demand.lacks(*need, lacking)).then(|| (*need, Outcome::Lacks(lacking.clone()), u64::MAX))
            };
            needs.iter().filter_map(outcome).collect()
        };
        if needs.len() < 64 {
            return vec![work(needs)];
        }
        side_by_side(needs.len(), |share| work(&needs[share]))
    }

    #[cfg(test)]
    pub fn opened(&self) -> (Option<usize>, Vec<usize>, Vec<usize>, [std::time::Duration; 2]) {
        let changed = self.demand.changed();
        let reach = (!changed.is_empty()).then(|| self.market.reach_of(&changed));
        let cost = |product| self.market.cost(product);
        let start = std::time::Instant::now();
        let open = self.demand.open(reach.as_ref(), cost);
        let indexed = start.elapsed();
        let scanned = self.demand.open_by_scan(reach.as_ref(), cost);
        let times = [indexed, start.elapsed() - indexed];
        (reach.and_then(|reach| self.demand.candidate_count(&reach)), open, scanned, times)
    }

    #[cfg(test)]
    pub fn known(&self) -> Vec<(Option<Outcome>, u64)> {
        (0..self.demand.len()).map(|need| (self.demand.known(need), self.plan_cost(need))).collect()
    }

    #[cfg(test)]
    pub fn index_bytes(&self) -> usize {
        self.demand.index_bytes()
    }

    pub(super) fn settle(&mut self, for_diff: bool) -> usize {
        let changed = self.demand.changed();
        let reach = (!changed.is_empty()).then(|| self.market.reach_of(&changed));
        let open = self.demand.open(reach.as_ref(), |product| self.market.cost(product));
        let outcomes = self.outcomes(&open);
        if for_diff {
            self.before = outcomes
                .iter()
                .flatten()
                .map(|&(need, ..)| {
                    let prior = if self.demand.is_unknown(need) {
                        Prior::New
                    } else if self.demand.is_solved(need) {
                        Prior::Met(self.plan_cost(need))
                    } else if self.demand.is_too_dear(need) {
                        Prior::TooDear(self.plan_cost(need))
                    } else {
                        Prior::Unmet(self.demand.lacking(need).len())
                    };
                    (need, prior)
                })
                .collect();
        }
        if outcomes.iter().any(|batch| !batch.is_empty()) || !changed.is_empty() {
            self.demand.settle(outcomes.into_iter().flatten());
            if !changed.is_empty() || !self.extend_totals(&open) {
                self.totals.take();
            }
        }
        open.len() + changed.len()
    }

    fn extend_totals(&mut self, open: &[usize]) -> bool {
        let Some(totals) = self.totals.get_mut() else { return true };
        if open.len() > 64 || open.iter().any(|&i| i < totals.through && !self.demand.is_unknown(i)) {
            return false;
        }
        let active = |i| self.retracted[self.demand.number(i) as usize] == 0;
        let mut budget = MAX_GAP_IDS * 2;
        for i in (totals.through..self.demand.len()).filter(|&i| active(i)) {
            totals.too_dear += usize::from(self.demand.is_too_dear(i));
            let Some(added) = self.demand.new_missing(i, active, &mut budget) else { return false };
            for id in added {
                let at = id as usize;
                if at >= MAX_GAP_IDS {
                    return false;
                }
                if at >= totals.counts.len() {
                    totals.counts.resize(at + 1, 0);
                }
                totals.counts[at] += 1;
            }
        }
        totals.through = self.demand.len();
        true
    }

    fn gap_counts(&self) -> (Vec<(u32, usize)>, usize) {
        if let Some(totals) = self.totals.get() {
            let people = totals
                .counts
                .iter()
                .enumerate()
                .filter_map(|(i, &n)| (n > 0).then_some((i as u32, n as usize)))
                .collect();
            return (people, totals.too_dear);
        }
        let (people, too_dear) = self.demand.people(|i| self.retracted[self.demand.number(i) as usize] == 0);
        let width = people.iter().map(|&(id, _)| id as usize + 1).max().unwrap_or(0);
        if width <= MAX_GAP_IDS {
            let mut counts = vec![0; width];
            for &(id, n) in &people {
                counts[id as usize] = n as u32;
            }
            let _ = self.totals.set(GapTotals { through: self.demand.len(), counts, too_dear });
        }
        (people, too_dear)
    }

    pub fn gaps(&self, shown: usize, each: usize) -> Gaps {
        let active = |need| self.retracted[self.demand.number(need) as usize] == 0;
        let needs = || (0..self.demand.len()).filter(|&i| active(i));
        let (mut most, too_dear_count) = self.gap_counts();
        let missing_count = most.len();
        let rank = |(thing, count): &(u32, usize)| (Reverse(*count), *thing);
        if shown < missing_count {
            most.select_nth_unstable_by_key(shown, rank);
            most.truncate(shown);
        }
        most.sort_unstable_by_key(rank);
        let places = (most.len() > 4)
            .then(|| most.iter().enumerate().map(|(at, (thing, _))| (*thing, at)).collect::<HashMap<_, _>>());
        let place = |thing: u32| match &places {
            None => most.iter().position(|&(id, _)| id == thing),
            Some(index) => index.get(&thing).copied(),
        };
        let mut missing: Vec<Missing> = most
            .iter()
            .map(|(thing, count)| Missing { thing: self.market.name(*thing), people: *count, needs: Vec::new() })
            .collect();
        let name = |need: usize| self.show(self.demand.number(need), |s, _| s.name.to_string()).unwrap_or_default();
        let mut remaining = if each == 0 { 0 } else { missing.len() };
        let mut scan = 0..self.demand.len();
        let narrow = |scan: &mut Range<usize>, missing: &[Missing]| {
            if scan.len() >= 1024
                && let Some(i) = missing.iter().position(|m| m.needs.len() < each)
                && let Some(run) = self.demand.only_run(most[i].0)
            {
                scan.start = scan.start.max(run.start);
                scan.end = run.end;
            }
        };
        if remaining == 1 {
            narrow(&mut scan, &missing);
        }
        while remaining != 0
            && let Some(need) = scan.find(|&i| active(i))
        {
            let mut sample = None;
            let mut lacking = self.demand.lacking(need);
            while let Some(thing) = lacking.next() {
                if let Some(at) = place(thing)
                    && missing[at].needs.len() < each
                {
                    let item = if lacking.len() == 0 {
                        sample.take().unwrap_or_else(|| name(need))
                    } else {
                        sample.get_or_insert_with(|| name(need)).clone()
                    };
                    missing[at].needs.push(item);
                    if missing[at].needs.len() == each {
                        remaining -= 1;
                        if remaining == 1 {
                            narrow(&mut scan, &missing);
                        }
                    }
                }
            }
        }
        let mut too_dear = Vec::new();
        for need in needs().filter(|&i| self.demand.is_too_dear(i)).take(shown.min(too_dear_count)) {
            let cost = self.plan_cost(need);
            if let Some(Some(item)) =
                self.show(self.demand.number(need), |s, _| Some((s.name.to_string(), cost, s.budget?)))
            {
                too_dear.push(item);
            }
        }
        Gaps { missing_count, missing, too_dear_count, too_dear }
    }

    pub(crate) fn impacts(&self) -> impl Iterator<Item = Impact> {
        self.before.iter().filter_map(|&(index, before)| {
            let (mut met, mut too_dear, mut lacks) = ([None; 2], [None; 2], [0; 2]);
            match before {
                Prior::New => {}
                Prior::Met(cost) => met[0] = Some(cost),
                Prior::TooDear(cost) => too_dear[0] = Some(cost),
                Prior::Unmet(count) => lacks[0] = count,
            }
            met[1] = self.demand.is_solved(index).then(|| self.plan_cost(index));
            too_dear[1] = self.demand.is_too_dear(index).then(|| self.plan_cost(index));
            lacks[1] = self.demand.lacking(index).len();
            let is_new = matches!(before, Prior::New);
            if met[0] == met[1] && too_dear[0] == too_dear[1] && lacks[0] == lacks[1] && !is_new {
                return None;
            }
            let number = self.demand.number(index);
            if self.retracted[number as usize] != 0 {
                return None;
            }
            Some(Impact { number, is_new, met, too_dear, lacks })
        })
    }

    pub(crate) fn describe(&self, impact: &Impact) -> Option<Changed> {
        let (need, budget) = self.show(impact.number, |s, _| (s.name.to_string(), s.budget))?;
        Some(Changed { need, budget, met: impact.met, too_dear: impact.too_dear, lacks: impact.lacks })
    }

    pub fn changed(&self) -> Vec<Changed> {
        self.impacts().filter_map(|impact| self.describe(&impact)).collect()
    }

    fn plan_cost(&self, need: usize) -> u64 {
        self.demand
            .buys(need)
            .map(|product| match self.market.cost(product) {
                u64::MAX => self.product(product, |s| s.cost).flatten().unwrap_or(0),
                cost => cost,
            })
            .sum()
    }
}
