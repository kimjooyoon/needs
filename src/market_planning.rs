#[cfg(test)]
use super::LOOKS;
use super::{Market, NONE, Plan, Statement};
use lines::Text;
use std::collections::{HashMap, HashSet};

impl Market {
    pub fn plan(&self, text: &Text, need: &Statement, takes: impl Fn(u32) -> bool) -> Result<Plan, Vec<String>> {
        self.plan_priced(text, need, takes, |p| self.cost(p), None, |_| false)
    }

    pub(crate) fn plan_priced(
        &self,
        text: &Text,
        need: &Statement,
        takes: impl Fn(u32) -> bool,
        price: impl Fn(u32) -> u64,
        buyer: Option<u16>,
        bound: fn(&str) -> bool,
    ) -> Result<Plan, Vec<String>> {
        let Statement { has, wants, .. } = need;
        let wanted: Vec<&str> = wants.iter().filter(|thing| !has.contains(thing)).copied().collect();
        let made = |thing: &u32| self.ends[*thing as usize].given != NONE;
        let goals: Vec<Option<u32>> = wanted.iter().map(|thing| self.find(thing).filter(made)).collect();
        let known: Vec<u32> = goals.iter().flatten().copied().collect();
        let fits = |product| self.fits(product, need) && takes(product);
        let mut queued = 0;
        let best = self.direct(&known, &price, &fits, buyer).unwrap_or_else(|| {
            self.reach(has.iter().filter_map(|thing| self.find(thing)), &known, &price, fits, &mut queued)
        });
        let lacking = wanted.iter().zip(&goals).filter(|(_, goal)| goal.is_none_or(|goal| !best.contains_key(&goal)));
        let lacking: Vec<String> = lacking.map(|(thing, _)| thing.to_string()).collect();
        if !lacking.is_empty() {
            return Err(lacking);
        }
        let mut horizon = known.iter().map(|goal| best[goal].0).max().unwrap_or(0);
        let mut order = self.order(&best, &known);
        let mut cost = order.iter().copied().map(&price).sum();
        let stable_from = need.budget.is_none_or(|limit| cost <= limit).then_some(cost);
        #[cfg(test)]
        let mut looks = 0;
        if let Some(budget) = need.budget.filter(|budget| cost > *budget) {
            horizon = horizon.max(budget);
            let is_least = known.iter().all(|&goal| {
                let end = self.ends[goal as usize];
                end.first != NONE
                    && self
                        .linked(end.given)
                        .all(|p| self.takes(p).is_empty() && (known.len() == 1 || self.gives(p).len() == 1))
            });
            if !is_least {
                let (mut found, left) = self.fit(need, &known, budget, &takes, &price);
                #[cfg(test)]
                {
                    looks = LOOKS - left;
                    crate::tests::LOOKED[0].fetch_add(looks, std::sync::atomic::Ordering::Relaxed);
                    crate::tests::LOOKED[1].fetch_add(usize::from(left == 0), std::sync::atomic::Ordering::Relaxed);
                }
                if found.is_none() && left == 0 {
                    found = self.shared_plan(need, &known, budget, &takes, &price).or_else(|| {
                        let (mut order, paid): (Vec<_>, Vec<_>) = known.iter().partition(|g| best[g].0 == 0);
                        let (total, plan) = self.shared_plan(need, &paid, budget, &takes, &price)?;
                        order = self.order(&best, &order);
                        order.extend(plan.into_iter().filter(|p| !order.contains(p)).collect::<Vec<_>>());
                        Some((total, order))
                    });
                }
                if found.is_some() || left == 0 {
                    horizon = u64::MAX;
                }
                if let Some((total, plan)) = found {
                    cost = total;
                    order = plan;
                }
            }
        }
        if order.len() > 1
            && order.iter().any(|&p| self.gives(p).len() > 1)
            && !self.bound_inputs(need, &order, bound)?
        {
            let before = order.len();
            self.prune(&mut order, &known);
            self.reuse_selected(text, need, &mut order, &price, bound);
            if order.len() != before {
                horizon = u64::MAX;
                cost = order.iter().copied().map(&price).sum();
            }
        }
        if known.len() > 1 && order.len() > 1 && cost > 0 && need.budget.is_none_or(|limit| cost <= limit) {
            horizon = horizon.max(cost - 1);
            if let Some((total, p)) = self.cheaper_bundle(&known, has, cost, &price, fits) {
                cost = total;
                order.clear();
                order.push(p);
            }
        }
        let second = |line: String| line.split_whitespace().nth(1).map(str::to_string);
        let name = |product: &u32| text.line(self.line(*product)).ok().and_then(second).unwrap_or_default();
        Ok(Plan {
            steps: order.iter().map(name).collect(),
            products: order,
            cost,
            horizon,
            stable_from,
            queued,
            #[cfg(test)]
            looks,
        })
    }

