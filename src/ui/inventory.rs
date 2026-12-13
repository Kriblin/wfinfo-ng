use std::{collections::HashMap, sync::Arc};

use eframe::egui;

use crate::{
    database::{Database, PrimeSet},
    inventory::Inventory,
    market::{
        DailyStatistic, Fetched, HISTORY_DAYS, HistoryEntry, MarketCommand, MarketHandle,
        OrderRequest, OrderType, PriceEntry, market_slug, market_url, service::StatusMessage,
    },
    models::item::EquipmentType,
    ui::state::InventoryState,
};

/// Width of one set card in the grid view, including its frame.
const CARD_WIDTH: f32 = 230.0;
/// Inner margin plus stroke on both sides of a card frame.
const CARD_CHROME: f32 = 18.0;
const READY_COLOR: egui::Color32 = egui::Color32::from_rgb(0, 200, 255);
const MAX_PLATINUM: u32 = 900_000;
const MAX_QUANTITY: u32 = 9_999;

/// Window for tracking owned prime parts and mastered sets.
pub struct InventoryApp {
    database: Arc<Database>,
    inventory: InventoryState,
    market: MarketHandle,
    filter: InventoryFilter,
    view: ViewMode,
    /// Name of the set shown in the detail pane.
    selected: Option<String>,
    /// The sell order being filled in, if the form is open.
    sell_form: Option<SellForm>,
    /// The item whose price history is shown, with the set it belongs to. The set itself when
    /// unset or when another set is selected.
    chart_item: Option<(String, String)>,
}

/// What the user asked for in the detail pane, handled after drawing it.
#[derive(Debug, Default)]
struct DetailActions {
    reload_prices: bool,
    /// Show the price history of this item.
    chart: Option<String>,
    /// Open the sell form.
    sell: Option<SellForm>,
}

/// The form for a new sell order on warframe.market.
#[derive(Clone, Debug, PartialEq)]
struct SellForm {
    item_name: String,
    platinum: u32,
    quantity: u32,
    visible: bool,
}

impl SellForm {
    /// Starts at the cached average price, rounded up.
    fn new(item_name: &str, platinum: f32, quantity: u32) -> Self {
        Self {
            item_name: item_name.to_string(),
            platinum: (platinum.ceil() as u32).clamp(1, MAX_PLATINUM),
            quantity: quantity.clamp(1, MAX_QUANTITY),
            visible: true,
        }
    }

    fn request(&self) -> OrderRequest {
        OrderRequest {
            slug: market_slug(&self.item_name),
            order_type: OrderType::Sell,
            platinum: self.platinum,
            quantity: self.quantity,
            visible: self.visible,
        }
    }
}

/// The warframe.market slugs of a set and its parts.
fn set_slugs(set: &PrimeSet) -> impl Iterator<Item = String> + '_ {
    std::iter::once(set.name.as_str())
        .chain(set.parts.iter().map(|part| part.drop_name.as_str()))
        .map(market_slug)
}

/// What the detail pane needs from the market, copied out of its shared state.
struct MarketInfo {
    signed_in: bool,
    message: Option<StatusMessage>,
    /// "Listed: 45p ×2" by item slug, for the items of the selected set.
    listed: HashMap<String, String>,
    /// Live prices by item slug, for the items of the selected set.
    prices: HashMap<String, PriceEntry>,
    /// Price history of the charted item.
    history: Option<HistoryEntry>,
}

impl MarketInfo {
    fn read(market: &MarketHandle, set: Option<&PrimeSet>, chart_slug: Option<&str>) -> Self {
        market.read(|state| {
            let mut listed = HashMap::new();
            let mut prices = HashMap::new();
            for slug in set.into_iter().flat_map(set_slugs) {
                let orders: Vec<String> = state
                    .sell_orders_for(&slug)
                    .map(|order| format!("{}p ×{}", order.platinum, order.quantity))
                    .collect();
                if !orders.is_empty() {
                    listed.insert(slug.clone(), format!("Listed: {}", orders.join(", ")));
                }
                if let Some(entry) = state.prices(&slug) {
                    prices.insert(slug, entry.clone());
                }
            }
            Self {
                signed_in: state.is_signed_in(),
                message: state.message.clone(),
                listed,
                prices,
                history: chart_slug.and_then(|slug| state.history(slug).cloned()),
            }
        })
    }

