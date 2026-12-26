#[cfg(test)]
use super::Statement;
use super::{Market, RETRACTED, Thing};

pub struct Reach {
    before: Vec<bool>,
    from_nothing: bool,
    after: Vec<bool>,
}

impl Reach {
    pub fn affected(&self, end: usize) -> impl Iterator<Item = usize> + '_ {
        (0..end).filter(|&thing| self.after[thing])
    }

    pub fn concerns(&self, mut has: impl Iterator<Item = u32>, mut wants: impl Iterator<Item = u32>) -> bool {
        wants.any(|id| self.after[id as usize]) && (self.from_nothing || has.any(|id| self.before[id as usize]))
    }
}

#[derive(Clone)]
#[cfg_attr(test, derive(Debug, PartialEq))]
pub enum MissingIds {
    Inline { ids: [u32; 3], len: u8 },
    Shared(std::sync::Arc<[u32]>),
}

impl FromIterator<u32> for MissingIds {
    fn from_iter<T: IntoIterator<Item = u32>>(source: T) -> Self {
        let mut iter = source.into_iter();
        let mut ids = [0; 3];
        for (i, slot) in ids.iter_mut().enumerate() {
            let Some(id) = iter.next() else {
                return Self::Inline { ids, len: i as u8 };
            };
            *slot = id;
        }
        match iter.next() {
            None => Self::Inline { ids, len: 3 },
            Some(next) => Self::Shared(ids.into_iter().chain([next]).chain(iter).collect()),
        }
    }
}

impl std::ops::Deref for MissingIds {
    type Target = [u32];

    fn deref(&self) -> &[u32] {
        match self {
            Self::Inline { ids, len } => &ids[..*len as usize],
            Self::Shared(ids) => ids,
        }
    }
}

pub struct Walk<'a> {
    market: &'a Market,
    seen: Vec<bool>,
    found: Vec<u32>,
    things: Vec<u32>,
    processed: usize,
    held: Vec<u32>,
    complete: bool,
    base_complete: bool,
}

impl Walk<'_> {
    pub fn lacking(
        &mut self,
        has: impl Iterator<Item = u32> + Clone,
        wants: impl Iterator<Item = u32>,
    ) -> Option<MissingIds> {
        if !self.base_complete {
            return None;
        }
        if !has.clone().eq(self.held.iter().copied()) {
            for &thing in &self.things[..self.processed] {
                for taker in self.market.takers(thing) {
                    self.found[taker as usize] -= 1;
                }
            }
            for thing in self.things.drain(..) {
                self.seen[thing as usize] = false;
            }
            self.processed = 0;
            self.held.clear();
            for thing in has {
                self.held.push(thing);
                self.get(thing);
            }
            self.complete = self.explore(Vec::new());
        }
        if !self.complete {
            return None;
        }
        let lacking: MissingIds = wants.filter(|thing| !self.seen[*thing as usize]).collect();
        (!lacking.is_empty()).then_some(lacking)
    }

    fn get(&mut self, thing: u32) {
        if !std::mem::replace(&mut self.seen[thing as usize], true) {
            self.things.push(thing);
        }
    }

    fn explore(&mut self, mut ready: Vec<u32>) -> bool {
        let market = self.market;
        loop {
            for number in ready.drain(..) {
                let product = market.products[number as usize];
                if product.cost == RETRACTED {
                    continue;
                }
                if product.people[0] > 0 {
                    return false;
                }
                for link in market.links.slice(market.gives(number)) {
                    self.get(link.thing);
                }
            }
            let Some(&thing) = self.things.get(self.processed) else { return true };
            self.processed += 1;
            for taker in market.takers(thing) {
                let count = &mut self.found[taker as usize];
                *count += 1;
                if *count as usize == market.takes(taker).len() {
                    ready.push(taker);
                }
            }
        }
    }
}

impl Market {
    pub fn walk(&self) -> Walk<'_> {
        let mut walk = Walk {
            market: self,
            seen: vec![false; self.ends.len()],
            found: vec![0; self.products.len()],
            things: Vec::new(),
            processed: 0,
            held: Vec::new(),
            complete: true,
            base_complete: true,
        };
        walk.base_complete = walk.explore((0..self.sources.len()).map(|i| self.sources[i]).collect());
        walk.things = Vec::new();
        walk.processed = 0;
        walk
    }
}

