use super::*;

#[test]
#[ignore = "a measurement"]
fn the_time_of_gaps_and_diff() {
    let mut dice = Dice(11);
    for (name, kinds, chained, bundled, wanted, budget) in [
        ("met", 300, 50, 5, 3, 1_000),
        ("one", 300, 0, 0, 1, 5),
        ("one.chained", 300, 50, 5, 1, 8),
        ("many", 300, 0, 0, 3, 40),
        ("many.bundled", 300, 0, 50, 3, 40),
        ("many.chained", 300, 50, 5, 3, 50),
        ("many.tight", 300, 50, 50, 4, 30),
        ("hard", 40, 30, 100, 10, 45),
    ] {
        let mut text = String::new();
        for i in 0..2_000 {
            let takes = if dice.roll(100) < chained { format!("takes t{}", dice.roll(kinds)) } else { String::new() };
            let more = if dice.roll(100) < bundled { format!("t{}", dice.roll(kinds)) } else { String::new() };
            let gives = dice.roll(kinds);
            text += &format!("product p{i} by m{i} {takes} gives t{gives} {more} cost={}\n", 5 + dice.roll(60));
        }
        for i in 0..5_000 {
            let wants: Vec<_> = (0..wanted).map(|_| format!("t{}", dice.roll(kinds))).collect();
            text += &format!("need n{i} by w{i} wants {} cost<={budget}\n", wants.join(" "));
        }
        let more = "product new by m gives t7 t8 cost=4";
        let mut times = [Vec::new(), Vec::new()];
        for _ in 0..9 {
            let mut document = parse(&text).unwrap();
            let mut time = |document: &mut Document, at: usize, question: &str| {
                let start = std::time::Instant::now();
                document.prepare(question).unwrap();
                times[at].push(start.elapsed().as_secs_f64() * 1e3);
            };
            let looked = || LOOKED.each_ref().map(|count| count.swap(0, std::sync::atomic::Ordering::Relaxed));
            looked();
            time(&mut document, 0, "gaps");
            let [looks, given_up] = looked();
            let dear = document.gaps(0, 0).too_dear_count;
            *document.text() = Text::Memory(format!("{text}{more}\n"));
            document.add(text.len() as u64, more).unwrap();
            time(&mut document, 1, "diff");
            if times[1].len() == 9 {
                println!("measured {name}.looks {looks} looks");
                println!("measured {name}.given_up {given_up} needs");
                println!("answered {name} too dear, met by diff = {dear}, {}", document.changed().len());
            }
        }
        for (question, mut times) in ["gaps", "diff"].into_iter().zip(times) {
            times.sort_by(f64::total_cmp);
            println!("measured {name}.{question} {:.2} ms", times[0]);
        }
    }
}