    fn listing(&self, item_name: &str) -> Option<&str> {
        self.listed.get(&market_slug(item_name)).map(String::as_str)
    }

    fn price(&self, item_name: &str) -> Option<&PriceEntry> {
        self.prices.get(&market_slug(item_name))
    }
}

/// "45p / 38p": the lowest sell and highest buy offer of online players. Highlighted when the
/// item's history is charted; returns true when clicked to chart it.
fn live_price_label(ui: &mut egui::Ui, entry: Option<&PriceEntry>, charted: bool) -> bool {
    const HOVER: &str = "Lowest sell offer / highest buy offer of players online on \
                         warframe.market right now. Click to show the price history.";
    let response = match entry {
        None | Some(Fetched::Loading) => ui.spinner().on_hover_text("Loading live prices"),
        Some(Fetched::Failed { error, .. }) => ui
            .selectable_label(charted, egui::RichText::new("unavailable").weak())
            .on_hover_text(error),
        Some(Fetched::Loaded { value: top, .. }) => {
            let side =
                |price: Option<u32>| price.map_or_else(|| "–".to_string(), |p| format!("{p}p"));
            ui.selectable_label(
                charted,
                format!("{} / {}", side(top.best_sell()), side(top.best_buy())),
            )
            .on_hover_text(HOVER)
        }
    };
    response.clicked()
}

fn format_price(price: f32) -> String {
    format!("{price:.0}p")
}

/// The 7-day summary and graph of the charted item.
fn draw_price_history(ui: &mut egui::Ui, item_name: &str, entry: Option<&HistoryEntry>) {
    ui.horizontal_wrapped(|ui| {
        ui.strong(format!("Last {HISTORY_DAYS} days"));
        ui.weak(item_name);
    });
    match entry {
        None | Some(Fetched::Loading) => {
            ui.spinner();
        }
        Some(Fetched::Failed { error, .. }) => {
            ui.weak("Price history unavailable").on_hover_text(error);
        }
        Some(Fetched::Loaded { value: history, .. }) => match history.summary() {
            None => {
                ui.weak("No trades in this time.");
            }
            Some(summary) => {
                ui.horizontal_wrapped(|ui| {
                    for (label, price) in [
                        ("Low", summary.low),
                        ("Avg", summary.average),
                        ("Median", summary.median),
                        ("High", summary.high),
                    ] {
                        ui.weak(label);
                        ui.strong(format_price(price));
                    }
                    ui.weak(format!("· {} trades", summary.volume));
                })
                .response
                .on_hover_text(
                    "Completed trades on warframe.market. Avg is weighted by daily volume; \
                     Median is the median of the daily medians.",
                );
                draw_price_chart(ui, &history.days);
            }
        },
    }
}

