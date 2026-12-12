//! Runs warframe.market requests on one background thread and shares the results with the UI.
//!
//! One worker handles the commands in order, which keeps the app under the API's rate limit
//! and keeps network calls off the UI thread.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, mpsc},
    thread,
    time::{Duration, Instant},
};

use eframe::egui;
use log::warn;

use super::{
    client::{MarketClient, MarketError},
    models::{ItemSummary, NewOrder, Order, OrderPatch, OrderType, TopOrders},
};

/// How long fetched prices are shown before they are requested again.
pub const PRICE_MAX_AGE: Duration = Duration::from_secs(5 * 60);

/// Third-party apps cannot sign in yet (warframe.market has not opened OAuth 2.0), so the status
/// stays `SignedOut` and the order commands are not used until sign-in is added.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum SignInStatus {
    #[default]
    SignedOut,
    SignedIn {
        ingame_name: Option<String>,
    },
}

/// Live prices of one item.
#[derive(Clone, Debug, PartialEq)]
pub enum PriceEntry {
    Loading,
    Loaded { top: TopOrders, fetched_at: Instant },
    Failed { error: String, fetched_at: Instant },
}

impl PriceEntry {
    /// Whether the entry should be requested again.
    fn is_stale(&self, now: Instant) -> bool {
        match self {
            PriceEntry::Loading => false,
            PriceEntry::Loaded { fetched_at, .. } | PriceEntry::Failed { fetched_at, .. } => {
                now.duration_since(*fetched_at) >= PRICE_MAX_AGE
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatusMessage {
    pub text: String,
    pub is_error: bool,
}

impl StatusMessage {
    fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: false,
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            is_error: true,
        }
    }
}

/// What the UI reads: live prices, sign-in status, the user's orders and an item name cache.
#[derive(Debug, Default)]
pub struct MarketState {
    pub status: SignInStatus,
    pub orders: Vec<Order>,
    /// Live prices by item slug.
    prices: HashMap<String, PriceEntry>,
    /// Items by id, filled once per session.
    items: HashMap<String, ItemSummary>,
    /// Item ids by slug.
    item_ids: HashMap<String, String>,
    pub busy: bool,
    pub message: Option<StatusMessage>,
}

impl MarketState {
    pub fn is_signed_in(&self) -> bool {
        matches!(self.status, SignInStatus::SignedIn { .. })
    }

    pub fn prices(&self, slug: &str) -> Option<&PriceEntry> {
        self.prices.get(slug)
    }

    /// Marks the slugs whose prices are missing or stale (or all with `force`) as loading and
    /// returns them.
    fn claim_price_requests(
        &mut self,
        slugs: impl IntoIterator<Item = String>,
        force: bool,
        now: Instant,
    ) -> Vec<String> {
        let mut claimed = Vec::new();
        for slug in slugs {
            let wanted = match self.prices.get(&slug) {
                None => true,
                Some(PriceEntry::Loading) => false,
                Some(entry) => force || entry.is_stale(now),
            };
            if wanted && !claimed.contains(&slug) {
                self.prices.insert(slug.clone(), PriceEntry::Loading);
                claimed.push(slug);
            }
        }
        claimed
    }

    pub fn item(&self, item_id: &str) -> Option<&ItemSummary> {
        self.items.get(item_id)
    }

    /// The item's English name, or its id while the item list is not loaded.
    pub fn item_name<'a>(&'a self, order: &'a Order) -> &'a str {
        self.item(&order.item_id)
            .map_or(order.item_id.as_str(), ItemSummary::name)
    }

    /// The user's sell orders for the item with this slug.
    pub fn sell_orders_for(&self, slug: &str) -> impl Iterator<Item = &Order> {
        let item_id = self.item_ids.get(slug);
        self.orders.iter().filter(move |order| {
            order.order_type == OrderType::Sell && Some(&order.item_id) == item_id
        })
    }

    fn add_items(&mut self, items: impl IntoIterator<Item = ItemSummary>) {
        for item in items {
            self.item_ids.insert(item.slug.clone(), item.id.clone());
            self.items.insert(item.id.clone(), item);
        }
    }

    fn sort_orders(&mut self) {
        let mut orders = std::mem::take(&mut self.orders);
        orders.sort_by(|a, b| {
            (a.order_type != OrderType::Sell, self.item_name(a))
                .cmp(&(b.order_type != OrderType::Sell, self.item_name(b)))
        });
        self.orders = orders;
    }

    fn signed_out(&mut self) {
        self.status = SignInStatus::SignedOut;
        self.orders.clear();
    }
}

/// An order to create for an item that is known by its slug.
#[derive(Clone, Debug, PartialEq)]
pub struct OrderRequest {
    pub slug: String,
    pub order_type: OrderType,
    pub platinum: u32,
    pub quantity: u32,
    pub visible: bool,
}

#[derive(Debug)]
pub enum MarketCommand {
    /// Fetches the top orders of these items. Send through [`MarketHandle::request_prices`].
    LoadPrices {
        slugs: Vec<String>,
    },
    SignOut,
    RefreshOrders,
    CreateOrder(OrderRequest),
    UpdateOrder {
        id: String,
        patch: OrderPatch,
    },
    DeleteOrder {
        id: String,
    },
}

/// Cheap to clone; every window that needs the market holds one.
#[derive(Clone)]
pub struct MarketHandle {
    sender: mpsc::Sender<MarketCommand>,
    state: Arc<Mutex<MarketState>>,
    repaint: Arc<Mutex<Option<egui::Context>>>,
}

impl MarketHandle {
    /// Starts the worker thread. Nothing is requested until the first command.
    pub fn spawn() -> Self {
        let (sender, receiver) = mpsc::channel();
        let state = Arc::new(Mutex::new(MarketState::default()));
        let repaint = Arc::new(Mutex::new(None));
        let worker = Worker {
            state: state.clone(),
            repaint: repaint.clone(),
        };
        thread::Builder::new()
            .name("warframe-market".to_string())
            .spawn(move || worker.run(receiver))
            .expect("failed to start the warframe.market worker thread");
        Self {
            sender,
            state,
            repaint,
        }
    }

    pub fn send(&self, ctx: &egui::Context, command: MarketCommand) {
        *lock(&self.repaint) = Some(ctx.clone());
        if self.sender.send(command).is_err() {
            lock(&self.state).message = Some(StatusMessage::error(
                "The warframe.market worker has stopped. Restart the app.",
            ));
        }
    }

    /// Fetches live prices for the slugs that have none yet or whose prices are older than
    /// [`PRICE_MAX_AGE`]. With `force`, fetches them again regardless of age.
    pub fn request_prices(
        &self,
        ctx: &egui::Context,
        slugs: impl IntoIterator<Item = String>,
        force: bool,
    ) {
        let slugs = lock(&self.state).claim_price_requests(slugs, force, Instant::now());
        if !slugs.is_empty() {
            self.send(ctx, MarketCommand::LoadPrices { slugs });
        }
    }

    pub fn read<R>(&self, read: impl FnOnce(&MarketState) -> R) -> R {
        read(&lock(&self.state))
    }
}

struct Worker {
    state: Arc<Mutex<MarketState>>,
    repaint: Arc<Mutex<Option<egui::Context>>>,
}

impl Worker {
    fn run(self, receiver: mpsc::Receiver<MarketCommand>) {
        let mut client = match MarketClient::new() {
            Ok(client) => client,
            Err(err) => {
                warn!("warframe.market client unavailable: {err}");
                self.update(|state| {
                    state.status = SignInStatus::SignedOut;
                    state.message = Some(StatusMessage::error(err.to_string()));
                });
                return;
            }
        };

        for command in receiver {
            self.update(|state| state.busy = true);
            let result = self.execute(&mut client, command);
            self.update(|state| {
                state.busy = false;
                if let Err(err) = result {
                    if matches!(err, MarketError::Unauthorized) {
                        client.set_token(None);
                        state.signed_out();
                    }
                    state.message = Some(StatusMessage::error(err.to_string()));
                }
            });
        }
    }

    fn execute(
        &self,
        client: &mut MarketClient,
        command: MarketCommand,
    ) -> Result<(), MarketError> {
        match command {
            MarketCommand::LoadPrices { slugs } => {
                for slug in slugs {
                    let entry = match client.top_orders(&slug) {
                        Ok(top) => PriceEntry::Loaded {
                            top,
                            fetched_at: Instant::now(),
                        },
                        Err(err) => {
                            warn!("Could not load warframe.market prices of {slug}: {err}");
                            PriceEntry::Failed {
                                error: err.to_string(),
                                fetched_at: Instant::now(),
                            }
                        }
                    };
                    self.update(|state| {
                        state.prices.insert(slug, entry);
                    });
                }
                Ok(())
            }
            MarketCommand::SignOut => {
                // Signing out locally must work even when the server can't be reached.
                if let Err(err) = client.sign_out() {
                    warn!("Could not end the warframe.market session on the server: {err}");
                }
                client.set_token(None);
                self.update(|state| {
                    state.signed_out();
                    state.message = Some(StatusMessage::info("Signed out"));
                });
                Ok(())
            }
            MarketCommand::RefreshOrders => self.refresh_orders(client),
            MarketCommand::CreateOrder(request) => self.create_order(client, request),
            MarketCommand::UpdateOrder { id, patch } => {
                if patch.is_empty() {
                    return Ok(());
                }
                let order = client.update_order(&id, &patch)?;
                self.update(|state| {
                    if let Some(existing) = state.orders.iter_mut().find(|o| o.id == order.id) {
                        *existing = order;
                    }
                    state.message = Some(StatusMessage::info("Order updated"));
                });
                Ok(())
            }
            MarketCommand::DeleteOrder { id } => {
                client.delete_order(&id)?;
                self.update(|state| {
                    state.orders.retain(|order| order.id != id);
                    state.message = Some(StatusMessage::info("Order deleted"));
                });
                Ok(())
            }
        }
    }

    fn refresh_orders(&self, client: &mut MarketClient) -> Result<(), MarketError> {
        if self.read(|state| state.items.is_empty()) {
            let items = client.items()?;
            self.update(|state| state.add_items(items));
        }
        let orders = client.my_orders()?;
        self.update(|state| {
            state.orders = orders;
            state.sort_orders();
        });
        Ok(())
    }

    fn create_order(
        &self,
        client: &mut MarketClient,
        request: OrderRequest,
    ) -> Result<(), MarketError> {
        let item = client.item(&request.slug)?;
        if !item.subtypes.is_empty()
            || item.max_charges.is_some()
            || item.max_amber_stars.is_some()
            || item.max_cyan_stars.is_some()
        {
            return Err(MarketError::Parse(format!(
                "orders for {} need options this app does not support yet; \
                 create them on warframe.market",
                request.slug
            )));
        }

        let order = NewOrder {
            item_id: item.id.clone(),
            order_type: request.order_type,
            platinum: request.platinum,
            quantity: request.quantity,
            visible: request.visible,
            // Prime parts trade one at a time and unranked.
            per_trade: item.bulk_tradable.then_some(1),
            rank: item.max_rank.map(|_| 0),
            subtype: None,
        };
        let created = client.create_order(&order)?;
        let summary = item.summary();
        let message = format!(
            "Created {} order: {} × {} for {}p",
            created.order_type.label().to_lowercase(),
            summary.name(),
            created.quantity,
            created.platinum
        );
        self.update(|state| {
            state.add_items([summary]);
            state.orders.push(created);
            state.sort_orders();
            state.message = Some(StatusMessage::info(message));
        });
        Ok(())
    }

    fn read<R>(&self, read: impl FnOnce(&MarketState) -> R) -> R {
        read(&lock(&self.state))
    }

    fn update(&self, update: impl FnOnce(&mut MarketState)) {
        update(&mut lock(&self.state));
        if let Some(ctx) = lock(&self.repaint).as_ref() {
            ctx.request_repaint();
        }
    }
}

/// A poisoned lock only means a panic elsewhere; the state itself is still usable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, slug: &str, name: &str) -> ItemSummary {
        serde_json::from_value(serde_json::json!({
            "id": id, "slug": slug, "i18n": { "en": { "name": name } }
        }))
        .unwrap()
    }

