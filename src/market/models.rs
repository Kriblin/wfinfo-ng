//! JSON models of the warframe.market v2 API.

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Serialize};

/// The envelope most v2 endpoints wrap their payload in.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Envelope<T> {
    #[serde(default)]
    pub api_version: Option<String>,
    pub data: Option<T>,
    #[serde(default)]
    pub error: Option<ApiError>,
}

/// A handled API error: request-level codes and field-level codes.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct ApiError {
    #[serde(default)]
    pub request: Vec<String>,
    #[serde(default)]
    pub inputs: BTreeMap<String, String>,
}

impl ApiError {
    pub fn is_unauthorized(&self) -> bool {
        self.request
            .iter()
            .any(|code| code == "app.errors.unauthorized")
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let request = self.request.iter().map(|code| short_code(code).to_string());
        let inputs = self
            .inputs
            .iter()
            .map(|(field, code)| format!("{field}: {}", short_code(code)));
        let parts: Vec<String> = request.chain(inputs).collect();
        if parts.is_empty() {
            f.write_str("unknown error")
        } else {
            f.write_str(&parts.join("; "))
        }
    }
}

/// `app.field.tooSmall` → `tooSmall`.
fn short_code(code: &str) -> &str {
    code.rsplit('.').next().unwrap_or(code)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OrderType {
    Sell,
    Buy,
}

impl OrderType {
    pub fn label(self) -> &'static str {
        match self {
            OrderType::Sell => "Sell",
            OrderType::Buy => "Buy",
        }
    }
}

/// A compact order, as returned by `GET /v2/orders/my` and the order endpoints.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    pub id: String,
    #[serde(rename = "type")]
    pub order_type: OrderType,
    pub platinum: u32,
    pub quantity: u32,
    #[serde(default)]
    pub per_trade: Option<u32>,
    #[serde(default)]
    pub rank: Option<u32>,
    #[serde(default)]
    pub subtype: Option<String>,
    pub visible: bool,
    /// Optional in the docs ("contextual"), so a missing id must not fail the whole list.
    #[serde(default)]
    pub item_id: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct ItemTranslation {
    pub name: String,
}

/// An entry of `GET /v2/items`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ItemSummary {
    pub id: String,
    pub slug: String,
    #[serde(default)]
    pub i18n: BTreeMap<String, ItemTranslation>,
}

impl ItemSummary {
    /// The English name, or the slug when the item has none.
    pub fn name(&self) -> &str {
        self.i18n
            .get("en")
            .map_or(self.slug.as_str(), |translation| translation.name.as_str())
    }
}

/// `GET /v2/item/{slug}`: the fields that decide what an order for the item needs.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemDetails {
    pub id: String,
    pub slug: String,
    #[serde(default)]
    pub i18n: BTreeMap<String, ItemTranslation>,
    #[serde(default)]
    pub max_rank: Option<u32>,
    #[serde(default)]
    pub bulk_tradable: bool,
    #[serde(default)]
    pub subtypes: Vec<String>,
    #[serde(default)]
    pub max_charges: Option<u32>,
    #[serde(default)]
    pub max_amber_stars: Option<u32>,
    #[serde(default)]
    pub max_cyan_stars: Option<u32>,
}

impl ItemDetails {
    pub fn summary(&self) -> ItemSummary {
        ItemSummary {
            id: self.id.clone(),
            slug: self.slug.clone(),
            i18n: self.i18n.clone(),
        }
    }
}

/// `GET /v2/orders/item/{slug}/top`: up to 5 sell and 5 buy orders of online users, best first.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct TopOrders {
    #[serde(default)]
    pub sell: Vec<TopOrder>,
    #[serde(default)]
    pub buy: Vec<TopOrder>,
}

impl TopOrders {
    /// The lowest asking price. The API ranks sell orders by platinum per trade; prime parts and
    /// sets trade one at a time, so the lowest `platinum` is the lowest price per item.
    pub fn best_sell(&self) -> Option<u32> {
        self.sell.iter().map(|order| order.platinum).min()
    }

    /// The highest offer.
    pub fn best_buy(&self) -> Option<u32> {
        self.buy.iter().map(|order| order.platinum).max()
    }
}

/// An order of another user. Only the fields shown in the app are read.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopOrder {
    pub platinum: u32,
    #[serde(default)]
    pub quantity: Option<u32>,
    #[serde(default)]
    pub user: Option<OrderUser>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderUser {
    #[serde(default)]
    pub ingame_name: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
}

/// Response of `GET /v1/items/{slug}/statistics`. The v1 API has no v2 envelope.
#[derive(Debug, Deserialize)]
pub struct ItemStatistics {
    pub payload: ItemStatisticsPayload,
}

#[derive(Debug, Deserialize)]
pub struct ItemStatisticsPayload {
    pub statistics_closed: ClosedStatistics,
}