/// A small graph: the daily low–high range as bars, the median and average as lines.
fn draw_price_chart(ui: &mut egui::Ui, days: &[DailyStatistic]) {
    const HEIGHT: f32 = 80.0;
    const MAX_WIDTH: f32 = 420.0;
    const PADDING: f32 = 8.0;
    let Some(first) = days.first() else {
        return;
    };

    let width = ui.available_width().clamp(120.0, MAX_WIDTH);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, HEIGHT), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals();
    painter.rect_filled(rect, 3.0, visuals.extreme_bg_color);

    let low = days
        .iter()
        .map(|d| d.min_price)
        .fold(first.min_price, f32::min);
    let high = days
        .iter()
        .map(|d| d.max_price)
        .fold(first.max_price, f32::max);
    let span = (high - low).max(1.0);
    // Leave room on the left for the axis labels.
    let plot = egui::Rect::from_min_max(
        rect.min + egui::vec2(PADDING + 28.0, PADDING),
        rect.max - egui::vec2(PADDING, PADDING),
    );
    let x = |index: usize| {
        if days.len() == 1 {
            plot.center().x
        } else {
            plot.left() + plot.width() * index as f32 / (days.len() - 1) as f32
        }
    };
    let y = |price: f32| plot.bottom() - (price - low) / span * plot.height();

    let axis_font = egui::FontId::proportional(10.0);
    let axis_color = visuals.weak_text_color();
    for (price, anchor) in [
        (high, egui::Align2::LEFT_TOP),
        (low, egui::Align2::LEFT_BOTTOM),
    ] {
        let pos = egui::pos2(rect.left() + 4.0, y(price));
        painter.text(
            pos,
            anchor,
            format_price(price),
            axis_font.clone(),
            axis_color,
        );
    }

    let range_color = visuals.widgets.inactive.bg_fill;
    let average_color = visuals.warn_fg_color;
    for (index, day) in days.iter().enumerate() {
        painter.line_segment(
            [
                egui::pos2(x(index), y(day.min_price)),
                egui::pos2(x(index), y(day.max_price)),
            ],
            egui::Stroke::new(5.0, range_color),
        );
    }
    let line = |price: fn(&DailyStatistic) -> f32| -> Vec<egui::Pos2> {
        days.iter()
            .enumerate()
            .map(|(index, day)| egui::pos2(x(index), y(price(day))))
            .collect()
    };
    painter.add(egui::Shape::line(
        line(|day| day.avg_price),
        egui::Stroke::new(1.5, average_color),
    ));
    painter.add(egui::Shape::line(
        line(|day| day.median),
        egui::Stroke::new(2.0, READY_COLOR),
    ));

    if let Some(pointer) = response.hover_pos() {
        let index = ((pointer.x - plot.left()) / plot.width() * (days.len() - 1) as f32)
            .round()
            .clamp(0.0, (days.len() - 1) as f32) as usize;
        let day = &days[index];
        painter.line_segment(
            [
                egui::pos2(x(index), plot.top()),
                egui::pos2(x(index), plot.bottom()),
            ],
            egui::Stroke::new(1.0, axis_color),
        );
        response.on_hover_ui_at_pointer(|ui| {
            ui.strong(day.date());
            egui::Grid::new("price-chart-tooltip").show(ui, |ui| {
                for (label, price) in [
                    ("Low", day.min_price),
                    ("Avg", day.avg_price),
                    ("Median", day.median),
                    ("High", day.max_price),
                ] {
                    ui.label(label);
                    ui.label(format_price(price));
                    ui.end_row();
                }
                ui.label("Trades");
                ui.label(day.volume.to_string());
                ui.end_row();
            });
        });
    }

    ui.horizontal(|ui| {
        ui.colored_label(READY_COLOR, "— median");
        ui.colored_label(average_color, "— average");
        ui.colored_label(range_color, "▮ low–high");
    });
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ViewMode {
    #[default]
    Grid,
    List,
}

/// Which sets to show by how many of their parts are owned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Completion {
    #[default]
    All,
    /// Every part of the set is owned.
    Complete,
    /// At least one part is still missing.
    Incomplete,
}

#[derive(Clone, Debug, Default)]
struct InventoryFilter {
    search: String,
    item_type: Option<EquipmentType>,
    completion: Completion,
    hide_mastered: bool,
    only_vaulted: bool,
}

impl InventoryFilter {
    fn matches(&self, set: &PrimeSet, inventory: &Inventory) -> bool {
        if self
            .item_type
            .is_some_and(|item_type| item_type != set.item_type)
        {
            return false;
        }
        if self.hide_mastered && inventory.is_mastered(&set.name) {
            return false;
        }
        if self.only_vaulted && !set.vaulted {
            return false;
        }
        if self.completion != Completion::All {
            let (complete, total) = inventory.set_progress(set);
            let is_complete = complete >= total;
            if is_complete != (self.completion == Completion::Complete) {
                return false;
            }
        }

        let search = self.search.trim().to_lowercase();
        search.is_empty()
            || set.name.to_lowercase().contains(&search)
            || set
                .parts
                .iter()
                .any(|part| part.name.to_lowercase().contains(&search))
    }
}

/// A change requested by the UI, applied after drawing so the inventory is not locked meanwhile.
enum Change {
    Adjust(String, i64),
    SetOwned(String, u32),
    Mastered(String, bool),
}

