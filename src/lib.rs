mod ask;
mod demand;
mod lang;
mod market;
#[rustfmt::skip]
mod names;
#[cfg(test)]
mod tests;

pub use ask::{
    Held, Known, PricedOffers, TOOL, names, offers, offers_at_least, priced_offers, priced_offers_scoped,
    priced_offers_with,
};
pub use lang::{Document, Statement};
pub use lines::{Signer, records::Pins};

pub type Records = lines::records::Records<Document>;

pub fn main() -> std::process::ExitCode {
    ask::TOOL.main()
}