/// Statistics of completed trades.
#[derive(Debug, Default, Deserialize)]
pub struct ClosedStatistics {
    /// One entry per day, oldest first.
    #[serde(rename = "90days", default)]
    pub days_90: Vec<DailyStatistic>,
}

/// Trade prices of one day.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct DailyStatistic {
    pub datetime: String,
    #[serde(default)]
    pub volume: u32,
    pub min_price: f32,
    pub max_price: f32,
    pub avg_price: f32,
    pub median: f32,
    /// Only set for rankable items: one entry per rank and day.
    #[serde(default)]
    pub mod_rank: Option<u32>,
}

impl DailyStatistic {
    /// `2026-12-12T00:00:00.000+00:00` → `2026-12-12`.
    pub fn date(&self) -> &str {
        self.datetime.get(..10).unwrap_or(&self.datetime)
    }
}

/// The daily trade statistics of the last days, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PriceHistory {
    pub days: Vec<DailyStatistic>,
}

/// Low, average, median and high over a [`PriceHistory`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PriceSummary {
    pub low: f32,
    /// Average price of all trades, weighted by each day's volume.
    pub average: f32,
    /// Median of the daily medians.
    pub median: f32,
    pub high: f32,
    pub volume: u32,
}

impl PriceHistory {
    /// The last `days` days of unranked trades.
    pub fn from_statistics(statistics: ItemStatistics, days: usize) -> Self {
        let mut entries: Vec<DailyStatistic> = statistics
            .payload
            .statistics_closed
            .days_90
            .into_iter()
            .filter(|day| day.mod_rank.unwrap_or(0) == 0)
            .collect();
        let start = entries.len().saturating_sub(days);
        Self {
            days: entries.split_off(start),
        }
    }

    pub fn summary(&self) -> Option<PriceSummary> {
        if self.days.is_empty() {
            return None;
        }
        let low = self
            .days
            .iter()
            .map(|day| day.min_price)
            .fold(f32::INFINITY, f32::min);
        let high = self
            .days
            .iter()
            .map(|day| day.max_price)
            .fold(f32::NEG_INFINITY, f32::max);
        let volume: u32 = self.days.iter().map(|day| day.volume).sum();
        let average = if volume > 0 {
            self.days
                .iter()
                .map(|day| day.avg_price * day.volume as f32)
                .sum::<f32>()
                / volume as f32
        } else {
            self.days.iter().map(|day| day.avg_price).sum::<f32>() / self.days.len() as f32
        };

        let mut medians: Vec<f32> = self.days.iter().map(|day| day.median).collect();
        medians.sort_by(f32::total_cmp);
        let middle = medians.len() / 2;
        let median = if medians.len().is_multiple_of(2) {
            (medians[middle - 1] + medians[middle]) / 2.0
        } else {
            medians[middle]
        };

        Some(PriceSummary {
            low,
            average,
            median,
            high,
            volume,
        })
    }
}

/// Body of `POST /v2/order`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NewOrder {
    pub item_id: String,
    #[serde(rename = "type")]
    pub order_type: OrderType,
    pub platinum: u32,
    pub quantity: u32,
    pub visible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_trade: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rank: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtype: Option<String>,
}

/// Body of `PATCH /v2/order/{id}`: only the fields that change.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub platinum: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantity: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub visible: Option<bool>,
}

