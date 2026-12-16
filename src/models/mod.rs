//! Shared data models. Nothing in here depends on the UI or the network.

mod activity;
mod date;
mod game;
mod session;
mod store;

pub use activity::{Step, StepState};
pub use date::iso_date;
pub use game::GameInfo;
// Used by the store scrapers added in later stages.
#[allow(unused_imports)]
pub use game::Rating;
pub use session::{Phase, ScrapeSession};
pub use store::Store;
