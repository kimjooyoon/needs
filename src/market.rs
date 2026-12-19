//! The one search that answers every question about a document.
//!
//! A product turns the things that it takes into the things that it gives. From
//! what a need has, the search finds the cheapest way to every thing that products
//! can make, alone or one after another (Knuth's version of Dijkstra's algorithm).
//! It stops at what the need wants, and costs nothing for the rest of the market.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

use crate::lang::Statement;

/// The products of a document, ready to search. It grows with the document.
#[derive(Debug, Default)]
pub struct Market {
    products: Vec<Product>,
    things: HashMap<String, usize>,
    /// For each thing, the products that take it. A retracted product is in no list.
    takers: Vec<Vec<usize>>,
    /// The products that take nothing.
    sources: Vec<usize>,
    search: RefCell<Search>,
}

#[derive(Debug)]
struct Product {
    name: String,
    cost: u64,
    /// Without repetitions.
    takes: Vec<usize>,
    gives: Vec<usize>,
}

/// What one search has found. The next one clears only what this one touched.
#[derive(Debug, Default)]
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

impl Market {
    /// Takes in a product.
    pub fn add(&mut self, product: &Statement) {
        let (at, takes, gives) = (self.products.len(), self.number(&product.takes), self.number(&product.gives));
        takes.iter().for_each(|thing| self.takers[*thing].push(at));
        if takes.is_empty() {
            self.sources.push(at);
        }
        self.search.get_mut().found.push((0, 0));
        self.products.push(Product { name: product.name.clone(), cost: product.cost.unwrap_or(0), takes, gives });
    }

    /// Sells a product no more.
    pub fn retract(&mut self, name: &str) {
        if let Some(at) = self.products.iter().position(|product| product.name == name) {
            self.products[at].takes.iter().for_each(|thing| self.takers[*thing].retain(|taker| *taker != at));
            self.sources.retain(|source| *source != at);
            // (a search clears the counts of the takers that it finds, and this is none now)
            self.search.get_mut().found[at] = (0, 0);
        }
    }

    /// The numbers of these things, without repetitions.
    fn number(&mut self, names: &[String]) -> Vec<usize> {
        let mut numbers = Vec::with_capacity(names.len());
        for name in names {
            let thing = *self.things.entry(name.clone()).or_insert(self.takers.len());
            if thing == self.takers.len() {
                self.takers.push(Vec::new());
                self.search.get_mut().best.push(None);
            }
            if !numbers.contains(&thing) {
                numbers.push(thing);
            }
        }
        numbers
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
        Plan { steps: order.iter().map(|at| self.products[*at].name.clone()).collect(), cost }
    }
}
