//! `needs`: asks questions of a document in the Needs Language, and adds to it.

mod ask;
mod lang;
mod market;
#[rustfmt::skip]
mod names;
#[cfg(test)]
mod tests;

fn main() -> std::process::ExitCode {
    ask::TOOL.main()
}
