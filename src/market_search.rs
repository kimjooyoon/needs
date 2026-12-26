use super::{Best, Market, NONE};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

impl Market {
    pub(super) fn direct(
        &self,
        goals: &[u32],
        charge: &impl Fn(u32) -> u64,
        fits: &impl Fn(u32) -> bool,
        buyer: Option<u16>,
    ) -> Option<Best> {
        if goals.is_empty() || goals.len() > 2 {
            return None;
        }
        let mut first = [(0, 0, 0); 2];
        let mut bound = u64::MAX;
        for (row, &goal) in first.iter_mut().zip(goals) {
            let t = self.ends[goal as usize];
            if t.first == NONE {
                return None;
            }
            let cost = charge(t.first);
            if cost == u64::MAX {
                return None;
            }
            bound = bound.min(u64::from(t.bound));
            *row = (cost, goal, t.first);
        }
        let chosen = &mut first[..goals.len()];
        if chosen.iter().any(|row| row.0 >= bound) {
            return None;
        }
        if let Some(tag) = buyer
            && chosen.iter().any(|&(cost, _, p)| cost > self.cost(p))
        {
            for p in self.possible_owners(tag) {
                let listed = self.cost(p);
                for row in chosen.iter_mut() {
                    if listed < row.0 && self.links.slice(self.gives(p)).iter().any(|link| link.thing == row.1) {
                        *row = (*row).min((charge(p), row.1, p));
                    }
                }
            }
        }
        chosen.sort_unstable();
        let mut best = Best::new();
        for &(cost, goal, p) in chosen.iter() {
            if !fits(p) {
                return None;
            }
            best.insert(goal, (cost, Some(p)));
        }
        Some(best)
    }

    fn partner(&self, p: u32, input: u32) -> Option<u32> {
        match self.links.slice(self.takes(p)) {
            [_] => Some(NONE),
            [a, b] => Some(if a.thing == input { b.thing } else { a.thing }),
            _ => None,
        }
    }

    fn only_output(&self, p: u32) -> Option<u32> {
        let gives = self.gives(p);
        (gives.len() == 1).then(|| self.links[gives.start].thing)
    }