impl OrderPatch {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn parses_my_orders_envelope() {
        let json = r#"{
            "apiVersion": "0.25.0",
            "data": [{
                "id": "o1",
                "type": "sell",
                "platinum": 45,
                "quantity": 2,
                "perTrade": 1,
                "visible": true,
                "itemId": "i1",
                "createdAt": "2026-12-01T10:00:00Z",
                "updatedAt": "2026-12-01T10:00:00Z",
                "unknownField": 1
            }],
            "error": null
        }"#;
        let envelope: Envelope<Vec<Order>> = serde_json::from_str(json).unwrap();
        let orders = envelope.data.unwrap();
        assert_eq!(orders.len(), 1);
        assert_eq!(orders[0].order_type, OrderType::Sell);
        assert_eq!(orders[0].platinum, 45);
        assert_eq!(orders[0].per_trade, Some(1));
        assert_eq!(orders[0].rank, None);
        assert!(envelope.error.is_none());
    }

    #[test]
    fn api_error_reads_as_short_codes() {
        let json = r#"{
            "apiVersion": "0.25.0",
            "data": null,
            "error": {
                "request": ["app.errors.unauthorized"],
                "inputs": { "platinum": "app.field.tooSmall" }
            }
        }"#;
        let envelope: Envelope<Order> = serde_json::from_str(json).unwrap();
        let error = envelope.error.unwrap();
        assert!(error.is_unauthorized());
        assert_eq!(error.to_string(), "unauthorized; platinum: tooSmall");
    }

    #[test]
    fn item_summary_uses_english_name() {
        let json = r#"{ "id": "i1", "slug": "titania_prime_set",
                        "i18n": { "en": { "name": "Titania Prime Set", "icon": "x.png" } } }"#;
        let item: ItemSummary = serde_json::from_str(json).unwrap();
        assert_eq!(item.name(), "Titania Prime Set");

        let item: ItemSummary =
            serde_json::from_str(r#"{ "id": "i2", "slug": "no_name" }"#).unwrap();
        assert_eq!(item.name(), "no_name");
    }

    #[test]
    fn parses_top_orders_and_best_prices() {
        let json = r#"{
            "apiVersion": "0.25.0",
            "data": {
                "sell": [
                    { "id": "s1", "type": "sell", "platinum": 48, "quantity": 1,
                      "user": { "ingameName": "Seller", "status": "ingame" } },
                    { "id": "s2", "type": "sell", "platinum": 45, "quantity": 3 }
                ],
                "buy": [
                    { "id": "b1", "type": "buy", "platinum": 35, "quantity": 1 },
                    { "id": "b2", "type": "buy", "platinum": 38, "quantity": 2 }
                ]
            },
            "error": null
        }"#;
        let top = serde_json::from_str::<Envelope<TopOrders>>(json)
            .unwrap()
            .data
            .unwrap();
        assert_eq!(top.best_sell(), Some(45));
        assert_eq!(top.best_buy(), Some(38));
        assert_eq!(
            top.sell[0]
                .user
                .as_ref()
                .and_then(|user| user.ingame_name.as_deref()),
            Some("Seller")
        );

        let empty = TopOrders::default();
        assert_eq!(empty.best_sell(), None);
        assert_eq!(empty.best_buy(), None);
    }

    fn day(date: &str, volume: u32, min: f32, max: f32, avg: f32, median: f32) -> Value {
        serde_json::json!({
            "datetime": format!("{date}T00:00:00.000+00:00"), "volume": volume,
            "min_price": min, "max_price": max, "avg_price": avg, "median": median,
            "open_price": avg, "closed_price": avg, "id": "x"
        })
    }

    #[test]
    fn price_history_keeps_last_days_and_summarizes() {
        let mut days: Vec<Value> = (1..=9)
            .map(|d| day(&format!("2026-12-{d:02}"), 1, 50.0, 60.0, 55.0, 55.0))
            .collect();
        // A ranked entry of an item with ranks is ignored.
        let mut ranked = day("2026-12-09", 100, 1.0, 900.0, 500.0, 500.0);
        ranked["mod_rank"] = serde_json::json!(10);
        days.push(ranked);
        days[8] = day("2026-12-09", 3, 40.0, 80.0, 63.0, 62.0);
        let json = serde_json::json!({
            "payload": { "statistics_closed": { "48hours": [], "90days": days } }
        });

        let statistics: ItemStatistics = serde_json::from_value(json).unwrap();
        let history = PriceHistory::from_statistics(statistics, 7);
        assert_eq!(history.days.len(), 7);
        assert_eq!(history.days[0].date(), "2026-12-03");
        assert_eq!(history.days[6].date(), "2026-12-09");

        let summary = history.summary().unwrap();
        assert_eq!(summary.low, 40.0);
        assert_eq!(summary.high, 80.0);
        assert_eq!(summary.volume, 9);
        // (6 × 55 + 3 × 63) / 9
        assert!((summary.average - 57.666_668).abs() < 0.001);
        assert_eq!(summary.median, 55.0);

        assert_eq!(PriceHistory::default().summary(), None);
    }

    #[test]
    fn price_summary_median_of_even_day_count() {
        let history = PriceHistory {
            days: [10.0, 30.0, 20.0, 40.0]
                .into_iter()
                .map(|median| {
                    serde_json::from_value(day("2026-12-01", 0, 1.0, 50.0, median, median)).unwrap()
                })
                .collect(),
        };
        let summary = history.summary().unwrap();
        assert_eq!(summary.median, 25.0);
        // No volume: plain mean of the daily averages.
        assert_eq!(summary.average, 25.0);
    }

    #[test]
    fn new_order_leaves_out_empty_fields() {
        let order = NewOrder {
            item_id: "i1".to_string(),
            order_type: OrderType::Sell,
            platinum: 40,
            quantity: 1,
            visible: false,
            per_trade: None,
            rank: Some(0),
            subtype: None,
        };
        let json = serde_json::to_value(&order).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "itemId": "i1", "type": "sell", "platinum": 40,
                "quantity": 1, "visible": false, "rank": 0
            })
        );
    }

    #[test]
    fn order_patch_only_sends_changes() {
        let patch = OrderPatch {
            platinum: Some(30),
            ..Default::default()
        };
        assert!(!patch.is_empty());
        assert_eq!(
            serde_json::to_value(&patch).unwrap(),
            serde_json::json!({ "platinum": 30 })
        );
        assert!(OrderPatch::default().is_empty());
    }
}
