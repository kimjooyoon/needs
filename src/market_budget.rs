use super::{LOOKS, Market, Statement};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};

const PARTS: u64 = 5040;

struct Offer {
    cost: u64,
    product: u32,
    takes: u128,
    gives: u128,
}

struct Fit {
    offers: Vec<Offer>,
    givers: Vec<Vec<usize>>,
    shares: Vec<u64>,
    widest: u64,
    looks: usize,
    chosen: Vec<usize>,
    tried: Vec<bool>,
    under: u64,
    found: Option<(u64, Vec<u32>)>,
}

fn bits(mut mask: u128) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let bit = (mask != 0).then(|| mask.trailing_zeros() as usize)?;
        mask &= mask - 1;
        Some(bit)
    })
}

impl Fit {
    fn new(offers: Vec<Offer>, things: usize, budget: u64) -> Self {
        let mut givers = vec![Vec::new(); things];
        for (at, offer) in offers.iter().enumerate() {
            bits(offer.gives).for_each(|thing| givers[thing].push(at));
        }
        Fit {
            givers,
            shares: vec![0; things],
            widest: offers.iter().map(|offer| offer.gives.count_ones()).max().unwrap_or(1).into(),
            looks: LOOKS,
            chosen: Vec::new(),
            tried: vec![false; offers.len()],
            under: (budget + 1) * PARTS,
            found: None,
            offers,
        }
    }

    fn look(&mut self) -> bool {
        self.looks = self.looks.saturating_sub(1);
        self.looks > 0
    }

    fn run(&self) -> (Vec<u32>, u128) {
        let (mut order, mut owned, mut left) = (Vec::new(), 0, self.chosen.clone());
        loop {
            let before = left.len();
            left.retain(|&at| {
                let offer = &self.offers[at];
                let waits = offer.takes & !owned != 0;
                if !waits {
                    owned |= offer.gives;
                    order.push(offer.product);
                }
                waits
            });
            if left.len() == before {
                return (order, owned);
            }
        }
    }

    fn share(&mut self, thing: usize, pending: u128) -> u64 {
        let mut share = u64::MAX;
        for i in 0..self.givers[thing].len() {
            let at = self.givers[thing][i];
            let Offer { cost, gives, .. } = self.offers[at];
            if cost / self.widest >= share || !self.look() {
                break;
            }
            if !self.tried[at] {
                share = share.min(cost / u64::from((gives & pending).count_ones()));
            }
        }
        share
    }

    fn step(&mut self, needed: u128, made: u128, cost: u64) {
        let pending = needed & !made;
        let (mut targets, mut least, mut few) = (0u128, cost, u64::MAX);
        for thing in bits(pending) {
            let share = self.share(thing, pending);
            least = least.saturating_add(share);
            if least >= self.under {
                return;
            }
            self.shares[thing] = share;
            let effort = share.saturating_mul(self.givers[thing].len() as u64);
            if effort < few {
                (targets, few) = (1 << thing, effort);
            }
        }
        if pending == 0 {
            let (order, owned) = self.run();
            if order.len() == self.chosen.len() {
                self.under = cost;
                self.found = Some((cost / PARTS, order));
                return;
            }
            targets = needed & !owned;
        }
        let mut next = Vec::new();
        for thing in bits(targets) {
            for i in 0..self.givers[thing].len() {
                let at = self.givers[thing][i];
                let offer = &self.offers[at];
                if cost + offer.cost >= self.under {
                    break;
                }
                let spared: u64 = bits(offer.gives & pending).map(|thing| self.shares[thing]).sum();
                if !self.tried[at] && least + offer.cost - spared < self.under {
                    next.push((least + offer.cost - spared, at));
                }
                if !self.look() {
                    return;
                }
            }
        }
        next.sort_unstable();
        next.dedup();
        for &(least, at) in &next {
            let Offer { cost: more, takes, gives, .. } = self.offers[at];
            if least < self.under && self.looks > 0 {
                self.tried[at] = true;
                self.chosen.push(at);
                self.step(needed | takes, made | gives, cost + more);
                self.chosen.pop();
            }
        }
        next.into_iter().for_each(|(_, at)| self.tried[at] = false);
    }
}

impl Market {
    pub(super) fn fit(
        &self,
        need: &Statement,
        goals: &[u32],
        budget: u64,
        takes: impl Fn(u32) -> bool,
        charge: impl Fn(u32) -> u64,
    ) -> (Option<(u64, Vec<u32>)>, usize) {
        let held: HashSet<_> = need.has.iter().filter_map(|thing| self.find(thing)).collect();
        let mut goals = goals.to_vec();
        goals.sort_unstable();
        goals.dedup();
        let links = |range| self.links.slice(range).iter().map(|link| link.thing);
        let sellers = |thing: u32| {
            let priced = self.linked(self.ends[thing as usize].given).map(|p| (charge(p), p));
            priced.filter(|&(cost, _)| cost <= budget)
        };
        let is_usable = |p| self.fits(p, need) && takes(p);
        let wanted = |p| links(self.gives(p)).filter_map(|thing| goals.binary_search(&thing).ok());
        let share = |&goal: &u32| {
            sellers(goal).fold(u64::MAX, |least, (cost, p)| {
                let share = cost * PARTS / wanted(p).count() as u64;
                if share < least && is_usable(p) { share } else { least }
            })
        };
        let shares: Vec<_> = goals.iter().map(share).collect();
        let least = shares.iter().fold(0, |all: u64, share| all.saturating_add(*share));
        let Some(spare) = (budget * PARTS).checked_sub(least) else { return (None, LOOKS) };
        let mut queue: BinaryHeap<_> = goals.iter().map(|&goal| Reverse((0, goal))).collect();
        let (mut places, mut usable) = (Vec::new(), Vec::new());
        while let Some(Reverse((spent, thing))) = queue.pop() {
            if held.contains(&thing) || places.contains(&thing) {
                continue;
            }
            if places.len() == u128::BITS as usize {
                return (None, 0);
            }
            places.push(thing);
            for (cost, product) in sellers(thing) {
                let spared: u64 = wanted(product).map(|at| shares[at]).sum();
                let extra = (spent + cost * PARTS).saturating_sub(spared);
                if extra <= spare && is_usable(product) {
                    usable.push((cost * PARTS, product));
                    queue.extend(links(self.takes(product)).map(|thing| Reverse((extra, thing))));
                }
            }
        }
        let mask = |things: &mut dyn Iterator<Item = u32>| {
            things
                .filter_map(|thing| places.iter().position(|place| *place == thing))
                .fold(0, |all, at| all | 1u128 << at)
        };
        let offer = |(cost, product)| {
            let (takes, gives) = (mask(&mut links(self.takes(product))), mask(&mut links(self.gives(product))));
            Offer { cost, product, takes, gives }
        };
        let mut offers: Vec<_> = usable.into_iter().map(offer).collect();
        offers.sort_unstable_by_key(|o| (o.takes, o.gives, o.cost, o.product));
        offers.dedup_by_key(|o| (o.takes, o.gives));
        offers.sort_unstable_by_key(|o| (o.cost, o.product));
        let mut fit = Fit::new(offers, places.len(), budget);
        fit.step(mask(&mut goals.iter().copied()), 0, 0);
        (fit.found, fit.looks)
    }
}
