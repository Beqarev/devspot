use tokio::sync::mpsc;

use crate::core::plugin::{ActionItem, ExecutionOutcome};
use crate::core::runtime::{UiEvent, WorkerRequest};
use crate::ui::hotkey::HotkeyHandle;

/// Non-blocking inline status/error message shown in the spotlight footer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusBanner {
    Info(String),
    Error(String),
}

/// Spotlight launcher window state and `eframe::App` implementation.
pub struct DevSpotApp {
    pub query: String,
    pub results: Vec<ActionItem>,
    pub selected_index: usize,
    pub visible: bool,
    pub focus_input_on_show: bool,
    pub current_request_id: u64,
    pub status: Option<StatusBanner>,
    pub clipboard: Option<arboard::Clipboard>,
    pub req_tx: mpsc::Sender<WorkerRequest>,
    pub ui_rx: mpsc::UnboundedReceiver<UiEvent>,
    pub hotkey_guard: Option<HotkeyHandle>,
    scroll_to_selection: bool,
    move_cursor_to_end: bool,
}

impl DevSpotApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        req_tx: mpsc::Sender<WorkerRequest>,
        ui_rx: mpsc::UnboundedReceiver<UiEvent>,
        hotkey_guard: Option<HotkeyHandle>,
        initial_status: Option<StatusBanner>,
    ) -> Self {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());

        Self {
            query: String::new(),
            results: Vec::new(),
            selected_index: 0,
            visible: true,
            focus_input_on_show: true,
            current_request_id: 0,
            status: initial_status,
            clipboard: arboard::Clipboard::new().ok(),
            req_tx,
            ui_rx,
            hotkey_guard,
            scroll_to_selection: false,
            move_cursor_to_end: false,
        }
    }

    fn dispatch_query(&mut self) {
        self.current_request_id = self.current_request_id.wrapping_add(1);
        let request = WorkerRequest::Query {
            request_id: self.current_request_id,
            raw_input: self.query.clone(),
        };
        if let Err(err) = self.req_tx.try_send(request) {
            self.status = Some(StatusBanner::Error(format!(
                "Worker channel unavailable: {err}"
            )));
        }
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        self.visible = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.visible = true;
        self.focus_input_on_show = true;
        self.move_cursor_to_end = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        if self.results.is_empty() {
            self.dispatch_query();
        }
    }

    fn copy_to_clipboard(&mut self, text: &str) -> Result<(), String> {
        if self.clipboard.is_none() {
            match arboard::Clipboard::new() {
                Ok(cb) => self.clipboard = Some(cb),
                Err(err) => return Err(format!("Clipboard unavailable: {err}")),
            }
        }

        if let Some(clipboard) = self.clipboard.as_mut() {
            clipboard
                .set_text(text.to_owned())
                .map_err(|err| format!("Failed to copy to clipboard: {err}"))
        } else {
            Err("Clipboard unavailable".to_string())
        }
    }

    fn activate_item(&mut self, item: ActionItem) {
        if item.id.starts_with("overview:") && !item.payload.is_empty() {
            self.query = if item.payload == "uuid" {
                "uuid".to_string()
            } else {
                format!("{} ", item.payload)
            };
            self.focus_input_on_show = true;
            self.move_cursor_to_end = true;
            self.status = None;
            self.dispatch_query();
            return;
        }

        let request = WorkerRequest::Execute {
            request_id: self.current_request_id,
            item,
        };
        if let Err(err) = self.req_tx.try_send(request) {
            self.status = Some(StatusBanner::Error(format!(
                "Failed to dispatch action: {err}"
            )));
        }
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context) {
        let (esc, down, up, enter) = ctx.input_mut(|i| {
            let esc = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            let down = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
            let up = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
            let enter = i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
            (esc, down, up, enter)
        });

        if esc {
            self.hide_window(ctx);
            return;
        }

        if down && !self.results.is_empty() {
            let next = (self.selected_index + 1).min(self.results.len() - 1);
            if next != self.selected_index {
                self.selected_index = next;
                self.scroll_to_selection = true;
            }
        }

        if up && self.selected_index > 0 {
            self.selected_index -= 1;
            self.scroll_to_selection = true;
        }

        if enter && let Some(item) = self.results.get(self.selected_index).cloned() {
            self.activate_item(item);
        }
    }
}

