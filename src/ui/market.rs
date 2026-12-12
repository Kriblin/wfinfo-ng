use std::collections::HashMap;

use eframe::egui;

use crate::market::{
    MarketCommand, MarketHandle, Order, OrderPatch, OrderType, SignInStatus, market_url,
    service::StatusMessage,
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
        fn changed<T: PartialEq>(base: T, current: T) -> Option<T> {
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

        ui.heading("warframe.market");
        match &view.status {
            SignInStatus::SignedOut => draw_sign_in_unavailable(ui),
            SignInStatus::SignedIn { ingame_name } => {
                self.draw_account(ui, &ctx, ingame_name.as_deref(), view.busy);
                ui.separator();
                self.draw_orders(ui, &ctx, &view.orders);
            }
        }

        ui.separator();
        ui.horizontal(|ui| {
            if view.busy {
                ui.spinner();
            }
            if let Some(message) = &view.message {
                if message.is_error {
                    ui.colored_label(ui.visuals().error_fg_color, &message.text);
                } else {
                    ui.label(&message.text);
                }
            }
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
        ui.horizontal(|ui| {
            match ingame_name {
                Some(name) => ui.label(format!("Signed in as {name}")),
                None => ui.label("Signed in"),
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(!busy, egui::Button::new("Sign out"))
                    .clicked()
                {
                    self.edits.clear();
                    self.market.send(ctx, MarketCommand::SignOut);
                }
                if ui
                    .add_enabled(!busy, egui::Button::new("Refresh"))
                    .clicked()
                {
                    self.market.send(ctx, MarketCommand::RefreshOrders);
                }
            });
        });
    }

    fn draw_orders(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, orders: &[(Order, String)]) {
        ui.horizontal(|ui| {
            ui.strong(format!("My orders ({})", orders.len()));
            ui.separator();
            ui.selectable_value(&mut self.filter, None, "All");
            ui.selectable_value(&mut self.filter, Some(OrderType::Sell), "Sell");
            ui.selectable_value(&mut self.filter, Some(OrderType::Buy), "Buy");
        });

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
            ui.label("No orders.");
            return;
        }

        egui::ScrollArea::both()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Grid::new("market-orders")
                    .striped(true)
                    .num_columns(7)
                    .spacing([16.0, 6.0])
                    .show(ui, |ui| {
                        ui.strong("Item");
                        ui.strong("Type");
                        ui.strong("Platinum");
                        ui.strong("Quantity");
                        ui.strong("Visible");
                        ui.strong("");
                        ui.strong("");
                        ui.end_row();

                        for (order, name) in shown {
                            self.draw_order_row(ui, ctx, order, name);
                            ui.end_row();
                        }
                    });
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

        ui.hyperlink_to(name, market_url(name))
            .on_hover_text("Open on warframe.market");
        ui.label(order.order_type.label());
        ui.add(
            egui::DragValue::new(&mut edit.current.platinum)
                .range(1..=MAX_PLATINUM)
                .suffix("p"),
        );
        ui.add(egui::DragValue::new(&mut edit.current.quantity).range(1..=MAX_QUANTITY));
        ui.checkbox(&mut edit.current.visible, "");

        let patch = edit.patch();
        if ui
            .add_enabled(!patch.is_empty(), egui::Button::new("Save"))
            .clicked()
        {
            self.market.send(
                ctx,
                MarketCommand::UpdateOrder {
                    id: order.id.clone(),
                    patch,
                },
            );
        }
        if ui.button("Delete").clicked() {
            self.confirm_delete = Some((order.id.clone(), name.to_string()));
        }
    }

    fn draw_delete_confirmation(&mut self, ctx: &egui::Context) {
        let Some((id, name)) = self.confirm_delete.clone() else {
            return;
        };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("market-delete-order")).show(ctx, |ui| {
            ui.heading("Delete order?");
            ui.label(format!(
                "Your order for {name} will be removed from warframe.market."
            ));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Delete").clicked() {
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
    ui.label(
        "Signing in to warframe.market is not available for third-party apps yet, so orders \
         can't be created or managed from WFinfo-rs.",
    );
    ui.label(
        "warframe.market will open sign-in for apps like this one with OAuth 2.0. Until then, \
         live prices are shown in the inventory, and orders are placed on the website.",
    );
    ui.add_space(4.0);
    ui.hyperlink_to("Open warframe.market", "https://warframe.market/");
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
