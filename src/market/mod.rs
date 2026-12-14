//! warframe.market integration: live prices, and the user's orders once sign-in is available.
//!
//! Third-party apps cannot sign in to warframe.market yet: `/auth/signin` is first-party only
//! and OAuth 2.0 registration is not open. Until then only the public endpoints are used.
//!
//! API reference: <https://docs.warframe.market/docs/api>.

pub mod client;
pub mod models;
pub mod service;

pub use models::{DailyStatistic, Order, OrderPatch, OrderType};
pub use service::{
    Fetched, HISTORY_DAYS, HistoryEntry, MarketCommand, MarketHandle, OrderRequest, PriceEntry,
    SignInStatus,
};

const MARKET_ITEM_URL: &str = "https://warframe.market/items/";

/// The warframe.market slug of an item name, e.g. "Titania Prime Set" → `titania_prime_set`.
pub fn market_slug(item_name: &str) -> String {
    // warframe.market spells "&" out, e.g. "Cobra & Crane Prime Set" → `cobra_and_crane_prime_set`.
    let cleaned: String = item_name
        .to_lowercase()
        .replace('&', " and ")
        .chars()
        .filter(|c| !matches!(c, '\'' | '(' | ')'))
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join("_")
}

/// The warframe.market page of an item.
pub fn market_url(item_name: &str) -> String {
    format!("{MARKET_ITEM_URL}{}", market_slug(item_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn market_url_uses_warframe_market_slugs() {
        assert_eq!(
            market_url("Titania Prime Set"),
            "https://warframe.market/items/titania_prime_set"
        );
        assert_eq!(
            market_url("Titania Prime Systems Blueprint"),
            "https://warframe.market/items/titania_prime_systems_blueprint"
        );
        assert_eq!(
            market_slug("Akjagara Prime Receiver"),
            "akjagara_prime_receiver"
        );
        assert_eq!(
            market_slug("Cobra & Crane Prime Set"),
            "cobra_and_crane_prime_set"
        );
        assert_eq!(
            market_slug("Silva & Aegis Prime Blade"),
            "silva_and_aegis_prime_blade"
        );
    }
}
