//! `needs`: asks questions of a document in the Needs Language, and adds to it.

mod ask;
mod lang;
mod market;
mod mcp;
#[rustfmt::skip]
mod names;
#[cfg(test)]
mod tests;

use std::fs;
use std::io::Write;
use std::process::ExitCode;

use ask::QUESTIONS;
use lang::Document;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match run(&args) {
        Ok(answer) => {
            println!("{answer}");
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
        [file, "add", line @ ..] if !line.is_empty() => add(file, &line.join(" ")),
        [file, question, argument @ ..] => answer(&read(file)?, question, &argument.join(" ")),
        _ => Ok(help()),
    }
}

fn read(file: &str) -> Result<Document, String> {
    Document::parse(&fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?)
}

/// Answers one of the [`QUESTIONS`].
fn answer(document: &Document, name: &str, argument: &str) -> Result<String, String> {
    let question = QUESTIONS.iter().find(|q| q.name == name).ok_or(format!("no question {name}\n\n{}", help()))?;
    if let Some(wanted) = question.argument.filter(|_| argument.is_empty()) {
        return Err(format!("{name} needs a {wanted}"));
    }
    Ok((question.answer)(document, argument)?.to_string())
}

/// Adds a statement to the file, if the document stays right with it.
fn add(file: &str, line: &str) -> Result<String, String> {
    if line.contains(['\n', '\r']) {
        return Err("one statement is one line".into());
    }
    let failed = |e: std::io::Error| format!("{file}: {e}");
    let mut open = fs::OpenOptions::new().read(true).append(true).create(true).open(file).map_err(failed)?;
    // Two agents may write at once. The second waits, then checks against what the first wrote.
    open.lock().map_err(failed)?;
    let text = fs::read_to_string(file).map_err(failed)?;
    let mut document = Document::parse(&text)?;
    document.add(text.lines().count() + 1, line)?;
    let gap = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    open.write_all(format!("{gap}{line}\n").as_bytes()).map_err(failed)?;
    Ok("{\"added\":true}".into())
}