    fn bound_inputs(&self, need: &Statement, order: &[u32], bound: fn(&str) -> bool) -> Result<bool, Vec<String>> {
        let mut guarded = false;
        let mut singletons = HashSet::new();
        let mut start = 0;
        for (i, &p) in order.iter().enumerate() {
            for link in self.links.slice(self.takes(p)) {
                let item = String::from_utf8_lossy(self.letters(link.thing));
                if !bound(&item) {
                    continue;
                }
                guarded = true;
                for &source in &order[start..i] {
                    if let [only] = self.links.slice(self.gives(source)) {
                        singletons.insert(only.thing);
                    }
                }
                start = i;
                if !singletons.contains(&link.thing) && !need.has.contains(&item.as_ref()) {
                    return Err(vec![item.into_owned()]);
                }
            }
        }
        Ok(guarded)
    }

    fn reuse_selected(
        &self,
        text: &Text,
        need: &Statement,
        order: &mut Vec<u32>,
        price: impl Fn(u32) -> u64,
        bound: fn(&str) -> bool,
    ) {
        if order.len() < 2 || !need.unbound() || !order.iter().any(|&p| self.gives(p).len() == 1) {
            return;
        }
        let held: HashSet<_> = need.has.iter().filter_map(|t| self.find(t)).collect();
        let ready = |p, known: &HashSet<u32>| self.links.slice(self.takes(p)).iter().all(|t| known.contains(&t.thing));
        let outputs = |p| self.links.slice(self.gives(p)).iter().map(|t| t.thing);
        let source = |p| self.gives(p).len() > 1 && ready(p, &held);
        let mut next = Vec::new();
        let mut covered = HashSet::new();
        for &p in order.iter().filter(|&&p| source(p)) {
            next.push(p);
            covered.extend(outputs(p));
        }
        if covered.is_empty() {
            return;
        }
        for &p in order.iter().filter(|&&p| !source(p)) {
            if self.gives(p).len() == 1 && outputs(p).all(|t| covered.contains(&t)) && price(p) > 0 && ready(p, &held) {
                continue;
            }
            next.push(p);
        }
        if next.len() == order.len() {
            return;
        }
        let replay = |steps: &[u32]| {
            let mut known = held.clone();
            let mut cost = 0u64;
            for &p in steps {
                if !ready(p, &known) {
                    return None;
                }
                known.extend(outputs(p));
                cost = cost.checked_add(price(p))?;
            }
            Some((known, cost))
        };
        if let Some((before, old)) = replay(order)
            && let Some((after, new)) = replay(&next)
            && new < old
            && after == before
            && order.iter().all(|&p| text.line(self.line(p)).is_ok_and(|line| need.exchangeable(&line, bound)))
        {
            *order = next;
        }
    }

    fn cheaper_bundle(
        &self,
        goals: &[u32],
        has: &[&str],
        limit: u64,
        charge: impl Fn(u32) -> u64,
        fits: impl Fn(u32) -> bool,
    ) -> Option<(u64, u32)> {
        let anchor = goals.iter().map(|&g| self.ends[g as usize]).max_by_key(|t| t.bound)?;
        if u64::from(anchor.bound) >= limit {
            return None;
        }
        let candidates = || {
            self.linked(anchor.given).filter_map(|p| {
                if (has.is_empty() && !self.takes(p).is_empty()) || self.gives(p).len() < 2 {
                    return None;
                }
                let cost = charge(p);
                (cost < limit).then_some((cost, p))
            })
        };
        let mut held = None;
        let mut eligible = |p| {
            let gives = self.links.slice(self.gives(p));
            if !goals.iter().all(|g| gives.iter().any(|link| link.thing == *g)) {
                return false;
            }
            let inputs = self.links.slice(self.takes(p));
            if !inputs.is_empty() {
                let available =
                    held.get_or_insert_with(|| has.iter().filter_map(|name| self.find(name)).collect::<HashSet<_>>());
                if !inputs.iter().all(|link| available.contains(&link.thing)) {
                    return false;
                }
            }
            fits(p)
        };
        let best = candidates().min()?;
        if eligible(best.1) {
            return Some(best);
        }
        candidates().filter(|&(_, p)| p != best.1 && eligible(p)).min()
    }