impl InventoryApp {
    pub fn new(database: Arc<Database>, inventory: InventoryState, market: MarketHandle) -> Self {
        Self {
            database,
            inventory,
            market,
            filter: InventoryFilter::default(),
            view: ViewMode::default(),
            selected: None,
            sell_form: None,
            chart_item: None,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let snapshot = self.inventory.read(Inventory::clone);
        let database = self.database.clone();
        let mut changes = Vec::new();

        ui.heading("Prime Inventory");
        if let Some(path) = self.inventory.path() {
            ui.weak(format!("Saved to {}", path.display()));
        } else {
            ui.weak("Not saved: the inventory file could not be read.");
        }
        if let Some(error) = self.inventory.last_error() {
            ui.colored_label(egui::Color32::RED, error);
        }

        self.draw_summary(ui, &snapshot);
        ui.separator();
        self.draw_filters(ui);
        ui.separator();

        egui::Panel::right("inventory-detail")
            .resizable(true)
            .default_size(360.0)
            .show(ui, |ui| {
                egui::ScrollArea::both()
                    .id_salt("inventory-detail-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let selected = self
                            .selected
                            .as_deref()
                            .and_then(|name| database.sets().iter().find(|set| set.name == name));
                        // The charted item: a part picked in this set, otherwise the set.
                        let chart_name = selected.map(|set| match &self.chart_item {
                            Some((chart_set, item)) if *chart_set == set.name => item.clone(),
                            _ => set.name.clone(),
                        });
                        let chart_slug = chart_name.as_deref().map(market_slug);
                        // Loads what is missing or stale; a no-op while it is fresh.
                        if let (Some(set), Some(slug)) = (selected, &chart_slug) {
                            self.market.request_prices(ui.ctx(), set_slugs(set), false);
                            self.market.request_history(ui.ctx(), slug.clone(), false);
                        }
                        let market =
                            MarketInfo::read(&self.market, selected, chart_slug.as_deref());
                        match (selected, chart_name) {
                            (Some(set), Some(chart_name)) => {
                                let mut actions = DetailActions::default();
                                draw_set_detail(
                                    ui,
                                    set,
                                    &snapshot,
                                    &market,
                                    &chart_name,
                                    &mut actions,
                                    &mut changes,
                                );
                                if let Some(form) = actions.sell {
                                    self.sell_form = Some(form);
                                }
                                if actions.reload_prices {
                                    self.market.request_prices(ui.ctx(), set_slugs(set), true);
                                    if let Some(slug) = chart_slug {
                                        self.market.request_history(ui.ctx(), slug, true);
                                    }
                                }
                                if let Some(item) = actions.chart {
                                    self.chart_item = Some((set.name.clone(), item));
                                }
                            }
                            _ => {
                                ui.weak("Select a set to see and edit its parts.");
                            }
                        }
                    });
            });

        // Scroll both ways so a wide list scrolls instead of spilling under the detail pane.
        egui::ScrollArea::both()
            .id_salt("inventory-sets-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut any_shown = false;
                for item_type in EquipmentType::ALL {
                    let sets: Vec<&PrimeSet> = database
                        .sets()
                        .iter()
                        .filter(|set| set.item_type == item_type)
                        .filter(|set| self.filter.matches(set, &snapshot))
                        .collect();
                    if sets.is_empty() {
                        continue;
                    }
                    any_shown = true;

                    egui::CollapsingHeader::new(format!("{} ({})", item_type.label(), sets.len()))
                        .id_salt(("inventory-type", item_type.label()))
                        .default_open(true)
                        .show(ui, |ui| match self.view {
                            ViewMode::Grid => draw_set_grid(
                                ui,
                                &sets,
                                &snapshot,
                                &mut self.selected,
                                &mut changes,
                            ),
                            ViewMode::List => draw_set_list(
                                ui,
                                item_type,
                                &sets,
                                &snapshot,
                                &mut self.selected,
                                &mut changes,
                            ),
                        });
                }
                if !any_shown {
                    ui.label("No sets match the current filters.");
                }
            });

