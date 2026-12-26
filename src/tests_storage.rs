use super::*;

#[test]
fn what_is_kept_is_what_is_written() {
    let mut dice = Dice(7);
    let mut text = String::new();
    let mut about: Vec<Vec<String>> = Vec::new();
    let mut retracted = std::collections::BTreeSet::new();
    for i in 0..400 {
        let named: std::collections::BTreeSet<_> = (0..i.min(dice.roll(4))).map(|_| dice.roll(i)).collect();
        text += &format!(
            "need n{i} by a about {}\n",
            named.iter().map(|n| format!("n{n} n{n}")).collect::<Vec<_>>().join(" ")
        );
        named.iter().for_each(|target| about[*target as usize].push(format!("n{i}")));
        about.push(Vec::new());
        if dice.roll(5) == 0 {
            let wrong = dice.roll(i + 1);
            retracted.insert(wrong);
            text += &format!("retract n{wrong} by a\n");
        }
    }
    let text = text.replace("about \n", "\n");
    let document = parse(&text).unwrap();
    for (i, about) in about.iter().enumerate() {
        let last = about[about.len().saturating_sub(2)..].to_vec();
        assert_eq!(document.about(&format!("n{i}"), 2, |s| s.name.to_string()), (about.len(), last));
    }
    let found = document.search(&["n39".into()], |found: &mut Vec<String>, s| found.push(s.name.to_string())).unwrap();
    assert!(found.concat().contains(&"n39".to_string()) && found.concat().len() >= 11);
}

#[test]
fn only_what_a_change_concerns_is_planned_again() {
    use lines::Document as _;
    rounds(150, |round, dice| {
        let mut text = String::new();
        let mut document = parse("").unwrap();
        let (mut names, mut products, mut needs) = (Vec::new(), Vec::new(), Vec::new());
        let things = 4 + dice.roll(12);
        for i in 0..60 {
            let mut some =
                |most| (0..dice.roll(most)).map(|_| format!("t{}", dice.roll(things))).collect::<Vec<_>>().join(" ");
            let (two, one) = (some(3), some(4));
            let line = match dice.roll(10) {
                0..4 => {
                    products.push(format!("n{i}"));
                    format!("product n{i} by m takes {two} gives {one} t{} cost={}", dice.roll(things), dice.roll(9))
                }
                4..8 => {
                    needs.push(format!("n{i}"));
                    let limits = ["", "cost<=6", "liked=1"][dice.roll(3) as usize];
                    format!("need n{i} by w has {two} wants {one} t{} {limits}", dice.roll(things))
                }
                8 if !products.is_empty() => {
                    let about = &products[dice.roll(products.len() as u64) as usize];
                    let kind = ["complaint", "evidence"][dice.roll(2) as usize];
                    format!(
                        "{kind} n{i} by {} about {about} level=executed",
                        ["w", "p0", "p1", "p2"][dice.roll(4) as usize]
                    )
                }
                _ if !names.is_empty() => {
                    let (name, by): &(String, &str) = &names[dice.roll(names.len() as u64) as usize];
                    format!("retract {name} by {by}")
                }
                _ => continue,
            };
            let by = line.split(" by ").nth(1).unwrap().split(' ').next().unwrap();
            if !line.starts_with("retract") {
                let by = ["m", "w", "p0", "p1", "p2"].into_iter().find(|known| *known == by).unwrap();
                names.push((format!("n{i}"), by));
            }
            let at = text.len() as u64;
            text += &format!("{line}\n");
            *document.text() = Text::Memory(text.clone());
            document.add(at, &line).unwrap();
            if dice.roll(4) == 0 {
                document.prepare("gaps").unwrap();
                let mut fresh = parse(&text).unwrap();
                fresh.prepare("gaps").unwrap();
                let gaps = |document: &Document| {
                    let gaps = document.gaps(1000, 1000);
                    let mut missing: Vec<_> = gaps.missing.into_iter().map(|m| (m.thing, m.people, m.needs)).collect();
                    missing.sort();
                    (gaps.missing_count, missing, gaps.too_dear_count, gaps.too_dear)
                };
                assert_eq!(gaps(&document), gaps(&fresh), "round {round}\n{text}");
            }
        }
        []
    });
}