    fn order(id: &str, item_id: &str, order_type: OrderType) -> Order {
        Order {
            id: id.to_string(),
            order_type,
            platinum: 10,
            quantity: 1,
            per_trade: None,
            rank: None,
            subtype: None,
            visible: true,
            item_id: item_id.to_string(),
            created_at: None,
            updated_at: None,
        }
    }

    #[test]
    fn item_cache_resolves_names_and_slugs() {
        let mut state = MarketState::default();
        state.add_items([
            item("a", "titania_prime_set", "Titania Prime Set"),
            item("b", "akjagara_prime_receiver", "Akjagara Prime Receiver"),
        ]);
        state.orders = vec![
            order("1", "a", OrderType::Sell),
            order("2", "a", OrderType::Buy),
            order("3", "b", OrderType::Sell),
            order("4", "unknown", OrderType::Sell),
        ];

        assert_eq!(state.item_name(&state.orders[0]), "Titania Prime Set");
        assert_eq!(state.item_name(&state.orders[3]), "unknown");

        let ids: Vec<&str> = state
            .sell_orders_for("titania_prime_set")
            .map(|order| order.id.as_str())
            .collect();
        assert_eq!(ids, vec!["1"]);
        assert_eq!(state.sell_orders_for("missing_slug").count(), 0);
    }

