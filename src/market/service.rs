//! Runs warframe.market requests on one background thread and shares the results with the UI.
//!
//! One worker handles the commands in order, which keeps the app under the API's rate limit
//! and keeps network calls off the UI thread.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, mpsc},
    thread,
    time::{Duration, Instant},
};

use eframe::egui;
use log::{error, warn};

use crate::config::MarketPlatform;

use super::{
    client::{MarketClient, MarketError},
    models::{ItemSummary, NewOrder, Order, OrderPatch, OrderType, PriceHistory, TopOrders},
};

/// How long fetched live prices are shown before they are requested again.
pub const PRICE_MAX_AGE: Duration = Duration::from_secs(5 * 60);
/// The history has one entry per day, so it changes slowly.
pub const HISTORY_MAX_AGE: Duration = Duration::from_secs(60 * 60);
/// Days of trade history shown in the price graph.
pub const HISTORY_DAYS: usize = 7;

/// Third-party apps cannot sign in yet (warframe.market has not opened OAuth 2.0), so the status
/// stays `SignedOut` and the order commands are not used until sign-in is added.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum SignInStatus {
    #[default]
    SignedOut,
    #[expect(dead_code, reason = "set once warframe.market opens OAuth sign-in")]
    SignedIn { ingame_name: Option<String> },
}

/// Data of one item fetched in the background.
#[derive(Clone, Debug, PartialEq)]
pub enum Fetched<T> {
    Loading,
    Loaded { value: T, fetched_at: Instant },
    Failed { error: String, fetched_at: Instant },
}

/// Live top-order prices of one item.
pub type PriceEntry = Fetched<TopOrders>;
/// Trade history of one item.
pub type HistoryEntry = Fetched<PriceHistory>;

impl<T> Fetched<T> {
    fn from_result(result: Result<T, MarketError>, what: &str, slug: &str) -> Self {
        let fetched_at = Instant::now();
        match result {
            Ok(value) => Fetched::Loaded { value, fetched_at },
            Err(err) => {
                warn!("Could not load warframe.market {what} of {slug}: {err}");
                Fetched::Failed {
                    error: err.to_string(),
                    fetched_at,
                }
            }
        }
    }

    /// Whether the entry should be requested again.
    fn is_stale(&self, now: Instant, max_age: Duration) -> bool {
        match self {
            Fetched::Loading => false,
            Fetched::Loaded { fetched_at, .. } | Fetched::Failed { fetched_at, .. } => {
                now.duration_since(*fetched_at) >= max_age
            }
        }
    }
}

/// True when `slug` is no longer shown. Its queued request is then dropped, and its `Loading`
/// entry removed so the item is requested again when it is shown next time.
fn release_unshown<T>(
    shown: &HashSet<String>,
    entries: &mut HashMap<String, Fetched<T>>,
    slug: &str,
) -> bool {
    if shown.contains(slug) {
        return false;
    }
    if matches!(entries.get(slug), Some(Fetched::Loading)) {
        entries.remove(slug);
    }
    true
}