    fn prune(&self, order: &mut Vec<u32>, goals: &[u32]) {
        let outputs = |p| self.links.slice(self.gives(p)).iter().map(|link| link.thing);
        if order.len() == 2 && goals.len() == 2 && order.iter().all(|&p| self.takes(p).is_empty()) {
            if let Some(&p) = order.iter().find(|&&p| goals.iter().all(|&g| outputs(p).any(|t| t == g))) {
                order[0] = p;
                order.truncate(1);
            }
            return;
        }
        let mut required: HashMap<_, _> = goals.iter().map(|&g| (g, (NONE, true))).collect();
        let inputs = |p| self.links.slice(self.takes(p)).iter().map(|link| link.thing);
        for &p in order.iter() {
            for thing in inputs(p) {
                required.entry(thing).or_insert((NONE, false));
            }
        }
        for &p in order.iter().rev() {
            for thing in outputs(p) {
                if let Some((first, _)) = required.get_mut(&thing) {
                    *first = p;
                }
            }
        }
        order.reverse();
        order.retain(|&p| {
            if !outputs(p).any(|thing| required.get(&thing) == Some(&(p, true))) {
                return false;
            }
            for thing in outputs(p) {
                if let Some((_, needed)) = required.get_mut(&thing) {
                    *needed = false;
                }
            }
            for thing in inputs(p) {
                required.get_mut(&thing).unwrap().1 = true;
            }
            true
        });
        order.reverse();
    }

    fn shared_plan(
        &self,
        need: &Statement,
        goals: &[u32],
        budget: u64,
        takes: impl Fn(u32) -> bool,
        charge: impl Fn(u32) -> u64,
    ) -> Option<(u64, Vec<u32>)> {
        let held: HashSet<_> = need.has.iter().filter_map(|thing| self.find(thing)).collect();
        let sellers = |thing: u32| self.linked(self.ends[thing as usize].given);
        let usable = |p: u32| charge(p) <= budget && self.fits(p, need) && takes(p);
        if let [a, b] = goals
            && [a, b].iter().all(|&&g| sellers(g).all(|p| self.takes(p).is_empty()))
        {
            let mut right = sellers(*b).peekable();
            let mut best = None;
            for p in sellers(*a) {
                while right.next_if(|q| *q > p).is_some() {}
                let Some(&q) = right.peek() else { break };
                if p == q && usable(p) {
                    let pair = (charge(p), p);
                    if best.is_none_or(|old| pair < old) {
                        best = Some(pair);
                    }
                }
            }
            return best.map(|(cost, p)| (cost, vec![p]));
        }
        let inputs =
            |p: u32| self.links.slice(self.takes(p)).iter().map(|link| link.thing).filter(|t| !held.contains(t));
        let mut groups = HashMap::<Option<u32>, HashMap<u32, (u64, u32)>>::new();
        let mut bundles = HashMap::new();
        let mut direct = None;
        for &goal in goals {
            for product in sellers(goal) {
                let mut required = inputs(product);
                let key = required.next();
                if required.next().is_some() {
                    continue;
                }
                let offer = (charge(product), product);
                if key.is_none() && goals.len() == 2 {
                    if goal == goals[0]
                        && self.links.slice(self.gives(product)).iter().any(|x| x.thing == goals[1])
                        && usable(product)
                        && direct.is_none_or(|old| offer < old)
                    {
                        direct = Some(offer);
                    }
                    continue;
                }
                if !usable(product) {
                    continue;
                }
                let group = groups.entry(key).or_default();
                let best = group.entry(goal).or_insert(offer);
                *best = (*best).min(offer);
                if goal == goals[0] {
                    let gives = self.links.slice(self.gives(product));
                    if goals.iter().all(|g| gives.iter().any(|x| x.thing == *g)) {
                        let best = bundles.entry(key).or_insert(offer);
                        *best = (*best).min(offer);
                    }
                }
            }
            if groups.is_empty() {
                break;
            }
        }
        groups
            .into_iter()
            .filter_map(|(key, group)| {
                if group.len() != goals.len() && !goals.iter().all(|goal| group.contains_key(goal)) {
                    return None;
                }
                let mut plan = Vec::new();
                if let Some(input) = key {
                    let (_, source) = sellers(input)
                        .filter(|p| inputs(*p).next().is_none() && usable(*p))
                        .map(|p| (charge(p), p))
                        .min()?;
                    plan.push(source);
                }
                let mut steps: Vec<_> = group.values().map(|&(_, p)| p).collect();
                steps.sort_unstable();
                steps.dedup();
                if let Some(&(price, single)) = bundles.get(&key)
                    && price <= steps.iter().map(|&p| charge(p)).sum::<u64>()
                {
                    steps = vec![single];
                }
                plan.extend(steps);
                let cost = plan.iter().map(|&p| charge(p)).sum::<u64>();
                (cost <= budget).then_some((cost, plan))
            })
            .chain(direct.map(|(price, product)| (price, vec![product])))
            .min()
    }
}