    #[test]
    fn price_requests_skip_fresh_and_loading_entries() {
        let mut state = MarketState::default();
        let now = Instant::now();
        let slugs = || ["a".to_string(), "b".to_string(), "a".to_string()];

        assert_eq!(state.claim_price_requests(slugs(), false, now), ["a", "b"]);
        // Both are loading now.
        assert!(state.claim_price_requests(slugs(), true, now).is_empty());

        state.prices.insert(
            "a".to_string(),
            PriceEntry::Loaded {
                top: TopOrders::default(),
                fetched_at: now,
            },
        );
        assert!(state.claim_price_requests(slugs(), false, now).is_empty());
        assert_eq!(
            state.claim_price_requests(slugs(), false, now + PRICE_MAX_AGE),
            ["a"]
        );

        state.prices.insert(
            "a".to_string(),
            PriceEntry::Failed {
                error: "offline".to_string(),
                fetched_at: now,
            },
        );
        assert_eq!(state.claim_price_requests(slugs(), true, now), ["a"]);
    }

    #[test]
    fn orders_sort_sell_first_then_by_name() {
        let mut state = MarketState::default();
        state.add_items([item("a", "b_item", "B item"), item("b", "a_item", "A item")]);
        state.orders = vec![
            order("1", "a", OrderType::Buy),
            order("2", "a", OrderType::Sell),
            order("3", "b", OrderType::Sell),
        ];
        state.sort_orders();
        let ids: Vec<&str> = state.orders.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(ids, vec!["3", "2", "1"]);
    }
}
