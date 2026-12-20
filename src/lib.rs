//! `needs`: asks questions of a document in the Needs Language, and adds to it.

mod ask;
mod demand;
mod lang;
mod market;
#[rustfmt::skip]
mod names;
#[cfg(test)]
mod tests;

pub use ask::{Held, Known, TOOL, names, offers, offers_at_least};
pub use lang::{Document, Statement};

pub fn main() -> std::process::ExitCode {
    ask::TOOL.main()
}
