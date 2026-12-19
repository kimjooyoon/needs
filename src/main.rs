//! `needs`: asks questions of a document in the Needs Language, and adds to it.

mod ask;
mod lang;
mod market;
mod mcp;
#[rustfmt::skip]
mod names;
mod store;
mod table;
#[cfg(test)]
mod tests;
mod text;

use std::process::ExitCode;

use ask::QUESTIONS;
use lang::Document;
use store::Store;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match run(&args) {
        Ok(answer) => {
            if !answer.is_empty() {
                println!("{answer}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn help() -> String {
    let mut help = String::from("needs FILE QUESTION [ARGUMENT]\n\n");
    for question in QUESTIONS {
        let call = format!("{} {}", question.name, question.argument.unwrap_or("").to_uppercase());
        help += &format!("  {call:16} {}\n", question.help);
    }
    help + "  add STATEMENT    check one more line, and write it at the end of the file\n  mcp              serve all of this to an agent, over standard input and output\n\nAnswers are JSON. src/lang.rs describes the language."
}

fn run(args: &[&str]) -> Result<String, String> {
    match args {
        [file, "mcp"] => mcp::serve(file).map(|()| String::new()),
        [file, "add", line @ ..] if !line.is_empty() => add(&mut Store::new(file), &line.join(" ")),
        [file, question, argument @ ..] => answer(Store::new(file).read()?, question, &argument.join(" ")),
        _ => Ok(help()),
    }
}

/// Answers one of the [`QUESTIONS`].
fn answer(document: &Document, name: &str, argument: &str) -> Result<String, String> {
    let question = QUESTIONS.iter().find(|q| q.name == name).ok_or(format!("no question {name}\n\n{}", help()))?;
    if let Some(wanted) = question.argument.filter(|_| argument.is_empty()) {
        return Err(format!("{name} needs a {wanted}"));
    }
    Ok((question.answer)(document, argument)?.to_string())
}

fn add(store: &mut Store, line: &str) -> Result<String, String> {
    store.add(line)?;
    Ok("{\"added\":true}".into())
}
