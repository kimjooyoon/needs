use super::*;

#[test]
fn whatever_fits_the_budget_is_found() {
    let [dear] = rounds(8_000, |_, dice| {
        let mut text = random_market(dice);
        for i in 0..dice.roll(6) {
            let (takes, gives, cost) = (things(dice, 1).join(" "), things(dice, 3).join(" "), 1 + dice.roll(6));
            text += &format!("product q{i} by x takes {takes} gives t{} {gives} cost={cost}\n", dice.roll(7));
        }
        let document = parse(&text).unwrap();
        let (products, has, wants) = (products(&document), things(dice, 1), things(dice, 5));
        let Some(least) = cheapest(&products, &has, &wants) else { return [0] };
        let plan = |budget| {
            let need = Statement {
                has: has.iter().map(String::as_str).collect(),
                wants: wants.iter().map(String::as_str).collect(),
                budget,
                ..Statement::default()
            };
            document.plan(&need).unwrap().cost
        };
        let found = plan(Some(least));
        assert_eq!(found, least, "{products:?} {has:?} {wants:?}");
        assert!(least == 0 || plan(Some(least - 1)) >= plan(None).max(least));
        [u64::from(plan(None) > least)]
    });
    assert!(dear > 100, "{dear}");
}

#[test]
fn shared_steps_and_bundles_fit_the_budget_in_gaps_and_diff() {
    let single = |things: &str| {
        let one = |t: char| format!("product one{t} by bob gives {t} cost=4\n");
        things.chars().map(one).collect::<String>()
    };
    let core = "product core by dan gives core cost=4\n";
    let pair = "product x by cy takes core gives a cost=1\nproduct y by jay takes core gives b cost=1\n";
    let cases = [
        ("ab", "a b", format!("{core}{pair}"), 6),
        ("ab", "a b", "product both by cy gives a b cost=6\n".into(), 6),
        ("abc", "a b c", format!("{core}{pair}"), 10),
        ("abc", "a b c", "product both by cy gives a b cost=6\n".into(), 10),
        ("abcd", "a b c d", "product ab by cy gives a b cost=6\nproduct cd by cy gives c d cost=6\n".into(), 12),
        (
            "ab",
            "a b",
            format!("product raw by eve gives raw cost=1\n{}{pair}", core.replace("gives", "takes raw gives")),
            7,
        ),
        ("ab", "a b", format!("{core}product both by cy takes core gives a b cost=2\n"), 6),
        (
            "",
            "a b c d",
            "product ab by cy gives a b cost=6\nproduct cd by cy gives c d cost=6\nproduct ac by cy gives a c cost=5\nproduct bx by cy gives b x cost=5\nproduct dy by cy gives d y cost=5\n".into(),
            12,
        ),
        ("abc", "a b c", "product both by cy gives a b cost=6\nproduct more by cy gives a b cost=7\n".into(), 10),
        ("ab", "z", format!("{core}{pair}product z by cy takes a b gives z cost=1\n"), 7),
    ];
    let path = std::env::temp_dir().join(format!("needs-fits-{}", std::process::id()));
    let path = path.to_str().unwrap();
    for (singles, wants, more, cost) in cases {
        for budget in [cost - 1, cost] {
            let need = format!("need n by ann wants {wants} cost<={budget}\n");
            let base = single(singles) + &need;
            for text in [format!("{base}{more}"), format!("{more}{base}")] {
                std::fs::write(path, text).unwrap();
                let said = ask(&mut Store::with_keys(path, "none".into()), "gaps", "").unwrap();
                assert_eq!(said.contains("too_dear_count 0"), budget == cost, "{more}{budget} {said}");
            }
            std::fs::write(path, &base).unwrap();
            let said = ask(&mut Store::with_keys(path, "none".into()), "diff", &more).unwrap();
            assert_eq!(said.contains("meets"), budget == cost, "{more}{budget} {said}");
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_diff_tells_what_moves_beyond_the_budget() {
    let path = std::env::temp_dir().join(format!("needs-beyond-{}", std::process::id()));
    let path = path.to_str().unwrap();
    let need = "need n by ann wants a b cost<=5\nproduct free by bob gives b\n";
    let [ten, six] = [("p", 10), ("q", 6)].map(|(p, cost)| format!("product {p} by bob gives a cost={cost}\n"));
    let both = "retract p by bob\nretract free by bob\n";
    for (before, change, wanted) in [
        ("", &*ten, "too_dear (count 1, first [(budget 5, cost 10, need n)])"),
        (&ten, &six, "too_dear (count 1, first [(budget 5, cost 6, need n, was 10)])"),
        (&(ten.clone() + &six), "retract q by bob", "too_dear (count 1, first [(budget 5, cost 10, need n, was 6)])"),
        (&ten, "retract p by bob", "farther (count 1, first [(cost 10, lacks 1, need n)])"),
        (&ten, both, "farther (count 1, first [(cost 10, lacks 2, need n)])"),
        ("", "retract free by bob", "farther (count 1, first [(lacks 2, need n)])"),
        ("", "need m by ann wants a", "nothing"),
        (&ten, "product q by bob gives a cost=10", "nothing"),
        (&ten, "retract p by bob\nproduct q by bob gives a cost=10", "nothing"),
    ] {
        std::fs::write(path, format!("{need}{before}")).unwrap();
        let said = ask(&mut Store::with_keys(path, "none".into()), "diff", change).unwrap();
        assert_eq!(said, wanted, "{before}{change}");
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_search_for_a_budget_takes_the_cheapest_and_ends() {
    let singles: String = ["a", "b", "c"].map(|t| format!("product one{t} by bob gives {t} cost=4\n")).concat();
    let pairs =
        "product ab by cy gives a b cost=6\nproduct bc by cy gives b c cost=5\nproduct ca by cy gives c a cost=7\n";
    let find = |text: &str| {
        let document = parse(text).unwrap();
        document.get("n", |need, _| document.plan(need).unwrap()).unwrap()
    };
    for budget in 9..12 {
        let mut plan = find(&format!("{singles}{pairs}need n by ann wants a b c cost<={budget}\n"));
        plan.steps.sort();
        assert_eq!((plan.cost, plan.steps.concat(), plan.horizon), (9, "bconea".into(), u64::MAX));
    }
    let mut dice = Dice(3);
    let goals = |count: usize| (0..count).map(|i| format!("g{i} ")).collect::<String>();
    for (count, budget) in [(60, 205), (200, 800)] {
        let mut text: String = (0..count).map(|i| format!("product o{i} by bob gives g{i} cost=9\n")).collect();
        for i in 0..600 {
            let [a, b, c] = [(); 3].map(|()| dice.roll(count as u64));
            text += &format!("product p{i} by cy gives g{a} g{b} g{c} cost={}\n", 10 + dice.roll(5));
        }
        let start = std::time::Instant::now();
        let need = format!("need n by ann wants {}cost<={budget}\n", goals(count));
        let plan = find(&format!("{text}{need}"));
        assert!(plan.cost > budget && plan.horizon == u64::MAX, "{count} {} {}", plan.cost, plan.horizon);
        assert!(start.elapsed().as_secs() < 5);
        let all = format!("product all by cy gives {}cost={budget}\n", goals(count));
        assert_eq!(find(&format!("{text}{all}{need}")).cost, budget);
        let rest = all.replace("gives g0 ", "gives ");
        let plan = find(&format!("{text}{rest}product gift by cy gives g0\n{need}"));
        assert_eq!((plan.cost, plan.steps.concat()), (budget, "giftall".into()));
    }
}

#[test]
fn a_plan_beyond_the_first_choice_is_looked_for_again_when_that_choice_is_gone() {
    let path = std::env::temp_dir().join(format!("needs-again-{}", std::process::id()));
    let text = "product z by m gives b cost=4\nproduct w by m gives b c cost=5\nproduct one by m gives a cost=4\n\
                product core by m gives core cost=6\nproduct x by m takes core gives a b c cost=2\n\
                need n by ann wants a b c cost<=9\n";
    std::fs::write(&path, text).unwrap();
    let mut store = Store::with_keys(path.to_str().unwrap(), "none".into());
    let said = ask(&mut store, "diff", "retract z by m").unwrap();
    assert_eq!(said, "dearer (count 1, first [(need n, now 9, was 8)]), saves -1");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_search_for_a_budget_looks_no_further_than_it_must() {
    let looks = |text: &str| {
        let document = parse(text).unwrap();
        let plan = document.get("n", |need, _| document.plan(need).unwrap()).unwrap();
        (plan.cost, plan.looks)
    };
    let singles =
        |count: usize| (0..count).map(|i| format!("product o{i} by bob gives g{i} cost=4\n")).collect::<String>();
    let bundle = "product b by bob gives g0 g1 cost=6\nneed n by ann wants g0 g1 g2";
    assert_eq!(looks(&(singles(1) + "need n by ann wants g0 cost<=3\n")), (4, 0));
    assert_eq!(looks(&format!("{}{bundle} cost<=9\n", singles(3))), (12, 0));
    assert_eq!(looks(&format!("{}{bundle} cost<=10\n", singles(3))), (10, 6));
    let mut dice = Dice(3);
    let mut text = singles(20) + "product h by bob gives h0 cost=1\n";
    for i in 0..60 {
        let [a, b, c] = [(); 3].map(|()| dice.roll(20));
        text +=
            &format!("product p{i} by cy takes h{} gives g{a} g{b} h{} cost={}\n", c % 4, c % 4 + 1, 2 + dice.roll(5));
    }
    let wants: String = (0..20).map(|i| format!("g{i} ")).collect();
    let mut knot = singles(6);
    for i in 0..18 {
        let [a, b, c] = [(); 3].map(|()| dice.roll(6));
        knot += &format!("product p{i} by cy takes g{c} gives g{a} g{b} cost={}\n", 1 + dice.roll(3));
    }
    assert_eq!(looks(&(knot + "need n by ann wants g0 g1 g2 g3 g4 g5 cost<=20\n")), (9, 2518));
    for (budget, cost, looked) in [(25, 75, 0), (30, 75, 6169), (35, 34, 32699), (40, 34, 32746)] {
        assert_eq!(looks(&format!("{text}need n by ann wants {wants}cost<={budget}\n")), (cost, looked), "{budget}");
    }
}

#[test]
fn the_longest_queue_is_told_with_a_plan() {
    let queued = |sellers: &str, failing: &[&str]| {
        let complaints: String = failing.iter().map(|p| format!("complaint c{p} by ann about {p}\n")).collect();
        let document = parse(&format!("{sellers}need n by ann wants x\n{complaints}")).unwrap();
        let plan = document.get("n", |need, _| document.plan(need).unwrap()).unwrap();
        (plan.cost, plan.queued)
    };
    let sold = "product a by m gives x cost=2\nproduct b by m gives x cost=3\nproduct c by m gives x cost=4\n";
    assert_eq!(queued(sold, &[]), (2, 0));
    // Who takes nothing waits from the start, so all three do.
    assert_eq!(queued(sold, &["a"]), (3, 3));
    assert_eq!(queued(sold, &["a", "b"]), (4, 3));
    let made = "product s by m gives y cost=1\nproduct a by m takes y gives x cost=2\n\
                product b by m takes y gives x cost=3\nproduct c by m takes y gives x cost=4\n";
    // Of those who make one thing from y only the two cheapest wait, and the third once both have failed.
    assert_eq!(queued(made, &["a"]), (4, 2));
    assert_eq!(queued(made, &["a", "b"]), (5, 2));
}

#[test]
fn budget_reputation_and_period_are_shown_and_found_as_fields() {
    let path = std::env::temp_dir().join(format!("needs-fields-{}", std::process::id()));
    let mut text = String::new();
    for i in 0..8 {
        let field = |bit: usize, field: &'static str| if i >> bit & 1 == 1 { field } else { "" };
        text += &format!(
            "need n{i} by ann wants a {} {} {}\n",
            field(0, "cost<=4"),
            field(1, "liked=1"),
            field(2, "every=7")
        );
    }
    text += "need slow by bob wants a cost<=40 liked=10 every=70\nneed zero by bob wants a cost<=0 liked=0\n\
             need said by bob wants a \"every=7 @every=7 liked=1\"\nneed led by bob wants a every=07\n\
             product p by bob gives a cost=4\nneed gone by bob wants a every=9\nretract gone by bob\n";
    std::fs::write(&path, text).unwrap();
    let mut store = Store::with_keys(path.to_str().unwrap(), "none".into());
    let mut ask = |question, argument: &str| ask(&mut store, question, argument);
    for i in 0..8 {
        let field = |bit: usize, field: &'static str| if i >> bit & 1 == 1 { field } else { "" };
        let shown = |before: &str| {
            format!(
                "{before}{}by ann, {}kind need, level claimed, {}name n{i}, wants [a]",
                field(0, "budget 4, "),
                field(2, "every 7, "),
                field(1, "liked 1, ")
            )
        };
        assert_eq!(ask("why", &format!("n{i}")).unwrap(), format!("statement ({})", shown("")));
        assert_eq!(ask("find", &format!("n{i} ann")).unwrap(), format!("count 1, found [({})]", shown("")));
    }
    assert!(ask("why", "zero").unwrap().contains("budget 0, by bob, kind need, level claimed, liked 0,"));
    for (words, count) in [
        ("@every=7", 5),
        ("@every=07", 5),
        ("@every=70", 1),
        ("@liked=1", 4),
        ("@liked=0", 1),
        ("@budget=4", 4),
        ("@budget=0", 1),
        ("@cost=4", 1),
        ("@budget=4 @liked=1 @every=7 n", 1),
        ("ann @every=7", 4),
        ("ANN @every=7 @liked=1", 2),
        ("@every=9", 1),
        ("@every=8", 0),
        ("every=7", 1),
        ("@nothing=7", 0),
        ("ann", 8),
    ] {
        let said = ask("find", words).unwrap();
        assert!(said.starts_with(&format!("count {count}")), "{words}: {said}");
    }
    assert!(ask("find", "@every=9").unwrap().contains("retracted"));
    assert_eq!(ask("find", "@every=x").unwrap_err(), "x isn't a whole number up to 1000000000");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_plan_found_before_the_search_gives_up_is_kept() {
    let mut dice = Dice(2);
    let mut text: String = (0..24).map(|i| format!("product s{i} by bob gives g{i} cost=9\n")).collect();
    for i in 0..120 {
        let gives = [(); 3].map(|()| format!("g{}", dice.roll(24))).join(" ");
        text += &format!("product p{i} by cy gives {gives} cost={}\n", 7 + dice.roll(5));
    }
    let wants: String = (0..24).map(|i| format!("g{i} ")).collect();
    let document = parse(&format!("{text}need n by ann wants {wants}cost<=120\n")).unwrap();
    let plan = document.get("n", |need, _| document.plan(need).unwrap()).unwrap();
    assert_eq!((plan.cost, plan.looks), (67, 65_536));
}

#[test]
fn gap_samples_keep_earlier_windows_and_active_order() {
    let common: String = (0..2048).map(|i| format!("need n{i} by a{i} wants hot\n")).collect();
    let tail = "need first by ace wants rare\nneed old by ben wants rare\nneed again by ace wants rare\nneed last by cam wants rare\nretract old by ben\nneed rest by dan wants x y z\n";
    for early in [false, true] {
        let head = if early { "need early by eve wants rare\n" } else { "" };
        let mut doc = parse(&format!("{head}{common}{tail}")).unwrap();
        doc.prepare("gaps").unwrap();
        for top in [2, 4, 5] {
            for each in [0, 2, 10] {
                let answer = doc.gaps(top, each);
                assert_eq!((answer.missing_count, answer.missing.len(), answer.too_dear_count), (5, top, 0));
                let rare = &answer.missing[1];
                let ordered = ["early", "first", "again", "last"];
                let expected = &ordered[usize::from(!early)..];
                assert_eq!((&*rare.thing, rare.people), ("rare", 2 + usize::from(early)));
                assert_eq!(rare.needs, expected[..expected.len().min(each)]);
            }
        }
    }
}
