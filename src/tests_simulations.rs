use super::*;

const PLAN_ROUNDS: u64 = 20_000;

fn plan_round(_: u64, dice: &mut Dice) -> [u64; 1] {
    let mut solved = 0;
    let text = random_market(dice);
    let gone = ["p0", "p3"].map(|gone| (text.contains(&format!("product {gone} ")) && dice.roll(3) == 0, gone));
    let gone: String =
        gone.iter().filter(|(gone, _)| *gone).map(|(_, gone)| format!("retract {gone} by x\n")).collect();
    let document = parse(&(text + &gone)).unwrap();
    let products = products(&document);
    let (has, wants) = (things(dice, 2), things(dice, 2));
    let costs = slow_costs(&products, &has);
    match plan(&document, &has, &wants) {
        Err(lacking) => {
            assert!(!lacking.is_empty());
            assert!(lacking.iter().all(|thing| !costs.contains_key(thing)), "{products:?} {has:?} {wants:?}");
        }
        Ok(plan) => {
            let (mut owned, mut paid) = (has.clone(), 0);
            for (i, step) in plan.steps.iter().enumerate() {
                let product = products.iter().find(|product| product.name == *step).expect("is sold");
                assert!(!plan.steps[..i].contains(step), "{plan:?}");
                assert!(product.takes.iter().all(|thing| owned.contains(thing)), "{products:?} {has:?} {plan:?}");
                owned.extend(product.gives.clone());
                paid += product.cost;
            }
            assert!(wants.iter().all(|thing| owned.contains(thing)), "{products:?} {has:?} {wants:?} {plan:?}");
            assert_eq!(paid, plan.cost);
            assert!(plan.cost <= wants.iter().map(|thing| costs[thing]).sum(), "{products:?} {wants:?} {plan:?}");
            solved += u64::from(!plan.steps.is_empty());
        }
    }
    [solved]
}

#[test]
#[ignore]
fn replay_plan_round() {
    lines::dice::replay("NEEDS_ROUND", PLAN_ROUNDS, plan_round);
}

#[test]
fn plans_work_and_agree_with_a_slow_search() {
    let [solved] = rounds(PLAN_ROUNDS, plan_round);
    assert!(solved > 1000, "{solved}");
}

const BUYERS: u64 = 6;

fn buyers_round(_: u64, dice: &mut Dice) -> [u64; 16] {
    let mut text = String::new();
    for i in 0..7 {
        let (takes, gives) = (things(dice, 1).join(" "), things(dice, 1).join(" "));
        text += &format!("product p{i} by x takes {takes} gives t{} {gives} cost={}\n", dice.roll(7), dice.roll(9));
    }
    let raised = match dice.roll(3) {
        0 => String::new(),
        1 => "retract p1 by x\n".into(),
        _ => {
            let line = text.lines().nth(2).unwrap();
            let (start, cost) = line.rsplit_once('=').unwrap();
            let cost = cost.parse::<u64>().unwrap() + 3;
            format!("retract p2 by x\n{}={cost}\n", start.replacen("p2", "p9", 1))
        }
    };
    let document = parse(&format!("{text}{raised}")).unwrap();
    let sold = products(&document);
    let options: Vec<Vec<String>> = (0..3).map(|_| (0..2).map(|_| format!("t{}", dice.roll(7))).collect()).collect();
    let least: Vec<_> = options.iter().map(|wants| cheapest(&sold, &[], wants)).collect();
    let quote = |wants: &[String], budget: u64| {
        let need = format!("need n by buyer wants {} cost<={budget}\n", wants.join(" "));
        let document = parse(&format!("{text}{raised}{need}")).unwrap();
        let paid = |line: &String| line.split(' ').nth(3).filter(|_| line.starts_with("offer")).map(str::to_string);
        let lines = offers(&document, "n", &Held::default(), &Known::default(), |_| true, |_, _| None).ok()?;
        Some(lines.iter().filter_map(paid).map(|cost| cost.parse::<u64>().unwrap()).sum::<u64>())
    };
    let mut counts = [0; 16];
    let worth: Vec<[u64; 3]> = (0..BUYERS).map(|_| [(); 3].map(|()| 1 + dice.roll(20))).collect();
    let mut ranked: Vec<u64> = (0..BUYERS).collect();
    ranked.sort_by_key(|&buyer| worth[buyer as usize].iter().max());
    for (kind, counts) in counts.as_chunks_mut::<5>().0.iter_mut().enumerate() {
        for buyer in 0..BUYERS {
            let rank = ranked.iter().position(|&b| b == buyer).unwrap() as u64;
            let budget = 3 * [rank, dice.roll(BUYERS), BUYERS - 1 - rank][kind];
            let worth = worth[buyer as usize];
            let mut can = Vec::new();
            let mut got = Vec::new();
            for (at, wants) in options.iter().enumerate() {
                let bought = quote(wants, budget);
                assert!(bought.is_none_or(|cost| cost <= budget), "{text}{raised}{wants:?} {budget}");
                let least = least[at].filter(|least| *least <= budget);
                assert_eq!(bought.is_some(), least.is_some(), "{text}{raised}{wants:?} {budget}");
                can.extend(least.map(|cost| (worth[at], cost)));
                got.extend(bought.map(|cost| (worth[at], cost)));
            }
            let first = (0..3).max_by_key(|&at| worth[at]).unwrap();
            counts[0] += u64::from(!can.is_empty());
            counts[1] += u64::from(least[first].is_some_and(|cost| cost <= budget));
            let best = |all: &[(u64, u64)]| all.iter().map(|option| option.0).max().unwrap_or(0);
            counts[2] += best(&can) - best(&got);
            counts[3] += got.iter().map(|option| option.1).sum::<u64>();
            counts[4] += can.iter().map(|option| option.1).sum::<u64>();
        }
    }
    for (wants, least) in options.iter().zip(&least) {
        let Some(least) = *least else { continue };
        for budget in [0, least.saturating_sub(1), least, least + 1] {
            let bought = quote(wants, budget);
            assert_eq!(bought.is_some(), least <= budget, "{text}{raised}{wants:?} {budget}");
            assert!(bought.is_none_or(|cost| cost <= budget));
            counts[15] += 1;
        }
    }
    counts
}

const BUYERS_ROUNDS: u64 = 2_000;

#[test]
fn what_is_offered_fits_the_budget_however_it_goes_with_the_worth() {
    let counts = rounds(BUYERS_ROUNDS, buyers_round);
    let all = BUYERS_ROUNDS * BUYERS;
    for kind in counts.as_chunks::<5>().0 {
        assert!(0 < kind[1] && kind[1] < kind[0] && kind[0] < all && kind[2] == 0 && kind[3] >= kind[4], "{counts:?}");
    }
    assert!(counts[15] > 1000, "{counts:?}");
}

#[test]
#[ignore = "a measurement"]
fn the_budgets_that_buyers_can_use() {
    let counts = rounds(BUYERS_ROUNDS, buyers_round);
    let all = BUYERS_ROUNDS * BUYERS;
    for (name, kind) in ["along", "apart", "against"].into_iter().zip(counts.as_chunks::<5>().0) {
        let [feasible, first, lost, paid, least] = *kind;
        println!(
            "answered {name}: of {all} buyers can buy, can buy what they want most, lose worth = {feasible}, {first}, {lost}"
        );
        println!("answered {name}: paid, least possible = {paid}, {least}");
        println!("measured {name}.above_least {:.3} percent", 100.0 * (paid as f64 / least as f64 - 1.0));
    }
    println!("answered checks at 0, just under, at and just over the least cost = {}", counts[15]);
}
