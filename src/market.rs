//! The one search that answers every question about a document.
//!
//! A product turns the things that it takes into the things that it gives. From
//! what a need has, the search finds the cheapest way to every thing that products
//! can make, alone or one after another (Knuth's version of Dijkstra's algorithm).
//! It stops at what the need wants, and costs nothing for the rest of the market.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

use crate::lang::{Document, Statement};

/// The products of a document that aren't retracted, ready to search.
pub struct Market<'a> {
    document: &'a Document,
    products: Vec<Product<'a>>,
    things: HashMap<&'a str, usize>,
    /// For each thing, the products that take it.
    takers: Vec<Vec<usize>>,
    /// The products that take nothing.
    sources: Vec<usize>,
    search: RefCell<Search>,
}

struct Product<'a> {
    name: &'a str,
    cost: u64,
    /// Without repetitions.
    takes: Vec<usize>,
    gives: Vec<usize>,
}

/// What one search has found. The next one clears only what this one touched.
#[derive(Default)]
struct Search {
    /// The cheapest way to each thing: its cost, and the product that gives it, if any has to.
    best: Vec<Option<(u64, Option<usize>)>>,
    /// For each product, how many of the things that it takes were found, and what they cost.
    found: Vec<(usize, u64)>,
    reached: Vec<usize>,
    queue: BinaryHeap<Reverse<(u64, usize, Option<usize>)>>,
}

#[derive(Debug, PartialEq)]
pub struct Plan {
    /// The products to use, in order.
    pub steps: Vec<String>,
    pub cost: u64,
}

impl<'a> Market<'a> {
    pub fn new(document: &'a Document) -> Self {
        let mut things = HashMap::new();
        let mut number = |names: &'a [String]| {
            let mut numbers = Vec::with_capacity(names.len());
            for name in names {
                let next = things.len();
                let thing = *things.entry(name.as_str()).or_insert(next);
                if !numbers.contains(&thing) {
                    numbers.push(thing);
                }
            }
            numbers
        };
        let live = document.statements.iter().filter(|s| s.kind == "product" && !s.retracted);
        let products: Vec<Product> = live
            .map(|s| Product {
                name: &s.name,
                cost: s.cost.unwrap_or(0),
                takes: number(&s.takes),
                gives: number(&s.gives),
            })
            .collect();
        let mut takers = vec![Vec::new(); things.len()];
        for (at, product) in products.iter().enumerate() {
            product.takes.iter().for_each(|thing| takers[*thing].push(at));
        }
        let sources = (0..products.len()).filter(|at| products[*at].takes.is_empty()).collect();
        let search =
            Search { best: vec![None; things.len()], found: vec![(0, 0); products.len()], ..Search::default() };
        Market { document, products, things, takers, sources, search: RefCell::new(search) }
    }

    /// The products that get someone who has `has` to all of `wants`, or else the
    /// things that nobody makes. A product that several steps build on is paid
    /// once, so the plan costs at most what the search added up, and may not be
    /// the cheapest of all.
    pub fn plan(&self, has: &[String], wants: &[String]) -> Result<Plan, Vec<String>> {
        let number = |name: &String| self.things.get(name.as_str()).copied();
        let wanted: Vec<&String> = wants.iter().filter(|thing| !has.contains(thing)).collect();
        let goals: Vec<usize> = wanted.iter().filter_map(|thing| number(thing)).collect();
        let search = &mut *self.search.borrow_mut();
        self.reach(search, has.iter().filter_map(number), &goals);
        let lacking = |thing: &&&String| number(thing).is_none_or(|thing| search.best[thing].is_none());
        let lacking: Vec<String> = wanted.iter().filter(lacking).map(|thing| thing.to_string()).collect();
        if lacking.is_empty() { Ok(self.collect(search, &goals)) } else { Err(lacking) }
    }

    /// Finds the cheapest way to each of `goals`, for someone who has these things.
    fn reach(&self, search: &mut Search, has: impl Iterator<Item = usize>, goals: &[usize]) {
        for thing in search.reached.drain(..) {
            search.best[thing] = None;
            self.takers[thing].iter().for_each(|taker| search.found[*taker] = (0, 0));
        }
        search.queue.clear();
        search.queue.extend(has.map(|thing| Reverse((0, thing, None))));
        let offer = |queue: &mut BinaryHeap<_>, product: usize, paid: u64| {
            let Product { cost, gives, .. } = &self.products[product];
            queue.extend(gives.iter().map(|thing| Reverse((paid.saturating_add(*cost), *thing, Some(product)))));
        };
        self.sources.iter().for_each(|product| offer(&mut search.queue, *product, 0));
        let mut open = goals.iter().enumerate().filter(|(i, goal)| !goals[..*i].contains(goal)).count();
        while open > 0
            && let Some(Reverse((cost, thing, giver))) = search.queue.pop()
        {
            if search.best[thing].is_some() {
                continue;
            }
            search.best[thing] = Some((cost, giver));
            search.reached.push(thing);
            open -= usize::from(goals.contains(&thing));
            for taker in &self.takers[thing] {
                let (count, paid) = &mut search.found[*taker];
                *count += 1;
                *paid = paid.saturating_add(cost);
                if *count == self.products[*taker].takes.len() {
                    offer(&mut search.queue, *taker, *paid);
                }
            }
        }
    }

    /// The products behind `goals`, each after those that it builds on.
    fn collect(&self, search: &Search, goals: &[usize]) -> Plan {
        let givers = |things: &[usize]| things.iter().filter_map(|t| search.best[*t]?.1).collect::<Vec<_>>();
        let (mut order, mut done) = (Vec::new(), HashSet::new());
        let mut stack: Vec<(usize, bool)> = givers(goals).into_iter().map(|product| (product, false)).collect();
        while let Some((product, ready)) = stack.pop() {
            if done.contains(&product) {
                continue;
            }
            if ready {
                done.insert(product);
                order.push(product);
            } else {
                stack.push((product, true));
                stack.extend(givers(&self.products[product].takes).into_iter().map(|giver| (giver, false)));
            }
        }
        let cost = order.iter().map(|at: &usize| self.products[*at].cost).sum();
        Plan { steps: order.iter().map(|at| self.products[*at].name.to_string()).collect(), cost }
    }

    /// The needs that aren't retracted.
    pub fn needs(&self) -> impl Iterator<Item = &'a Statement> {
        self.document.statements.iter().filter(|s| s.kind == "need" && !s.retracted)
    }

    /// The needs whose plan has this product.
    pub fn uses(&self, product: &Statement) -> Vec<&'a Statement> {
        let has_it = |plan: Plan| plan.steps.contains(&product.name);
        self.needs().filter(|need| self.plan(&need.has, &need.wants).is_ok_and(has_it)).collect()
    }
}
