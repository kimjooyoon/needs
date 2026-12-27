use super::{Document, Statement};
use crate::ask::Known;
use crate::market::Plan;

impl Document {
    pub fn says(&self, who: &str, product: &str) -> Option<bool> {
        self.market.says(who, self.market.product(self.get(product, |_, at| at)?))
    }

    pub fn against(&self, product: &str) -> u32 {
        self.get(product, |_, at| at).map_or(0, |at| self.market.people(self.market.product(at))[0])
    }

    pub fn plan(&self, need: &Statement) -> Result<Plan, Vec<String>> {
        let is_liked = |product| need.liked.is_none_or(|least| self.said(product) >= least as i64);
        self.market.plan(&self.text, need, is_liked)
    }

    pub fn score(&self, product: u32, enough: i64, praise: impl Fn(&Statement, i64) -> Option<i64>) -> i64 {
        self.product(product, |s| praise(s, enough)).flatten().unwrap_or_else(|| self.said(product))
    }

    fn said(&self, product: u32) -> i64 {
        let [against, for_it] = self.market.people(product).map(i64::from);
        for_it - against
    }

    pub fn plan_with(
        &self,
        need: &Statement,
        known: &Known,
        takes: impl Fn(&Statement) -> bool,
        praise: impl Fn(&Statement, i64) -> Option<i64>,
    ) -> Result<Plan, Vec<String>> {
        self.plan_at_least(need, known, takes, praise, 0)
    }

    pub(crate) fn plan_at_least(
        &self,
        need: &Statement,
        known: &Known,
        takes: impl Fn(&Statement) -> bool,
        praise: impl Fn(&Statement, i64) -> Option<i64>,
        minimum: u32,
    ) -> Result<Plan, Vec<String>> {
        self.plan_guarded(need, known, takes, praise, minimum, |_| false)
    }

    pub(crate) fn plan_guarded(
        &self,
        need: &Statement,
        known: &Known,
        takes: impl Fn(&Statement) -> bool,
        praise: impl Fn(&Statement, i64) -> Option<i64>,
        minimum: u32,
        bound: fn(&str) -> bool,
    ) -> Result<Plan, Vec<String>> {
        let is_liked = |product, least| self.score(product, least, &praise) >= least;
        let takes = |product| {
            let look = || {
                self.product(product, &takes).unwrap_or(false)
                    && need.liked.is_none_or(|least| is_liked(product, least as i64))
            };
            *known.borrow_mut().entry((product, need.liked)).or_insert_with(look)
        };
        if minimum <= 1 {
            return self.market.plan_priced(&self.text, need, takes, |p| self.market.cost(p), None, bound);
        }
        let buyer = crate::demand::hash(need.by) as u16;
        let price = |p| {
            let listed = self.market.cost(p);
            if listed > 0
                && listed < u64::from(minimum)
                && (!self.market.seller_matches(p, buyer) || self.product(p, |s| s.by != need.by) == Some(true))
            {
                u64::from(minimum)
            } else {
                listed
            }
        };
        self.market.plan_priced(&self.text, need, takes, price, Some(buyer), bound)
    }
}