/// Marks the slugs whose entries are missing or older than `max_age` (or all with `force`) as
/// loading and returns them. Entries that are loading are never requested twice.
fn claim<T>(
    entries: &mut HashMap<String, Fetched<T>>,
    slugs: impl IntoIterator<Item = String>,
    force: bool,
    now: Instant,
    max_age: Duration,
) -> Vec<String> {
    let mut claimed = Vec::new();
    for slug in slugs {
        let wanted = match entries.get(&slug) {
            None => true,
            Some(Fetched::Loading) => false,
            Some(entry) => force || entry.is_stale(now, max_age),
        };
        if wanted && !claimed.contains(&slug) {
            entries.insert(slug.clone(), Fetched::Loading);
            claimed.push(slug);
        }
    }
    claimed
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
    /// Trade history by item slug.
    history: HashMap<String, HistoryEntry>,
    /// Items whose prices / history are on screen. Queued requests for other items are dropped,
    /// so clicking through many sets does not leave a backlog of requests nobody looks at.
    shown_prices: HashSet<String>,
    shown_history: HashSet<String>,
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

    pub fn history(&self, slug: &str) -> Option<&HistoryEntry> {
        self.history.get(slug)
    }

    pub fn item(&self, item_id: &str) -> Option<&ItemSummary> {
        self.items.get(item_id)
    }

    /// The item's English name, or its id while the item list is not loaded.
    pub fn item_name<'a>(&'a self, order: &'a Order) -> &'a str {
        let item_id = order.item_id.as_deref().unwrap_or("unknown item");
        self.item(item_id).map_or(item_id, ItemSummary::name)
    }

    /// The user's sell orders for the item with this slug.
    pub fn sell_orders_for(&self, slug: &str) -> impl Iterator<Item = &Order> {
        let item_id = self.item_ids.get(slug);
        self.orders.iter().filter(move |order| {
            order.order_type == OrderType::Sell && order.item_id.as_ref() == item_id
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
    /// Fetches the trade history of these items. Send through [`MarketHandle::request_history`].
    LoadHistory {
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
    /// Starts the worker thread. Nothing is requested until the first command. Prices and orders
    /// are those of `platform`, plus crossplay orders from other platforms with `crossplay`.
    ///
    /// If the thread cannot be started, the handle reports that in its status message; commands
    /// then fail the same way as after the worker stopped.
    pub fn spawn(platform: MarketPlatform, crossplay: bool) -> Self {
        let (sender, receiver) = mpsc::channel();
        let state = Arc::new(Mutex::new(MarketState::default()));
        let repaint = Arc::new(Mutex::new(None));
        let worker = Worker {
            state: Arc::clone(&state),
            repaint: Arc::clone(&repaint),
            platform,
            crossplay,
        };
        // On failure the closure, and with it the receiver, is dropped, so `send` reports it.
        if let Err(err) = thread::Builder::new()
            .name("warframe-market".to_string())
            .spawn(move || worker.run(receiver))
        {
            error!("Failed to start the warframe.market worker thread: {err}");
            lock(&state).message = Some(StatusMessage::error(format!(
                "Could not start the warframe.market worker: {err}"
            )));
        }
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
        let slugs: Vec<String> = slugs.into_iter().collect();
        let claimed = {
            let mut state = lock(&self.state);
            state.shown_prices = slugs.iter().cloned().collect();
            claim(
                &mut state.prices,
                slugs,
                force,
                Instant::now(),
                PRICE_MAX_AGE,
            )
        };
        if !claimed.is_empty() {
            self.send(ctx, MarketCommand::LoadPrices { slugs: claimed });
        }
    }

    /// Fetches the [`HISTORY_DAYS`]-day trade history of the item if it has none yet or it is
    /// older than [`HISTORY_MAX_AGE`]. With `force`, fetches it again regardless of age.
    pub fn request_history(&self, ctx: &egui::Context, slug: String, force: bool) {
        let claimed = {
            let mut state = lock(&self.state);
            state.shown_history = HashSet::from([slug.clone()]);
            claim(
                &mut state.history,
                [slug],
                force,
                Instant::now(),
                HISTORY_MAX_AGE,
            )
        };
        if !claimed.is_empty() {
            self.send(ctx, MarketCommand::LoadHistory { slugs: claimed });
        }
    }

    pub fn read<R>(&self, read: impl FnOnce(&MarketState) -> R) -> R {
        read(&lock(&self.state))
    }
}

struct Worker {
    state: Arc<Mutex<MarketState>>,
    repaint: Arc<Mutex<Option<egui::Context>>>,
    platform: MarketPlatform,
    crossplay: bool,
}

impl Worker {
    fn run(self, receiver: mpsc::Receiver<MarketCommand>) {
        let mut client = match MarketClient::new(self.platform, self.crossplay) {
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
                    if self.with_state(|s| release_unshown(&s.shown_prices, &mut s.prices, &slug)) {
                        continue;
                    }
                    let entry = Fetched::from_result(client.top_orders(&slug), "prices", &slug);
                    self.update(|state| {
                        state.prices.insert(slug, entry);
                    });
                }
                Ok(())
            }
            MarketCommand::LoadHistory { slugs } => {
                for slug in slugs {
                    if self.with_state(|s| release_unshown(&s.shown_history, &mut s.history, &slug))
                    {
                        continue;
                    }
                    let entry = Fetched::from_result(
                        client.price_history(&slug, HISTORY_DAYS),
                        "price history",
                        &slug,
                    );
                    self.update(|state| {
                        state.history.insert(slug, entry);
                    });
                }
                Ok(())
            }
            MarketCommand::SignOut => {
                // Only forgets the token: the documented `/auth/signout` is for first-party
                // clients. Ending the session on the server follows the OAuth docs once open.
                client.set_token(None);
                self.update(|state| {
                    state.signed_out();
                    state.message = Some(StatusMessage::info("Signed out"));
                });
                Ok(())
            }
            MarketCommand::RefreshOrders => self.refresh_orders(client),
            MarketCommand::CreateOrder(request) => self.create_order(client, &request),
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
        request: &OrderRequest,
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

    /// Changes the state without asking the UI to repaint.
    fn with_state<R>(&self, change: impl FnOnce(&mut MarketState) -> R) -> R {
        change(&mut lock(&self.state))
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
        .unwrap_or_else(std::sync::PoisonError::into_inner)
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
            item_id: Some(item_id.to_string()),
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
    fn requests_skip_fresh_and_loading_entries() {
        let mut prices: HashMap<String, PriceEntry> = HashMap::new();
        let now = Instant::now();
        let slugs = || ["a".to_string(), "b".to_string(), "a".to_string()];
        let claim_at = |prices: &mut HashMap<_, _>, force, at| {
            claim(prices, slugs(), force, at, PRICE_MAX_AGE)
        };

        assert_eq!(claim_at(&mut prices, false, now), ["a", "b"]);
        // Both are loading now.
        assert!(claim_at(&mut prices, true, now).is_empty());

        prices.insert(
            "a".to_string(),
            Fetched::Loaded {
                value: TopOrders::default(),
                fetched_at: now,
            },
        );
        assert!(claim_at(&mut prices, false, now).is_empty());
        assert_eq!(claim_at(&mut prices, false, now + PRICE_MAX_AGE), ["a"]);

        prices.insert(
            "a".to_string(),
            Fetched::Failed {
                error: "offline".to_string(),
                fetched_at: now,
            },
        );
        assert_eq!(claim_at(&mut prices, true, now), ["a"]);
    }

    #[test]
    fn requests_for_items_no_longer_shown_are_dropped() {
        let mut prices: HashMap<String, PriceEntry> = HashMap::new();
        let shown = HashSet::from(["b".to_string()]);
        prices.insert("a".to_string(), Fetched::Loading);
        prices.insert("b".to_string(), Fetched::Loading);

        assert!(release_unshown(&shown, &mut prices, "a"));
        assert!(!prices.contains_key("a"), "requested again when shown");
        assert!(!release_unshown(&shown, &mut prices, "b"));
        assert!(matches!(prices.get("b"), Some(Fetched::Loading)));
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
