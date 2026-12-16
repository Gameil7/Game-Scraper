/// A supported game store.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Store {
    Steam,
    DlSite,
    Itch,
}

impl Store {
    /// Human readable store name.
    pub fn name(self) -> &'static str {
        match self {
            Store::Steam => "Steam",
            Store::DlSite => "DLsite",
            Store::Itch => "itch.io",
        }
    }
}
