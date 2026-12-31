use super::*;

#[test]
fn wrong_statements_are_refused() {
    let start = "need n by ann wants x\n";
    for line in [
        "nonsense a by b",
        "need",
        "need a",
        "need a by",
        "need n by bob",
        "need a by b from nowhere",
        "need a by b stray c",
        "need a by b cost=-1",
        "need a by b cost=99999999999999999999",
        "need a by b level=certain",
        "need a by b \"open",
        "need a by b \"two\" \"texts\"",
        "need a/../b by c",
        "retract n by mallory",
        "retract nothing by ann",
    ] {
        assert!(parse(&format!("{start}{line}")).is_err(), "{line}");
    }
    assert!(parse(&format!("{start}\n# a comment\nretract n by ann \"changed my mind\"")).is_ok());
}

#[test]
fn demand_is_counted_in_people() {
    let mut text: String = (0..30).map(|i| format!("need fake{i} by mal wants junk junk\n")).collect();
    text += "need a by ann wants pdf\nneed b by bob has pen pen wants pen pdf\nneed c by cy wants pen\nneed d by dee wants pen\n";
    let mut document = parse(&text).unwrap();
    lines::Document::prepare(&mut document, "gaps").unwrap();
    let gaps = document.gaps(2, 2);
    let missing: Vec<_> = gaps.missing.iter().map(|m| (&*m.thing, m.people, m.needs.join(" "))).collect();
    assert_eq!(missing, [("pdf", 2, "a b".to_string()), ("pen", 2, "c d".into())]);
    assert_eq!(document.gaps(9, 9).missing[2].people, 1);
}

#[test]
fn a_cheap_product_stops_no_order() {
    let mut text =
        "product bad.one by mal gives x cost=1\nproduct lie by mal gives y\nproduct own by ann gives z\n".to_string();
    text += "product good by bob gives x cost=5\nproduct real by bob gives y cost=9\nneed n by ann wants x y z\n";
    let order = |more: &str| {
        offers(
            &parse(&format!("{text}{more}")).unwrap(),
            "n",
            &Held::default(),
            &Known::default(),
            |_| true,
            |_, _| None,
        )
        .unwrap()
    };
    let complaint = "add complaint n.lie by ann about lie";
    let said = order("");
    assert!(said.contains(&"offer n.good ann 5 bob".to_string()) && said.contains(&"# own is ann's own".to_string()));
    assert_eq!(
        said.iter().filter(|line| line.starts_with(&format!("# {complaint} # only if mal"))).count(),
        1,
        "{said:?}"
    );
    assert!(order("goal n.lie by mal").concat().contains("add complaint n.lie.1 by ann"), "somebody took the name");
    assert!(order(&format!("{} # it never came", &complaint[4..])).contains(&"offer n.real ann 9 bob".to_string()));
    let content = order("evidence e by ann about lie level=executed");
    assert!(content.contains(&"# lie of mal costs nothing".to_string()), "{content:?}");
}

