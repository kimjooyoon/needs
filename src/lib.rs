//! `needs`: asks questions of a document in the Needs Language, and adds to it.

mod ask;
mod demand;
mod lang;
mod market;
#[rustfmt::skip]
mod names;
#[cfg(test)]
mod tests;

pub use ask::{Held, Known, TOOL, names, offers};
pub use lang::{Document, Statement};

/// One answer of the tool, for programs.
pub fn ask(file: &str, tool: &str, argument: &str) -> Result<String, String> {
    ask::TOOL.ask(&mut lines::Store::new(file), tool, argument)
}

pub fn main() -> std::process::ExitCode {
    ask::TOOL.main()
}