#[test]
fn a_diff_is_the_difference_of_two_documents() {
    let path = std::env::temp_dir().join(format!("needs-diff-{}", std::process::id()));
    let mut dice = Dice(23);
    let (mut met, mut lost, mut moved) = (0, 0, 0);
    for _ in 0..400 {
        let mut things =
            |most| (0..dice.roll(most)).map(|_| format!("t{}", dice.roll(7))).collect::<Vec<_>>().join(" ");
        let takes: Vec<String> = (0..14).map(|_| things(3)).collect();
        let gives: Vec<String> = (0..14).map(|_| things(3)).collect();
        let product = |i: usize, dice: &mut Dice| {
            format!("product p{i} by m takes {} gives {} t{} cost={}\n", takes[i], gives[i], dice.roll(7), dice.roll(9))
        };
        let mut text: String = (0..8).map(|i| product(i, &mut dice)).collect();
        for i in 8..14 {
            let budget = ["", "cost<=7"][dice.roll(2) as usize];
            text += &format!("need n{i} by w has {} wants {} t{} {budget}\n", takes[i], gives[i], dice.roll(7));
        }
        let more = match dice.roll(3) {
            0 => format!("retract p{} by m\n", dice.roll(8)),
            1 => format!("{}need new by w wants t1\n", product(8, &mut dice)),
            _ => product(8, &mut dice) + &product(9, &mut dice),
        };
        std::fs::write(&path, &text).unwrap();
        let mut store = lines::Store::with_keys(path.to_str().unwrap(), "none".into());
        let document: Document = store.suppose("diff", &more).unwrap();
        let mut said: Vec<_> = document.changed().into_iter().map(|c| (c.need, c.met, c.too_dear, c.lacks)).collect();
        said.sort();

        let plan = |text: &str, need: &str| {
            let document = parse(text).unwrap();
            let plan =
                |s: &Statement, _| document.plan(s).map(|plan| (plan.cost, s.budget.is_none_or(|b| plan.cost <= b)));
            document.get(need, plan)
        };
        let mut wanted = Vec::new();
        for need in (8..14).map(|i| format!("n{i}")).chain(["new".to_string()]) {
            let (before, after) = (plan(&text, &need), plan(&format!("{text}{more}"), &need));
            let cost = |plan: &Option<Result<(u64, bool), Vec<String>>>, fits: bool| match plan {
                Some(Ok((cost, is_met))) if *is_met == fits => Some(*cost),
                _ => None,
            };
            let lacks = |plan: &Option<Result<_, Vec<String>>>| match plan {
                Some(Err(lacking)) => lacking.iter().collect::<std::collections::BTreeSet<_>>().len(),
                _ => 0,
            };
            let both = [&before, &after].map(|plan| cost(plan, true));
            let dear = [&before, &after].map(|plan| cost(plan, false));
            let lack = [&before, &after].map(lacks);
            if both[0] != both[1] || dear[0] != dear[1] || lack[0] != lack[1] || before.is_none() && after.is_some() {
                met += usize::from(both[0].is_none() && both[1].is_some());
                lost += usize::from(both[0].is_some() && both[1].is_none());
                moved += usize::from(both[0].is_some() && both[1].is_some());
                wanted.push((need, both, dear, lack));
            }
        }
        wanted.sort();
        assert_eq!(said, wanted, "{text}{more}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(store.read().unwrap().get("new", |_, _| ()).is_none(), "nothing is kept");
    }
    std::fs::remove_file(path).unwrap();
    assert!(met > 50 && lost > 10 && moved > 10, "{met} {lost} {moved}");
}

#[test]
fn what_the_index_opens_is_what_a_full_scan_opens() {
    let [indexed, scanned, opened] = rounds(300, |_, dice| {
        let mut text: String = (0..800).map(|i| format!("need f{i} by f wants other{}\n", i % 9)).collect();
        for i in 0..6 {
            text += &format!("product s{i} by m gives t{i} cost={}\n", dice.roll(9));
        }
        let need = |dice: &mut Dice, name: String| {
            let limit = ["", "cost<=6", "cost<=12"][dice.roll(3) as usize];
            let (has, wants) = (things(dice, 1).join(" "), things(dice, 3).join(" "));
            format!("need {name} by w has {has} wants {wants} t{} {limit}\n", dice.roll(7))
        };
        text += &(0..30).map(|i| need(dice, format!("n{i}"))).collect::<String>();
        let mut document = parse("").unwrap();
        append(&mut document, &text);
        document.prepare("gaps").unwrap();
        let (mut counts, mut gone) = ([0; 3], Vec::new());
        for i in 1..13 {
            let product = format!("p{}", 1 + dice.roll(i));
            let line = match dice.roll(9) {
                0 => need(dice, format!("m{i}")),
                1 if document.get(&product, |_, _| ()).is_some() => format!("retract {product} by m\n"),
                2 => format!("retract s{} by m\n", dice.roll(6)),
                3 => format!("complaint c{i} by w about s{}\n", dice.roll(6)),
                4 if document.get(&format!("c{}", i - 1), |_, _| ()).is_some() => format!("retract c{} by w\n", i - 1),
                5 => {
                    format!("product l{i} by m takes t0 gives t1 cost=0\nproduct r{i} by m takes t1 gives t0 cost=0\n")
                }
                _ => {
                    let (takes, gives) = (things(dice, 2).join(" "), things(dice, 2).join(" "));
                    let last = dice.roll(7);
                    format!("product p{i} by m takes {takes} gives {gives} t{last} cost={}\n", dice.roll(9))
                }
            };
            gone.push(line.clone());
            append(&mut document, &line);
            let (candidates, open, all, _) = document.opened();
            assert_eq!(open, all, "{gone:?}");
            document.prepare("gaps").unwrap();
            let Text::Memory(text) = document.text() else { unreachable!() };
            let mut fresh = parse(&text.clone()).unwrap();
            fresh.prepare("gaps").unwrap();
            assert_eq!(document.known(), fresh.known(), "{gone:?}");
            counts[usize::from(candidates.is_none())] += 1;
            counts[2] += open.len() as u64;
        }
        counts
    });
    assert!(indexed > 1000 && scanned > 100 && opened > 1000, "{indexed} {scanned} {opened}");
}

#[test]
fn every_move_between_states_is_told_for_one_and_many_needs() {
    let path = std::env::temp_dir().join(format!("needs-moves-{}", std::process::id()));
    let path = path.to_str().unwrap();
    for many in [0, 511] {
        for before in [None, Some(10), Some(5)] {
            for after in [None, Some(6), Some(4)] {
                let mut text = String::from("need n by ann wants a b cost<=5\nproduct free by bob gives b\n");
                text += &(0..many).map(|i| format!("need z{i} by zed wants z\n")).collect::<String>();
                let mut more = String::new();
                if let Some(cost) = before {
                    text += &format!("product old by bob gives a cost={cost}\n");
                    more += "retract old by bob\n";
                }
                match after {
                    Some(cost) => more += &format!("product new by bob gives a cost={cost}\n"),
                    None => more += "retract free by bob\n",
                }
                std::fs::write(path, &text).unwrap();
                let mut store = Store::with_keys(path, "none".into());
                let said = ask(&mut store, "diff", &more).unwrap();
                assert_eq!(std::fs::read_to_string(path).unwrap(), text);
                let wanted = match (before, after) {
                    (None, None) => "farther (count 1, first [(lacks 2, need n)])",
                    (Some(10), None) => "farther (count 1, first [(cost 10, lacks 2, need n)])",
                    (Some(_), None) => "loses (count 1, first [(cost 5, need n)])",
                    (None, Some(6)) => "too_dear (count 1, first [(budget 5, cost 6, need n)])",
                    (Some(10), Some(6)) => "too_dear (count 1, first [(budget 5, cost 6, need n, was 10)])",
                    (Some(_), Some(6)) => {
                        "loses (count 1, first [(cost 5, need n)]), too_dear (count 1, first [(budget 5, cost 6, need n)])"
                    }
                    (Some(5), Some(_)) => "cheaper (count 1, first [(need n, now 4, was 5)]), saves 1",
                    (_, Some(_)) => "meets (count 1, first [(budget 5, cost 4, need n)])",
                };
                assert_eq!(said, wanted, "{text}{more}");
                store.add(&more).unwrap();
                let fresh = ask(&mut Store::with_keys(path, "none".into()), "gaps", "").unwrap();
                assert_eq!(ask(&mut store, "gaps", "").unwrap(), fresh);
            }
        }
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn held_bundle_diff_append_and_reopen_agree() {
    let path = std::env::temp_dir().join(format!("needs-held-{}", std::process::id()));
    let base = "product one by bob gives a cost=4\nproduct two by eve gives b cost=4\n\
                need n by ann has raw wants a b cost<=8\nneed m by ed has other wants a b cost<=8\n";
    std::fs::write(&path, base).unwrap();
    let open = || Store::<Document>::with_keys(path.to_str().unwrap(), "none".into());
    let mut store = open();
    let cost = |doc: &Document, name| doc.get(name, |need, _| doc.plan(need).unwrap().cost).unwrap();
    for (line, before, after) in [("product both by cy takes raw gives a b cost=6", 8, 6), ("retract both by cy", 6, 8)]
    {
        let diff = store.suppose("diff", line).unwrap();
        assert_eq!(diff.changed().len(), 1);
        assert_eq!(diff.changed()[0].met, [Some(before), Some(after)]);
        assert_eq!(cost(store.read().unwrap(), "n"), before);
        store.add(line).unwrap();
        for doc in [store.read().unwrap(), open().read().unwrap()] {
            assert_eq!(cost(doc, "n"), after);
            assert_eq!(cost(doc, "m"), 8);
        }
    }
    std::fs::remove_file(path).unwrap();
}