#[test]
fn a_snapshot_forgets_nothing() {
    let folder = std::env::temp_dir().join(format!("needs-snapshot-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("market.needs");
    let mut dice = Dice(5);
    let mut line = |i: u64| {
        if (9_990..10_010).contains(&i) {
            return format!("need n{i} by w{} has t4 wants t7 gone1 cost<=9", i % 9);
        }
        let (a, b, about) = (dice.roll(300), dice.roll(300), dice.roll(i.max(1)));
        match dice.roll(if i > 100 { 8 } else { 4 }) {
            0 | 1 => format!("need n{i} by w{} has t{a} wants t{b} gone{} cost<=9", dice.roll(9), a % 40),
            2 | 3 => format!("product n{i} by m takes t{a} gives t{b} cost={}", dice.roll(9)),
            4 => format!("product n{i} by m gives gone{} cost={}", b % 20, dice.roll(9)),
            5 => format!("complaint n{i} by w{} about n{about}", dice.roll(9)),
            6 => format!("evidence n{i} by w{} about n{about} level=executed", dice.roll(9)),
            _ => format!("goal n{i} by w1 from n{about}"),
        }
    };
    let first: String = (0..10_000).map(|i| line(i) + "\n").collect();
    let more: Vec<String> = (10_000..10_200).map(line).collect();
    std::fs::write(&file, first).unwrap();
    let open = || Store::<Document>::with_keys(file.to_str().unwrap(), folder.join("keys"));
    let cached = || open().with_cache(folder.join("cache"));
    _ = TOOL.ask(&mut cached(), "gaps", "").unwrap();
    assert!(std::fs::read_dir(folder.join("cache")).unwrap().count() > 0);
    for more in ["", &more.join("\n")] {
        if !more.is_empty() {
            cached().add(more).unwrap();
        }
        let (mut kept, mut fresh) = (cached(), open());
        assert_eq!(TOOL.ask(&mut kept, "gaps", ""), TOOL.ask(&mut fresh, "gaps", ""));
        for at in (0..10_200).step_by(97) {
            for question in ["order", "why"] {
                let [kept, fresh] = [&mut kept, &mut fresh].map(|store| ask(store, question, &format!("n{at}")));
                assert_eq!(kept, fresh, "{question} n{at}");
            }
        }
    }
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn an_order_is_what_was_planned() {
    let mut store = Store::<Document>::new("examples/report.needs");
    let order = ask(&mut store, "order", "weekly-report").unwrap();
    let offers: Vec<&str> = order.lines().filter(|line| !line.starts_with('#')).collect();
    assert_eq!(
        offers,
        [
            "offer weekly-report.mail-export scout 2 acme",
            "offer weekly-report.cheap-ocr scout 3 bora",
            "offer weekly-report.writer scout 5 chan",
        ]
    );
    assert!(ask(&mut store, "order", "writer").is_err());
}

#[test]
fn a_long_chain_is_planned_fast() {
    let step = |i: usize| format!("product p{i} by a takes t{i} gives t{} cost=1\n", i + 1);
    let document = parse(&(0..100_000).map(step).collect::<String>()).unwrap();
    let start = std::time::Instant::now();
    assert_eq!(plan(&document, &["t0".into()], &["t100000".into()]).unwrap().cost, 100_000);
    assert!(start.elapsed().as_secs() < 5);
}

#[test]
fn nobody_speaks_for_another() {
    let file = std::env::temp_dir().join(format!("needs-{}", std::process::id()));
    let (path, ours, theirs) = (file.to_str().unwrap(), file.with_extension("keys"), file.with_extension("eve"));
    _ = std::fs::remove_file(&file);
    let mut store = Store::<Document>::with_fixture_keys(path, ours.clone());
    store.key("ann").unwrap();
    store.add("need report by ann wants pdf \"Every week\"").unwrap();
    let mut eve = Store::<Document>::with_fixture_keys(path, theirs.clone());
    store.add(&eve.key("eve").unwrap().0).unwrap();
    assert!(eve.add("retract report by ann").is_err());
    assert!(eve.add("retract report by eve").is_err());
    eve.add("product p by eve gives pdf cost=1").unwrap();
    let before = std::fs::read(&file).unwrap();
    let mut replay = Store::<Document>::with_keys(path, ours.clone());
    replay.read().unwrap();
    assert_eq!(replay.add("retract report by ann").unwrap_err(), "pqc_activation_required");
    assert_eq!(std::fs::read(&file).unwrap(), before);
    assert!(TOOL.data(&mut store, "why", "report").unwrap().contains(r#""text":"Every week""#));
    assert!(ask(&mut store, "order", "report").unwrap().contains("offer report.p "));
    std::fs::remove_file(&file).unwrap();
    _ = [ours, theirs].map(|folder| std::fs::remove_dir_all(folder).unwrap());
}

#[test]
fn only_what_is_liked_is_bought() {
    let [differ] = rounds(8_000, |_, dice| {
        let market = random_market(dice);
        let count = market.lines().count();
        let mut text = market.clone();
        let mut said: Vec<(usize, String, i64, bool)> = Vec::new();
        for i in 0..dice.roll(25) as usize {
            let (product, who) = (dice.roll(count as u64) as usize, ["x", "ann", "bob", "eve"][dice.roll(4) as usize]);
            if dice.roll(4) == 0
                && let Some(at) = (0..said.len()).find(|_| dice.roll(3) == 0).filter(|at| !said[*at].3)
            {
                text += &format!("retract s{at} by {}\n", said[at].1);
                said[at].3 = true;
            }
            let (line, worth) = match dice.roll(3) {
                0 => (format!("evidence s{i} by {who} about p{product} level=purchased"), 1),
                1 => (format!("complaint s{i} by {who} about p{product}"), -1),
                _ => (format!("evidence s{i} by {who} about p{product} level=confirmed"), 0),
            };
            text += &(line + "\n");
            said.push((product, who.into(), worth, false));
        }
        let score = |product: usize| -> i64 {
            let last = |who: &str| said.iter().rev().find(|s| s.0 == product && s.1 == who && s.2 != 0);
            ["ann", "bob", "eve"].iter().filter_map(|who| last(who)).filter(|s| !s.3).map(|s| s.2).sum()
        };
        let least = dice.roll(3);
        let liked: String = market
            .lines()
            .enumerate()
            .filter(|(i, _)| score(*i) >= least as i64)
            .map(|(_, l)| format!("{l}\n"))
            .collect();
        let need = format!("need n by buyer has {} wants {}", things(dice, 2).join(" "), things(dice, 2).join(" "));
        let solve = |text: String| {
            let document = parse(&text).unwrap();
            document.get("n", |need, _| document.plan(need).map(|plan| (plan.steps, plan.cost))).unwrap()
        };
        let (all, some) = (solve(format!("{text}{need} liked={least}\n")), solve(format!("{liked}{need}\n")));
        assert_eq!(all, some, "{text}{need} liked={least}");
        [u64::from(some != solve(format!("{market}{need}\n")))]
    });
    assert!(differ > 500, "{differ}");
}

#[test]
fn nobody_buys_again_what_they_complained_about() {
    let text = "product bad by m gives x cost=1\nproduct good by g gives x cost=5\nneed n by ann wants x\nneed k by kim wants x\n";
    let complaint = "complaint c by ann about bad \"It never came\"\n";
    let steps = |text: &str, need: &str| {
        let document = parse(text).unwrap();
        document.get(need, |need, _| document.plan(need).unwrap().steps).unwrap()
    };
    assert_eq!(steps(text, "n"), ["bad"]);
    let text = format!("{text}{complaint}");
    assert_eq!(steps(&text, "n"), ["good"]);
    assert_eq!(steps(&text, "k"), ["bad"], "what others say counts only for those who ask for it");
    assert_eq!(steps(&format!("{text}retract c by ann\n"), "n"), ["bad"]);
    assert_eq!(steps(&format!("{text}evidence e by ann about bad level=purchased\n"), "n"), ["bad"], "the last word");
}

#[test]
fn the_answers_of_a_small_market() {
    let file = std::env::temp_dir().join(format!("needs-small-{}", std::process::id()));
    let text = r#"
product a by ann gives x cost=5
product b by bob takes x gives y cost=3
product c by cy takes w gives v cost=1
need one by joe wants y cost<=8
need two by joe wants y cost<=7
need three by kim wants v u
need four by kim wants x
evidence e by joe about a level=executed "It came"
evidence e2 by kim about a level=executed
complaint k by lee about a "Late"
goal g by joe from one about two "Read PDF files"
goal h by joe from g one
goal gone by joe
retract gone by joe
need old by joe wants x
retract old by joe
"#;
    std::fs::write(&file, format!("{}\n", text.trim_start())).unwrap();
    let mut store = Store::<Document>::with_keys(file.to_str().unwrap(), "none".into());
    let g = r#"by joe, kind goal, level claimed, name g, text "Read PDF files""#;
    for (question, argument, wanted) in [
        ("order", "a", "error: a is a product, not a need"),
        ("order", "old", "error: old is retracted"),
        ("order", "nobody", "error: nothing is called nobody; try `find`"),
        (
            "gaps",
            "",
            "missing [needs nobody_makes people: [three] v 1; [three] u 1], missing_count 2, too_dear [(budget 7, cost 8, need two)], too_dear_count 1",
        ),
        (
            "why",
            "h",
            "comes_from [budget by kind level name text wants: 8 joe need claimed one - [y]; - joe goal claimed g \"Read PDF files\" -], statement (by joe, kind goal, level claimed, name h)",
        ),
        (
            "why",
            "two",
            &format!(
                "said_about_it [({g})], statement (budget 7, by joe, kind need, level claimed, name two, wants [y])"
            ),
        ),
        ("find", "joe pdf", &format!("count 1, found [({g})]")),
        ("find", "nosuch", "count 0"),
        (
            "diff",
            "product d by dan gives x cost=1\nproduct w by dan gives u cost=9",
            "cheaper (count 2, first [need now was: one 4 8; four 1 5]), closer (count 1, first [(lacks 1, need three)]), meets (count 1, first [(budget 7, cost 4, need two)]), saves 8",
        ),
        (
            "diff",
            "retract a by ann\nproduct d by dan gives x cost=6",
            "dearer (count 1, first [(need four, now 6, was 5)]), loses (count 1, first [(cost 8, need one)]), saves -1, too_dear (count 2, first [budget cost need was: 8 9 one -; 7 9 two 8])",
        ),
        ("diff", "product f by dan gives y cost=9", "nothing"),
        ("order", "one", "# one of joe: 2 products, cost 8\noffer one.a joe 5 ann\noffer one.b joe 3 bob"),
        ("order", "two", "error: this costs 8, and joe has 7 for it"),
        ("order", "three", "error: nobody makes v, u"),
    ] {
        let said = ask(&mut store, question, argument).unwrap_or_else(|error| format!("error: {error}"));
        assert_eq!(said, wanted, "{question} {argument}");
    }
    let error = offers(
        &parse(text).unwrap(),
        "one",
        &Held::default(),
        &Known::default(),
        |product| product.by != "ann",
        |_, _| None,
    )
    .unwrap_err();
    assert_eq!(error, "nobody who could take an offer now makes y");
    let only_own = format!("{text}product mine by ann gives z cost=3\nneed z by ann wants z");
    let said =
        offers(&parse(&only_own).unwrap(), "z", &Held::default(), &Known::default(), |_| false, |_, _| None).unwrap();
    assert_eq!(said[1], "# mine is ann's own", "nobody has to be able to take it");
    let lacking = |count: u64| {
        let text = format!("need n by ann wants {}", (0..count).map(|i| format!("t{i} ")).collect::<String>());
        offers(&parse(&text).unwrap(), "n", &Held::default(), &Known::default(), |_| true, |_, _| None).unwrap_err()
    };
    assert!(lacking(20).ends_with("t19") && lacking(21).ends_with("t19 and more"));
    let held = Held { gives: vec!["x".into()], takes: vec!["u".into()], cost: 5 };
    assert_eq!(
        offers(&parse(text).unwrap(), "one", &held, &Known::default(), |_| true, |_, _| None).unwrap_err(),
        "nobody makes u"
    );
    let held = Held { takes: Vec::new(), cost: 6, ..held };
    let error = offers(&parse(text).unwrap(), "one", &held, &Known::default(), |_| true, |_, _| None).unwrap_err();
    assert_eq!(error, "this costs 9, and joe has 8 for it");
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn the_last_word_counts() {
    let said = "product p by mal gives x cost=3\nevidence a by u1 about p level=purchased\n\
                evidence b by u2 about p level=purchased\ncomplaint c by u3 about p\n\
                evidence d by u4 about p level=purchased\ncomplaint e by u4 about p\nretract e by u4\n";
    let is_bought = |more: &str, liked: u64, praise: Option<i64>| {
        let document = parse(&format!("{said}{more}need n by ann wants x liked={liked}\n")).unwrap();
        assert!(document.gaps(5, 1).missing.is_empty(), "whatever is said, the product is there");
        let order = offers(&document, "n", &Held::default(), &Known::default(), |_| true, |_, _| praise).is_ok();
        assert!(praise.is_some() || order == document.get("n", |need, _| document.plan(need).is_ok()).unwrap());
        order
    };
    for (praise, score) in [(None, 1), (Some(1), 1), (Some(0), 0)] {
        assert!(is_bought("", score, praise) && !is_bought("", score + 1, praise), "{praise:?}");
    }
    assert!(!is_bought("", 0, Some(-1)));
    let broken = "complaint f by u1 about p\nretract d by u4\n";
    assert!(!is_bought(broken, 0, None) && is_bought(broken, 0, Some(0)));
    let document = parse(&format!("{said}retract a by u1\n")).unwrap();
    assert_eq!(
        ["u1", "u2", "u3", "u4", "u5"].map(|who| document.says(who, "p")),
        [None, Some(true), Some(false), None, None]
    );
    assert_eq!((document.against("p"), document.against("q")), (1, 0));
}
