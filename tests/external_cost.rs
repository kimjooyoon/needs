use std::fmt::Write;
use std::time::{Duration, Instant};

use lines::{Document as _, Text, Value, json};
use needs::{Document, TOOL};

const REQUESTS: usize = 2048;
const WARMUPS: usize = 5;
const SAMPLES: usize = 41;
const CHANGE: &str = "product z by dan gives part cost=7";

fn fixture() -> String {
    let mut rows =
        String::from("product x by ann gives part cost=8\nproduct y by bob takes part gives report cost=7\n");
    for i in 0..REQUESTS {
        let buyer = ["ann", "dan", "third"][i % 3];
        writeln!(rows, "need n{i} by {buyer} wants report cost<=15").unwrap();
    }
    rows
}

fn ready(rows: &str) -> Document {
    let mut doc = Document::new(Text::Memory(rows.to_owned()));
    let mut at = 0;
    for line in rows.lines() {
        doc.add(at, line).unwrap();
        at += line.len() as u64 + 1;
    }
    doc.prepare("gaps").unwrap();
    let Text::Memory(text) = doc.text() else { unreachable!() };
    writeln!(text, "{CHANGE}").unwrap();
    doc.add(at, CHANGE).unwrap();
    doc
}

fn percentiles(samples: &[[Duration; 3]], column: usize) -> Value {
    let mut times: Vec<_> = samples.iter().map(|row| row[column].as_nanos()).collect();
    times.sort_unstable();
    let at = |p: usize| times[(p * times.len()).div_ceil(100) - 1];
    json!({"p50":at(50), "p95":at(95)})
}

fn counts(value: &Value) -> Value {
    let cheaper = &value["cheaper"];
    assert_eq!(cheaper["count"], REQUESTS);
    assert_eq!(value["saves"], REQUESTS);
    let shown = cheaper["first"].as_array().unwrap().len();
    assert_eq!(shown, 50);
    let external = value.get("external_listed").map(|group| {
        let first = group["first"].as_array().unwrap();
        assert_eq!(first.len(), 50);
        assert_eq!(group["increased"], 683);
        assert_eq!(group["decreased"], 683);
        assert_eq!(group["unchanged"], 0);
        assert_eq!(group["net_saved"], 683);
        json!({
            "increased":group["increased"], "decreased":group["decreased"], "unchanged":group["unchanged"],
            "net_saved":group["net_saved"], "shown":first.len()
        })
    });
    json!({"cheaper":cheaper["count"], "shown":shown, "saves":value["saves"], "external_listed":external})
}

#[test]
#[ignore = "a measurement"]
fn external_listed_cost() {
    let rows = fixture();
    let question = TOOL.questions.iter().find(|q| q.name == "diff").unwrap();
    let mut samples = Vec::with_capacity(SAMPLES);
    let mut reference = None;
    for run in 0..WARMUPS + SAMPLES {
        let mut doc = ready(&rows);
        let start = Instant::now();
        doc.prepare("diff").unwrap();
        let split = Instant::now();
        let response = (question.answer)(&doc, CHANGE).unwrap();
        let end = Instant::now();
        if run >= WARMUPS {
            samples.push([split - start, end - split, end - start]);
        }
        if let Some(prior) = &reference {
            assert_eq!(prior, &response);
        } else {
            reference = Some(response);
        }
    }
    let value = reference.unwrap();
    let report = json!({
        "v":1, "requests":REQUESTS, "products":3, "warmups":WARMUPS, "samples":samples.len(),
        "prepare_ns":percentiles(&samples, 0), "render_ns":percentiles(&samples, 1),
        "paired_ns":percentiles(&samples, 2), "response_bytes":value.to_string().len(), "counts":counts(&value)
    });
    println!("{report}");
}