impl Market {
    pub fn reach_of(&self, products: &[u32]) -> Reach {
        let walk = |back: bool| {
            let (mut seen, mut from_nothing) = (vec![false; self.ends.len()], false);
            let (mut products, mut things) = (products.to_vec(), Vec::new());
            loop {
                for product in products.drain(..) {
                    let links = if back { self.takes(product) } else { self.gives(product) };
                    from_nothing |= back && links.is_empty();
                    for link in self.links.slice(links) {
                        if !std::mem::replace(&mut seen[link.thing as usize], true) {
                            things.push(link.thing);
                        }
                    }
                }
                let Some(thing) = things.pop() else { return (seen, from_nothing) };
                let Thing { taken, given, .. } = self.ends[thing as usize];
                products.extend(self.linked(if back { given } else { taken }));
            }
        };
        let (before, from_nothing) = walk(true);
        Reach { before, from_nothing, after: walk(false).0 }
    }
}

#[test]
fn reach_is_reused_only_for_identical_inputs_in_one_market() {
    let mut m = Market::default();
    let add = |market: &mut Market, takes, gives| market.add(0, &Statement { takes, gives, ..Default::default() });
    let root = add(&mut m, vec![], vec!["source"]);
    let gated = add(&mut m, vec!["source", "key"], vec!["access"]);
    add(&mut m, vec!["access"], vec!["report"]);
    add(&mut m, vec!["report"], vec!["access"]);
    let [source, key, access, report, other] = ["source", "key", "access", "report", "other"].map(|s| m.number(s));
    let mut walk = m.walk();
    for (has, wants) in [
        (vec![], vec![source, other]),
        (vec![], vec![access, report]),
        (vec![key], vec![report, other]),
        (vec![key], vec![source, access]),
        (vec![other], vec![report, other]),
        (vec![], vec![report]),
    ] {
        let query = |w: &mut Walk| w.lacking(has.iter().copied(), wants.iter().copied());
        assert_eq!(query(&mut walk), query(&mut m.walk()));
    }
    assert!(walk.things.is_empty());
    m.judge(gated, "alice", (12, false), false);
    let mut walk = m.walk();
    for _ in 0..2 {
        assert_eq!(walk.lacking([key, other].into_iter(), [report].into_iter()), None);
    }
    assert!(!walk.complete);
    assert_eq!(walk.lacking([].into_iter(), [report].into_iter()), Some([report].into_iter().collect()));
    m.judge(gated, "alice", (12, false), true);
    assert_eq!(m.walk().lacking([key].into_iter(), [report, other].into_iter()), Some([other].into_iter().collect()));
    let mut walk = m.walk();
    for n in 0..256 {
        let has = [key, access, report, other, source, key, source, other]
            .into_iter()
            .enumerate()
            .filter_map(|(bit, id)| (n & (1 << bit) != 0).then_some(id));
        let chain = n & 39 != 0;
        let expected = [(key, n & 33 != 0), (access, chain), (report, chain), (other, n & 136 != 0), (source, true)]
            .into_iter()
            .filter_map(|(id, ok)| (!ok).then_some(id))
            .collect::<Vec<_>>();
        assert_eq!(
            walk.lacking(has, [key, access, report, other, source].into_iter()),
            (!expected.is_empty()).then(|| expected.into_iter().collect())
        );
    }
    m.judge(root, "alice", (13, false), false);
    let mut walk = m.walk();
    assert_eq!(walk.lacking([].into_iter(), [other].into_iter()), None);
    assert_eq!(walk.lacking([key].into_iter(), [other].into_iter()), None);
}

#[test]
fn missing_ids_preserve_order_across_storage_boundary() {
    for len in [0, 1, 2, 3, 4, 5, 1024] {
        let expected: Vec<_> = [0, 65536, 0, u32::MAX, 1].into_iter().cycle().take(len).collect();
        let ids: MissingIds = expected.iter().copied().collect();
        assert_eq!(matches!(ids, MissingIds::Inline { .. }), len <= 3);
        let copy = ids.clone();
        if len > 3 {
            assert_eq!(ids.as_ptr(), copy.as_ptr());
        }
        drop(ids);
        assert_eq!(&*copy, expected);
    }
    assert!(
        std::mem::size_of::<crate::demand::Outcome>() <= std::mem::size_of::<Vec<u32>>() + std::mem::size_of::<usize>()
    );
}