        self.draw_sell_form(ui.ctx());

        if !changes.is_empty() {
            self.inventory.update(|inventory| {
                for change in changes {
                    match change {
                        Change::Adjust(part, delta) => inventory.adjust(&part, delta),
                        Change::SetOwned(part, count) => inventory.set_owned(&part, count),
                        Change::Mastered(set, mastered) => inventory.set_mastered(&set, mastered),
                    }
                }
            });
            // Let the main window refresh the owned counts it shows for the last capture.
            ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    fn draw_sell_form(&mut self, ctx: &egui::Context) {
        let Some(form) = self.sell_form.as_mut() else {
            return;
        };
        let mut submit = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("inventory-sell-order")).show(ctx, |ui| {
            ui.heading(format!("Sell {}", form.item_name));
            ui.add_space(4.0);
            egui::Grid::new("inventory-sell-form")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Price");
                    ui.add(
                        egui::DragValue::new(&mut form.platinum)
                            .range(1..=MAX_PLATINUM)
                            .suffix("p"),
                    );
                    ui.end_row();

                    ui.label("Quantity");
                    ui.add(egui::DragValue::new(&mut form.quantity).range(1..=MAX_QUANTITY));
                    ui.end_row();

                    ui.label("Visible");
                    ui.checkbox(&mut form.visible, "")
                        .on_hover_text("Hidden orders are only shown to you");
                    ui.end_row();
                });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                submit = ui.button("Create order").clicked();
                cancel = ui.button("Cancel").clicked();
            });
        });

        if submit {
            self.market
                .send(ctx, MarketCommand::CreateOrder(form.request()));
        }
        if submit || cancel || modal.should_close() {
            self.sell_form = None;
        }
    }

    fn draw_summary(&self, ui: &mut egui::Ui, inventory: &Inventory) {
        let sets = self.database.sets();
        let mastered = sets
            .iter()
            .filter(|set| inventory.is_mastered(&set.name))
            .count();
        let buildable = sets
            .iter()
            .filter(|set| {
                let (complete, total) = inventory.set_progress(set);
                complete == total && !inventory.is_mastered(&set.name)
            })
            .count();
        let (platinum, ducats) = inventory.owned_value(&self.database);

        ui.horizontal(|ui| {
            ui.label(format!("Mastered: {mastered}/{}", sets.len()));
            ui.separator();
            ui.label(format!("Ready to build: {buildable}"));
            ui.separator();
            ui.label(format!("Owned parts worth {platinum:.0}p / {ducats}d"));
        });
    }

    fn draw_filters(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Search:");
            ui.add(
                egui::TextEdit::singleline(&mut self.filter.search)
                    .hint_text("set or part name")
                    .desired_width(180.0),
            );
            if !self.filter.search.is_empty() && ui.small_button("✕").clicked() {
                self.filter.search.clear();
            }

            egui::ComboBox::from_id_salt("inventory-type-filter")
                .selected_text(self.filter.item_type.map_or("All types", |t| t.label()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.filter.item_type, None, "All types");
                    for item_type in EquipmentType::ALL {
                        ui.selectable_value(
                            &mut self.filter.item_type,
                            Some(item_type),
                            item_type.label(),
                        );
                    }
                });

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.selectable_value(&mut self.view, ViewMode::List, "List");
                ui.selectable_value(&mut self.view, ViewMode::Grid, "Grid");
                ui.label("View:");
            });
        });
        ui.horizontal(|ui| {
            ui.label("Sets:");
            ui.selectable_value(&mut self.filter.completion, Completion::All, "All");
            ui.selectable_value(
                &mut self.filter.completion,
                Completion::Complete,
                "Complete",
            )
            .on_hover_text("Every part of the set is owned");
            ui.selectable_value(
                &mut self.filter.completion,
                Completion::Incomplete,
                "Incomplete",
            );
            ui.separator();
            ui.checkbox(&mut self.filter.hide_mastered, "Hide mastered");
            ui.checkbox(&mut self.filter.only_vaulted, "Only vaulted");
        });
    }
}