    pub(super) fn reach(
        &self,
        has: impl Iterator<Item = u32>,
        goals: &[u32],
        charge: impl Fn(u32) -> u64,
        fits: impl Fn(u32) -> bool,
        queued: &mut usize,
    ) -> Best {
        let mut best = Best::new();
        let mut found: HashMap<u32, (usize, u64)> = HashMap::new();
        let mut queue: BinaryHeap<_> = has.map(|thing| Reverse((0, thing, None, NONE))).collect();
        let mut open: HashSet<u32> = goals.iter().copied().collect();
        let no_inventory = queue.is_empty();
        let offer = |queue: &mut BinaryHeap<_>, product: u32, paid: u64, open: &HashSet<u32>| {
            let cost = paid.saturating_add(charge(product));
            let gives = self.links.slice(self.gives(product));
            let entry = |thing| Reverse((cost, thing, Some(product), NONE));
            if !no_inventory || gives.len() <= open.len().max(2) {
                queue.extend(gives.iter().map(|link| entry(link.thing)));
                return;
            }
            let mut earliest = NONE;
            for link in gives {
                let thing = link.thing;
                let t = self.ends[thing as usize];
                if t.taken == NONE
                    && link.next == NONE
                    && self.links[t.given as usize].product == product
                    && !open.contains(&thing)
                {
                    earliest = earliest.min(thing);
                } else {
                    queue.push(entry(thing));
                }
            }
            if earliest != NONE {
                queue.push(entry(earliest));
            }
        };
        let useful = self.behind(goals);
        let is_useful = |product: &u32| useful.as_ref().is_none_or(|useful| useful.contains(product));
        if let Some(useful) = &useful {
            for &source in useful {
                if self.takes(source).is_empty() {
                    offer(&mut queue, source, 0, &open);
                }
            }
        } else {
            for at in 0..self.sources.len() {
                offer(&mut queue, self.sources[at], 0, &open);
            }
        }
        while !open.is_empty()
            && let Some(Reverse((cost, thing, giver, retry))) = queue.pop()
        {
            // It only grows between two takes, so it is longest just before one.
            *queued = (*queued).max(queue.len() + 1);
            if best.contains_key(&thing) {
                continue;
            }
            if let Some(rejected) = giver
                && !fits(rejected)
            {
                if retry != NONE {
                    let partner = self.partner(rejected, retry).unwrap();
                    let extra = if partner == NONE { 0 } else { best[&partner].0 };
                    let paid = best[&retry].0.saturating_add(extra);
                    for p in self.takers(retry).filter(is_useful) {
                        if self.partner(p, retry) == Some(partner) && self.only_output(p) == Some(thing) {
                            let total = paid.saturating_add(charge(p));
                            if (total, p) > (cost, rejected) {
                                queue.push(Reverse((total, thing, Some(p), NONE)));
                            }
                        }
                    }
                }
                continue;
            }
            best.insert(thing, (cost, giver));
            open.remove(&thing);
            if open.is_empty() {
                break;
            }
            let mut group = None;
            let mut first = (u64::MAX, NONE);
            let mut second = first;
            let mut retry = NONE;
            let mut last = (NONE, Some(cost));
            for taker in self.takers(thing).filter(is_useful) {
                if let Some(partner) = self.partner(taker, thing) {
                    if last.0 != partner {
                        last = (
                            partner,
                            if partner == NONE {
                                Some(cost)
                            } else {
                                best.get(&partner).map(|v| cost.saturating_add(v.0))
                            },
                        );
                    }
                    let Some(paid) = last.1 else { continue };
                    if let Some(output) = self.only_output(taker)
                        && *group.get_or_insert((partner, output)) == (partner, output)
                    {
                        if second.1 != NONE {
                            retry = thing;
                        }
                        let pair = (paid.saturating_add(charge(taker)), taker);
                        if pair < first {
                            second = first;
                            first = pair;
                        } else {
                            second = second.min(pair);
                        }
                    } else {
                        offer(&mut queue, taker, paid, &open);
                    }
                    continue;
                }
                let (count, paid) = found.entry(taker).or_default();
                *count += 1;
                *paid = paid.saturating_add(cost);
                if *count == self.takes(taker).len() {
                    offer(&mut queue, taker, *paid, &open);
                }
            }
            if let Some((_, target)) = group {
                queue.push(Reverse((first.0, target, Some(first.1), NONE)));
                if second.1 != NONE {
                    queue.push(Reverse((second.0, target, Some(second.1), retry)));
                }
            }
        }
        best
    }

    fn behind(&self, goals: &[u32]) -> Option<HashSet<u32>> {
        let (mut products, mut things) = (HashSet::new(), HashSet::new());
        let mut left = goals.to_vec();
        while let Some(thing) = left.pop() {
            if !things.insert(thing) {
                continue;
            }
            for product in self.linked(self.ends[thing as usize].given) {
                if products.insert(product) {
                    left.extend(self.links.slice(self.takes(product)).iter().map(|link| link.thing));
                    if !left.is_empty() && products.len() > self.sources.len() {
                        return None;
                    }
                }
            }
        }
        Some(products)
    }

    pub(super) fn order(&self, best: &Best, goals: &[u32]) -> Vec<u32> {
        let giver = |thing: u32| Some((best.get(&thing)?.1?, false));
        let (mut order, mut done) = (Vec::new(), HashSet::new());
        let mut stack: Vec<(u32, bool)> = goals.iter().copied().filter_map(giver).collect();
        while let Some((product, ready)) = stack.pop() {
            if done.contains(&product) {
                continue;
            }
            if ready {
                done.insert(product);
                order.push(product);
            } else {
                stack.push((product, true));
                stack.extend(self.links.slice(self.takes(product)).iter().filter_map(|link| giver(link.thing)));
            }
        }
        order
    }
}
