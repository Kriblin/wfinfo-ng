//! warframe.market integration: live prices, and the user's orders once sign-in is available.
//!
//! Third-party apps cannot sign in to warframe.market yet: `/auth/signin` is first-party only
//! and OAuth 2.0 registration is not open. Until then only the public endpoints are used.
//!
//! API reference: <https://docs.warframe.market/docs/api>.

pub mod client;
pub mod models;
pub mod service;

pub use client::MarketError;
pub use models::{
    DailyStatistic, Order, OrderPatch, OrderType, PriceHistory, PriceSummary, TopOrders,
};
pub use service::{
    Fetched, HISTORY_DAYS, HISTORY_MAX_AGE, HistoryEntry, MarketCommand, MarketHandle, MarketState,
    OrderRequest, PRICE_MAX_AGE, PriceEntry, SignInStatus,
};

const MARKET_ITEM_URL: &str = "https://warframe.market/items/";

/// The warframe.market slug of an item name, e.g. "Titania Prime Set" → `titania_prime_set`.
pub fn market_slug(item_name: &str) -> String {
    let cleaned: String = item_name
        .to_lowercase()
        .chars()
        .filter(|c| !matches!(c, '\'' | '&' | '(' | ')'))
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
    }
}