/// Lays the sets out as cards, as many per row as fit the available width.
fn draw_set_grid(
    ui: &mut egui::Ui,
    sets: &[&PrimeSet],
    inventory: &Inventory,
    selected: &mut Option<String>,
    changes: &mut Vec<Change>,
) {
    let spacing = ui.spacing().item_spacing.x;
    let columns = ((ui.available_width() + spacing) / (CARD_WIDTH + spacing))
        .floor()
        .max(1.0) as usize;
    for row in sets.chunks(columns) {
        ui.horizontal_top(|ui| {
            for set in row {
                draw_set_card(ui, set, inventory, selected, changes);
            }
        });
    }
}

fn draw_set_card(
    ui: &mut egui::Ui,
    set: &PrimeSet,
    inventory: &Inventory,
    selected: &mut Option<String>,
    changes: &mut Vec<Change>,
) {
    let (complete, total) = inventory.set_progress(set);
    let ready = complete == total;
    let mut mastered = inventory.is_mastered(&set.name);
    let is_selected = selected.as_deref() == Some(set.name.as_str());

    let mut frame = egui::Frame::group(ui.style()).inner_margin(8.0);
    if is_selected {
        frame = frame.stroke(ui.visuals().selection.stroke);
    }

    let response = ui
        .scope_builder(
            egui::UiBuilder::new()
                .id_salt(("inventory-card", &set.name))
                // The card sits in a horizontal row; its own content stacks vertically.
                .layout(egui::Layout::top_down(egui::Align::Min))
                .sense(egui::Sense::click()),
            |ui| {
                frame.show(ui, |ui| {
                    let inner_width = CARD_WIDTH - CARD_CHROME;
                    ui.set_width(inner_width);
                    ui.horizontal(|ui| {
                        if mastered_checkbox(ui, &mut mastered) {
                            changes.push(Change::Mastered(set.name.clone(), mastered));
                        }
                        ui.add(
                            egui::Label::new(set_name_text(set, mastered, ready))
                                .selectable(false)
                                .truncate(),
                        );
                    });
                    ui.add(
                        egui::ProgressBar::new(progress_fraction(complete, total))
                            .desired_width(inner_width)
                            .text(format!("{complete}/{total} parts")),
                    );
                    ui.horizontal(|ui| {
                        if let Some(platinum) = set.platinum {
                            ui.label(format!("{platinum:.0}p"));
                        }
                        if set.vaulted {
                            ui.weak("vaulted");
                        }
                        if ready && !mastered {
                            ui.colored_label(READY_COLOR, "Ready");
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            market_link(ui, &set.name);
                        });
                    });
                });
            },
        )
        .response;

    if response.clicked() {
        *selected = Some(set.name.clone());
    }
}

/// Shows the sets as a compact table, one row per set.
fn draw_set_list(
    ui: &mut egui::Ui,
    item_type: EquipmentType,
    sets: &[&PrimeSet],
    inventory: &Inventory,
    selected: &mut Option<String>,
    changes: &mut Vec<Change>,
) {
    egui::Grid::new(("inventory-list", item_type.label()))
        .striped(true)
        .num_columns(7)
        .spacing([16.0, 4.0])
        .show(ui, |ui| {
            ui.strong("");
            ui.strong("Set");
            ui.strong("Parts");
            ui.strong("Plat");
            ui.strong("");
            ui.strong("Status");
            ui.strong("");
            ui.end_row();

            for set in sets {
                let (complete, total) = inventory.set_progress(set);
                let ready = complete == total;
                let mut mastered = inventory.is_mastered(&set.name);
                let is_selected = selected.as_deref() == Some(set.name.as_str());

                if mastered_checkbox(ui, &mut mastered) {
                    changes.push(Change::Mastered(set.name.clone(), mastered));
                }
                if ui
                    .selectable_label(is_selected, set_name_text(set, mastered, ready))
                    .clicked()
                {
                    *selected = Some(set.name.clone());
                }
                ui.label(format!("{complete}/{total}"));
                ui.label(
                    set.platinum
                        .map_or_else(|| "–".to_string(), |platinum| format!("{platinum:.0}p")),
                );
                if set.vaulted {
                    ui.weak("vaulted");
                } else {
                    ui.label("");
                }
                if mastered {
                    ui.weak("Mastered");
                } else if ready {
                    ui.colored_label(READY_COLOR, "Ready to build");
                } else {
                    ui.label("");
                }
                market_link(ui, &set.name);
                ui.end_row();
            }
        });
}