impl eframe::App for DevSpotApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        while let Ok(event) = self.ui_rx.try_recv() {
            match event {
                UiEvent::ToggleVisibility => {
                    if self.visible {
                        self.hide_window(ctx);
                    } else {
                        self.show_window(ctx);
                    }
                }
                UiEvent::QueryResults { request_id, items } => {
                    if request_id == self.current_request_id {
                        self.results = items;
                        self.selected_index = 0;
                    }
                }
                UiEvent::QueryError {
                    request_id,
                    message,
                } => {
                    if request_id == self.current_request_id {
                        self.results.clear();
                        self.selected_index = 0;
                        self.status = Some(StatusBanner::Error(message));
                    }
                }
                UiEvent::Executed {
                    request_id: _,
                    outcome,
                } => match outcome {
                    ExecutionOutcome::CopyToClipboard {
                        text,
                        notice,
                        hide_after,
                    } => match self.copy_to_clipboard(&text) {
                        Ok(()) => {
                            if let Some(msg) = notice {
                                self.status = Some(StatusBanner::Info(msg));
                            }
                            if hide_after {
                                self.hide_window(ctx);
                            }
                        }
                        Err(err_msg) => {
                            self.status = Some(StatusBanner::Error(err_msg));
                        }
                    },
                    ExecutionOutcome::RunCommand {
                        notice,
                        refresh_query,
                        hide_after,
                    } => {
                        if let Some(msg) = notice {
                            self.status = Some(StatusBanner::Info(msg));
                        }
                        if refresh_query {
                            self.dispatch_query();
                        }
                        if hide_after {
                            self.hide_window(ctx);
                        }
                    }
                    ExecutionOutcome::HideWindow => {
                        self.hide_window(ctx);
                    }
                    ExecutionOutcome::Refresh => {
                        self.dispatch_query();
                    }
                },
                UiEvent::ExecutionError {
                    request_id: _,
                    message,
                } => {
                    self.status = Some(StatusBanner::Error(message));
                }
                UiEvent::StatusNotice(message) => {
                    self.status = Some(StatusBanner::Info(message));
                }
            }
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_keyboard(&ctx);

