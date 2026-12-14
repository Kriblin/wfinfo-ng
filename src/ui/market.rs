use std::collections::HashMap;

use eframe::egui;

use crate::{
    market::{
        MarketCommand, MarketHandle, Order, OrderPatch, OrderType, SignInStatus, market_url,
        service::StatusMessage,
    },
    ui::theme::{
        self, Tone, palette,
        widgets::{self, CardStyle},
    },
};

const MAX_PLATINUM: u32 = 900_000;
const MAX_QUANTITY: u32 = 9_999;

/// Window for the user's warframe.market orders. Until third-party apps can sign in, it explains
/// why order management is unavailable.
pub struct MarketApp {
    market: MarketHandle,
    filter: Option<OrderType>,
    /// Unsaved changes of orders, by order id.
    edits: HashMap<String, OrderEdit>,
    /// Order waiting for the user to confirm its deletion: id and item name.
    confirm_delete: Option<(String, String)>,
}

/// The editable fields of an order, plus the values they started from.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OrderValues {
    platinum: u32,
    quantity: u32,
    visible: bool,
}

impl OrderValues {
    fn of(order: &Order) -> Self {
        Self {
            platinum: order.platinum,
            quantity: order.quantity,
            visible: order.visible,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct OrderEdit {
    base: OrderValues,
    current: OrderValues,
}

impl OrderEdit {
    fn patch(&self) -> OrderPatch {
        fn changed<T: PartialEq + Copy>(base: T, current: T) -> Option<T> {
            (base != current).then_some(current)
        }
        OrderPatch {
            platinum: changed(self.base.platinum, self.current.platinum),
            quantity: changed(self.base.quantity, self.current.quantity),
            visible: changed(self.base.visible, self.current.visible),
        }
    }
}

/// What one frame draws, copied out of the shared state so the lock is not held while drawing.
struct View {
    status: SignInStatus,
    busy: bool,
    message: Option<StatusMessage>,
    orders: Vec<(Order, String)>,
}

impl MarketApp {
    pub fn new(market: MarketHandle) -> Self {
        Self {
            market,
            filter: None,
            edits: HashMap::new(),
            confirm_delete: None,
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let view = self.market.read(|state| View {
            status: state.status.clone(),
            busy: state.busy,
            message: state.message.clone(),
            orders: state
                .orders
                .iter()
                .map(|order| (order.clone(), state.item_name(order).to_string()))
                .collect(),
        });

        egui::Panel::top("market-header")
            .frame(
                egui::Frame::NONE
                    .fill(palette::PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 12)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("MARKET")
                            .font(theme::display(20.0))
                            .extra_letter_spacing(1.5),
                    );
                    ui.label(egui::RichText::new("warframe.market").color(palette::MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let SignInStatus::SignedIn { ingame_name } = &view.status {
                            self.draw_account(ui, &ctx, ingame_name.as_deref(), view.busy);
                        } else {
                            widgets::tag(ui, "Signed out", Tone::Neutral);
                        }
                    });
                });
            });

        egui::Panel::bottom("market-footer")
            .frame(
                egui::Frame::NONE
                    .fill(palette::PANEL)
                    .inner_margin(egui::Margin::symmetric(16, 6)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if view.busy {
                        ui.spinner();
                        ui.label(egui::RichText::new("Working").color(palette::AMBER));
                    }
                    match &view.message {
                        Some(message) if message.is_error => {
                            ui.label(egui::RichText::new(&message.text).color(palette::RED));
                        }
                        Some(message) => {
                            ui.label(egui::RichText::new(&message.text).color(palette::MUTED));
                        }
                        None if !view.busy => {
                            ui.label(egui::RichText::new("Ready").color(palette::MUTED));
                        }
                        None => {}
                    }
                });
            });

        egui::CentralPanel::no_frame()
            .frame(egui::Frame::NONE.inner_margin(16))
            .show(ui, |ui| match &view.status {
                SignInStatus::SignedOut => draw_sign_in_unavailable(ui),
                SignInStatus::SignedIn { .. } => self.draw_orders(ui, &ctx, &view.orders),
            });

        self.draw_delete_confirmation(&ctx);
    }

    fn draw_account(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        ingame_name: Option<&str>,
        busy: bool,
    ) {
        if ui
            .add_enabled(!busy, widgets::quiet_button("Sign out"))
            .clicked()
        {
            self.edits.clear();
            self.market.send(ctx, MarketCommand::SignOut);
        }
        if ui
            .add_enabled(!busy, widgets::quiet_button("Refresh"))
            .on_hover_text("Load your orders again")
            .clicked()
        {
            self.market.send(ctx, MarketCommand::RefreshOrders);
        }
        ui.separator();
        ui.label(
            egui::RichText::new(ingame_name.unwrap_or("signed in"))
                .font(theme::mono(13.0))
                .color(palette::TEXT),
        );
        widgets::tag(ui, "Signed in", Tone::Success);
    }

    fn draw_orders(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, orders: &[(Order, String)]) {
        let count = |order_type: Option<OrderType>| {
            orders
                .iter()
                .filter(|(order, _)| order_type.is_none_or(|t| order.order_type == t))
                .count()
        };
        let labels = [
            (None, format!("All {}", count(None))),
            (
                Some(OrderType::Sell),
                format!("Sell {}", count(Some(OrderType::Sell))),
            ),
            (
                Some(OrderType::Buy),
                format!("Buy {}", count(Some(OrderType::Buy))),
            ),
        ];
        let options: Vec<(Option<OrderType>, &str)> = labels
            .iter()
            .map(|(value, label)| (*value, label.as_str()))
            .collect();
        ui.horizontal(|ui| {
            widgets::section_label(ui, "My orders");
        });
        widgets::segmented(ui, &mut self.filter, &options);
        ui.add_space(8.0);

        // Forget edits of orders that are gone, and reset edits whose order changed on the server.
        self.edits.retain(|id, edit| {
            orders
                .iter()
                .find(|(order, _)| &order.id == id)
                .is_some_and(|(order, _)| edit.base == OrderValues::of(order))
        });

        let shown: Vec<&(Order, String)> = orders
            .iter()
            .filter(|(order, _)| self.filter.is_none_or(|t| order.order_type == t))
            .collect();
        if shown.is_empty() {
            widgets::empty_state(
                ui,
                "No orders",
                "Orders you place on warframe.market show up here.",
                &[],
            );
            return;
        }

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (order, name) in shown {
                    ui.push_id(&order.id, |ui| self.draw_order_row(ui, ctx, order, name));
                    ui.add_space(6.0);
                }
            });
    }

    fn draw_order_row(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        order: &Order,
        name: &str,
    ) {
        let base = OrderValues::of(order);
        let edit = self.edits.entry(order.id.clone()).or_insert(OrderEdit {
            base,
            current: base,
        });
        let patch = edit.patch();
        let dirty = !patch.is_empty();
        let style = if dirty {
            CardStyle::highlighted(palette::GOLD)
        } else {
            CardStyle::default()
        }
        .margin(8.0);

        let mut save = false;
        let mut revert = false;
        let mut delete = false;
        widgets::chamfer_card(ui, style, |ui| {
            ui.set_width(ui.available_width() - 16.0);
            ui.horizontal(|ui| {
                let (label, tone) = match order.order_type {
                    OrderType::Sell => ("Sell", Tone::Value),
                    OrderType::Buy => ("Buy", Tone::Needed),
                };
                ui.add_sized([44.0, 20.0], |ui: &mut egui::Ui| {
                    widgets::tag(ui, label, tone)
                });
                ui.add_sized([240.0, 20.0], |ui: &mut egui::Ui| {
                    ui.hyperlink_to(name, market_url(name))
                        .on_hover_text("Open on warframe.market")
                });
                ui.add(
                    egui::DragValue::new(&mut edit.current.platinum)
                        .range(1..=MAX_PLATINUM)
                        .suffix("p"),
                )
                .on_hover_text("Price per piece");
                ui.label(egui::RichText::new("×").color(palette::MUTED));
                ui.add(egui::DragValue::new(&mut edit.current.quantity).range(1..=MAX_QUANTITY))
                    .on_hover_text("Quantity");
                widgets::toggle(ui, &mut edit.current.visible, "Visible")
                    .on_hover_text("Hidden orders are only shown to you");

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    delete = ui.add(widgets::danger_button("Delete")).clicked();
                    if dirty {
                        save = ui.add(widgets::primary_button("Save")).clicked();
                        revert = ui.add(widgets::quiet_button("Revert")).clicked();
                    }
                });
            });
        });

        if save {
            self.market.send(
                ctx,
                MarketCommand::UpdateOrder {
                    id: order.id.clone(),
                    patch,
                },
            );
        }
        if revert {
            self.edits.remove(&order.id);
        }
        if delete {
            self.confirm_delete = Some((order.id.clone(), name.to_string()));
        }
    }

    fn draw_delete_confirmation(&mut self, ctx: &egui::Context) {
        let Some((id, name)) = self.confirm_delete.clone() else {
            return;
        };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("market-delete-order")).show(ctx, |ui| {
            ui.label(
                egui::RichText::new("DELETE ORDER?")
                    .font(theme::display(16.0))
                    .extra_letter_spacing(1.5),
            );
            ui.label(format!(
                "Your order for {name} will be removed from warframe.market."
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(widgets::danger_button("Delete")).clicked() {
                    self.market.send(ctx, MarketCommand::DeleteOrder { id });
                    close = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if close || modal.should_close() {
            self.confirm_delete = None;
        }
    }
}

fn draw_sign_in_unavailable(ui: &mut egui::Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(32.0);
        ui.label(
            egui::RichText::new("ORDERS ARE MANAGED ON THE WEBSITE")
                .font(theme::display(15.0))
                .extra_letter_spacing(1.5),
        );
        ui.add_space(8.0);
        ui.set_max_width(460.0);
        ui.label(
            egui::RichText::new(
                "warframe.market does not let third-party apps sign in yet, so orders can't be \
                 created or managed from WFinfo-rs. It will open sign-in for apps like this one \
                 with OAuth 2.0.",
            )
            .color(palette::MUTED),
        );
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new("Until then, live prices and charts are in the Inventory window.")
                .color(palette::MUTED),
        );
        ui.add_space(14.0);
        ui.hyperlink_to(
            egui::RichText::new("Open warframe.market ↗").color(palette::GOLD),
            "https://warframe.market/",
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_edit_patches_only_changed_fields() {
        let base = OrderValues {
            platinum: 40,
            quantity: 2,
            visible: true,
        };
        let mut edit = OrderEdit {
            base,
            current: base,
        };
        assert!(edit.patch().is_empty());

        edit.current.platinum = 35;
        edit.current.visible = false;
        assert_eq!(
            edit.patch(),
            OrderPatch {
                platinum: Some(35),
                quantity: None,
                visible: Some(false),
            }
        );
    }
}