/// The selected set with its parts and their owned counts.
fn draw_set_detail(
    ui: &mut egui::Ui,
    set: &PrimeSet,
    inventory: &Inventory,
    market: &MarketInfo,
    chart_name: &str,
    actions: &mut DetailActions,
    changes: &mut Vec<Change>,
) {
    let (complete, total) = inventory.set_progress(set);
    let mut mastered = inventory.is_mastered(&set.name);

    ui.heading(&set.name);
    ui.horizontal_wrapped(|ui| {
        if ui.checkbox(&mut mastered, "Mastered").changed() {
            changes.push(Change::Mastered(set.name.clone(), mastered));
        }
        ui.weak(format!("{complete}/{total} parts"));
        if let Some(platinum) = set.platinum {
            ui.weak(format!("{platinum:.0}p"));
        }
        if set.vaulted {
            ui.weak("vaulted");
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Live:");
        if live_price_label(ui, market.price(&set.name), chart_name == set.name) {
            actions.chart = Some(set.name.clone());
        }
        if ui
            .small_button("Reload")
            .on_hover_text("Reload the live prices and the price history")
            .clicked()
        {
            actions.reload_prices = true;
        }
        market_link(ui, &set.name);
        if sell_button(ui, market) {
            actions.sell = Some(SellForm::new(&set.name, set.platinum.unwrap_or(1.0), 1));
        }
        if let Some(listing) = market.listing(&set.name) {
            ui.weak(listing);
        }
    });
    ui.add(egui::ProgressBar::new(progress_fraction(complete, total)));
    ui.separator();
    draw_price_history(ui, chart_name, market.history.as_ref());
    ui.separator();

    egui::Grid::new(("inventory-parts", &set.name))
        .striped(true)
        .num_columns(7)
        .show(ui, |ui| {
            ui.strong("Part");
            ui.strong("Owned");
            ui.strong("Plat")
                .on_hover_text("Average price from the WFinfo price data");
            ui.strong("Live").on_hover_text(
                "Lowest sell / highest buy offer on warframe.market right now. \
                 Click a price to show that part's history.",
            );
            ui.strong("Ducats");
            ui.strong("");
            ui.strong("warframe.market");
            ui.end_row();

            for part in &set.parts {
                let owned = inventory.owned(&part.name);
                let label = egui::RichText::new(&part.name);
                if owned >= part.required {
                    ui.label(label);
                } else {
                    ui.label(label.strong());
                }

                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(owned > 0, egui::Button::new("−").small())
                        .clicked()
                    {
                        changes.push(Change::Adjust(part.name.clone(), -1));
                    }
                    let mut count = owned;
                    if ui
                        .add(egui::DragValue::new(&mut count).range(0..=999))
                        .changed()
                    {
                        changes.push(Change::SetOwned(part.name.clone(), count));
                    }
                    if ui.small_button("+").clicked() {
                        changes.push(Change::Adjust(part.name.clone(), 1));
                    }
                    ui.weak(format!("/ {}", part.required));
                });

                ui.label(format!("{:.0}", part.platinum));
                if live_price_label(
                    ui,
                    market.price(&part.drop_name),
                    chart_name == part.drop_name,
                ) {
                    actions.chart = Some(part.drop_name.clone());
                }
                ui.label(part.ducats.to_string());
                if part.vaulted {
                    ui.weak("vaulted");
                } else {
                    ui.label("");
                }
                ui.horizontal(|ui| {
                    market_link(ui, &part.drop_name);
                    if sell_button(ui, market) {
                        actions.sell = Some(SellForm::new(&part.drop_name, part.platinum, owned));
                    }
                    if let Some(listing) = market.listing(&part.drop_name) {
                        ui.weak(listing);
                    }
                });
                ui.end_row();
            }
        });

    if let Some(message) = &market.message {
        ui.separator();
        if message.is_error {
            ui.colored_label(ui.visuals().error_fg_color, &message.text);
        } else {
            ui.weak(&message.text);
        }
    }
}