        let card_frame = egui::Frame::new()
            .fill(egui::Color32::from_rgba_unmultiplied(24, 24, 29, 245))
            .corner_radius(egui::CornerRadius::same(14))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(58, 58, 70)))
            .inner_margin(egui::Margin::same(16));

        egui::CentralPanel::default()
            .frame(card_frame)
            .show(ui, |ui| {
                let input_frame = egui::Frame::new()
                    .fill(egui::Color32::from_rgb(34, 34, 42))
                    .corner_radius(egui::CornerRadius::same(10))
                    .stroke(egui::Stroke::new(
                        1.0,
                        egui::Color32::from_rgb(72, 72, 88),
                    ))
                    .inner_margin(egui::Margin::symmetric(12, 10));

                input_frame.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("devspot")
                                .strong()
                                .color(egui::Color32::from_rgb(130, 170, 255)),
                        );
                        ui.add_space(6.0);

                        let input_id = egui::Id::unique("devspot_query_input");
                        let end_cursor = egui::text::CCursorRange::one(
                            egui::text::CCursor::new(self.query.chars().count()),
                        );

                        if self.move_cursor_to_end
                            && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), input_id)
                        {
                            state.cursor.set_char_range(Some(end_cursor));
                            state.store(ui.ctx(), input_id);
                        }

                        let mut output = egui::TextEdit::singleline(&mut self.query)
                            .id(input_id)
                            .hint_text("Type a command: uuid, epoch, b64, b64d, port...")
                            .desired_width(f32::INFINITY)
                            .frame(egui::Frame::NONE)
                            .font(egui::TextStyle::Heading)
                            .show(ui);

                        if self.focus_input_on_show {
                            output.response.request_focus();
                            self.focus_input_on_show = false;
                        }

                        if self.move_cursor_to_end {
                            output.state.cursor.set_char_range(Some(end_cursor));
                            output.state.store(ui.ctx(), output.response.id);
                            self.move_cursor_to_end = false;
                            ui.ctx().request_repaint();
                        }

                        if output.response.changed() {
                            self.status = None;
                            self.dispatch_query();
                        }
                    });
                });

                ui.add_space(10.0);

                let footer_height = 26.0;
                let list_height = (ui.available_height() - footer_height - 8.0).max(80.0);
                let mut clicked_item: Option<ActionItem> = None;

                egui::ScrollArea::vertical()
                    .max_height(list_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.results.is_empty() {
                            ui.add_space(18.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    egui::RichText::new("No matching results")
                                        .color(egui::Color32::from_rgb(140, 140, 155)),
                                );
                            });
                            return;
                        }

                        for (idx, item) in self.results.iter().enumerate() {
                            let is_selected = idx == self.selected_index;
                            let row_fill = if is_selected {
                                egui::Color32::from_rgb(52, 64, 92)
                            } else {
                                egui::Color32::TRANSPARENT
                            };
                            let row_stroke = if is_selected {
                                egui::Stroke::new(1.0, egui::Color32::from_rgb(98, 132, 204))
                            } else {
                                egui::Stroke::NONE
                            };

                            let row_response = egui::Frame::new()
                                .fill(row_fill)
                                .stroke(row_stroke)
                                .corner_radius(egui::CornerRadius::same(8))
                                .inner_margin(egui::Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.label(
                                                egui::RichText::new(&item.title)
                                                    .strong()
                                                    .size(15.0)
                                                    .color(egui::Color32::from_rgb(240, 242, 248)),
                                            );
                                            ui.label(
                                                egui::RichText::new(&item.subtitle)
                                                    .size(12.0)
                                                    .color(egui::Color32::from_rgb(165, 170, 185)),
                                            );
                                        });

                                        if let Some(badge) = &item.badge {
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    egui::Frame::new()
                                                        .fill(egui::Color32::from_rgb(44, 46, 58))
                                                        .corner_radius(egui::CornerRadius::same(6))
                                                        .inner_margin(egui::Margin::symmetric(
                                                            8, 3,
                                                        ))
                                                        .show(ui, |ui| {
                                                            ui.label(
                                                                egui::RichText::new(badge)
                                                                    .size(11.0)
                                                                    .color(egui::Color32::from_rgb(
                                                                        175, 195, 235,
                                                                    )),
                                                            );
                                                        });
                                                },
                                            );
                                        }
                                    });
                                })
                                .response
                                .interact(egui::Sense::click());

                            if is_selected && self.scroll_to_selection {
                                row_response.scroll_to_me(None);
                                self.scroll_to_selection = false;
                            }

                            if row_response.hovered() && !is_selected {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }

                            if row_response.clicked() {
                                self.selected_index = idx;
                                clicked_item = Some(item.clone());
                            }

                            ui.add_space(4.0);
                        }
                    });

                if let Some(item) = clicked_item {
                    self.activate_item(item);
                    ctx.request_repaint();
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                ui.horizontal(|ui| match &self.status {
                    Some(StatusBanner::Info(msg)) => {
                        ui.label(
                            egui::RichText::new(msg)
                                .size(12.0)
                                .color(egui::Color32::from_rgb(120, 215, 160)),
                        );
                    }
                    Some(StatusBanner::Error(msg)) => {
                        ui.label(
                            egui::RichText::new(msg)
                                .size(12.0)
                                .color(egui::Color32::from_rgb(245, 120, 120)),
                        );
                    }
                    None => {
                        ui.label(
                            egui::RichText::new(
                                "Up/Down Navigate  •  Enter Execute  •  Esc Hide  •  Option+Space Toggle",
                            )
                            .size(11.5)
                            .color(egui::Color32::from_rgb(130, 134, 150)),
                        );
                    }
                });
            });
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        egui::Color32::TRANSPARENT.to_normalized_gamma_f32()
    }

    fn on_exit(&mut self) {
        let _ = self.req_tx.try_send(WorkerRequest::Shutdown);
    }
}