/// Returns true when the user wants to sell the item.
fn sell_button(ui: &mut egui::Ui, market: &MarketInfo) -> bool {
    let response = ui.add_enabled(market.signed_in, egui::Button::new("Sell").small());
    if market.signed_in {
        response
            .on_hover_text("Create a sell order on warframe.market")
            .clicked()
    } else {
        response.on_disabled_hover_text(
            "Creating orders needs a warframe.market sign-in, which isn't available for \
             third-party apps yet. Use the Market link to sell on the website.",
        );
        false
    }
}

/// Returns true when the checkbox was toggled.
fn mastered_checkbox(ui: &mut egui::Ui, mastered: &mut bool) -> bool {
    ui.checkbox(mastered, "")
        .on_hover_text("Mastered")
        .changed()
}

fn set_name_text(set: &PrimeSet, mastered: bool, ready: bool) -> egui::RichText {
    let name = egui::RichText::new(&set.name);
    if mastered {
        name.weak()
    } else if ready {
        name.strong()
    } else {
        name
    }
}

fn progress_fraction(complete: usize, total: usize) -> f32 {
    if total == 0 {
        0.0
    } else {
        complete as f32 / total as f32
    }
}

fn market_link(ui: &mut egui::Ui, item_name: &str) {
    ui.hyperlink_to("Market", market_url(item_name))
        .on_hover_text("Open the item on warframe.market");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn afuris(db: &Database) -> &PrimeSet {
        db.set_for_part("Afuris Prime Barrel").unwrap().0
    }

    #[test]
    fn filter_matches_set_and_part_names() {
        let db = Database::load_test_data().expect("Failed to load database");
        let inventory = Inventory::default();
        let set = afuris(&db);

        let mut filter = InventoryFilter {
            search: "afuris".to_string(),
            ..Default::default()
        };
        assert!(filter.matches(set, &inventory));

        filter.search = "prime link".to_string();
        assert!(filter.matches(set, &inventory));

        filter.search = "titania".to_string();
        assert!(!filter.matches(set, &inventory));
    }

    #[test]
    fn filter_respects_type_mastered_and_incomplete() {
        let db = Database::load_test_data().expect("Failed to load database");
        let set = afuris(&db);
        let mut inventory = Inventory::default();

        let filter = InventoryFilter {
            item_type: Some(EquipmentType::Warframes),
            ..Default::default()
        };
        assert!(!filter.matches(set, &inventory));

        let filter = InventoryFilter {
            hide_mastered: true,
            completion: Completion::Incomplete,
            ..Default::default()
        };
        assert!(filter.matches(set, &inventory));

        inventory.set_mastered(&set.name, true);
        assert!(!filter.matches(set, &inventory));

        inventory.set_mastered(&set.name, false);
        for part in &set.parts {
            inventory.set_owned(&part.name, part.required);
        }
        assert!(!filter.matches(set, &inventory));
    }

    #[test]
    fn complete_filter_only_shows_fully_owned_sets() {
        let db = Database::load_test_data().expect("Failed to load database");
        let set = afuris(&db);
        let mut inventory = Inventory::default();
        let filter = InventoryFilter {
            completion: Completion::Complete,
            ..Default::default()
        };

        assert!(!filter.matches(set, &inventory));

        for part in &set.parts {
            inventory.set_owned(&part.name, part.required);
        }
        assert!(filter.matches(set, &inventory));
    }

    #[test]
    fn sell_form_starts_at_rounded_price_and_valid_quantity() {
        let form = SellForm::new("Titania Prime Set", 64.2, 0);
        assert_eq!(form.platinum, 65);
        assert_eq!(form.quantity, 1);
        assert!(form.visible);

        let request = SellForm::new("Titania Prime Systems Blueprint", 0.0, 3).request();
        assert_eq!(request.slug, "titania_prime_systems_blueprint");
        assert_eq!(request.platinum, 1);
        assert_eq!(request.quantity, 3);
        assert_eq!(request.order_type, OrderType::Sell);
    }
}
