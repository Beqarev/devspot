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

/// Contextual sub-menu state triggered via `Tab` / `Cmd+K` or `ExecutionOutcome::ShowActions`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionMenuState {
    pub title: String,
    pub items: Vec<ActionItem>,
    pub selected_index: usize,
    pub scroll_to_selection: bool,
}

/// Spotlight launcher window state and `eframe::App` implementation.
pub struct DevSpotApp {
    pub query: String,
    pub results: Vec<ActionItem>,
    pub selected_index: usize,
    pub action_menu: Option<ActionMenuState>,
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
            action_menu: None,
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
        self.action_menu = None;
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

    fn dispatch_secondary_actions(&mut self, item: ActionItem) {
        let request = WorkerRequest::SecondaryActions {
            request_id: self.current_request_id,
            item,
        };
        if let Err(err) = self.req_tx.try_send(request) {
            self.status = Some(StatusBanner::Error(format!(
                "Failed to load actions: {err}"
            )));
        }
    }

    fn hide_window(&mut self, ctx: &egui::Context) {
        self.action_menu = None;
        self.visible = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
    }

    fn show_window(&mut self, ctx: &egui::Context) {
        self.action_menu = None;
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
        if self.action_menu.is_some() {
            let (esc, down, up, enter, _tab) = ctx.input_mut(|i| {
                let esc = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
                let down = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
                let up = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
                let enter = i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                let tab = i.consume_key(egui::Modifiers::NONE, egui::Key::Tab);
                (esc, down, up, enter, tab)
            });

            if esc {
                self.action_menu = None;
                self.focus_input_on_show = true;
                self.move_cursor_to_end = true;
                return;
            }

            if let Some(menu) = self.action_menu.as_mut() {
                if down && !menu.items.is_empty() {
                    let next = (menu.selected_index + 1).min(menu.items.len() - 1);
                    if next != menu.selected_index {
                        menu.selected_index = next;
                        menu.scroll_to_selection = true;
                    }
                }

                if up && menu.selected_index > 0 {
                    menu.selected_index -= 1;
                    menu.scroll_to_selection = true;
                }
            }

            if enter {
                let selected = self
                    .action_menu
                    .as_ref()
                    .and_then(|menu| menu.items.get(menu.selected_index).cloned());
                self.action_menu = None;
                if let Some(item) = selected {
                    self.activate_item(item);
                }
                self.focus_input_on_show = true;
                self.move_cursor_to_end = true;
            }
            return;
        }

        let (esc, down, up, enter, open_actions) = ctx.input_mut(|i| {
            let esc = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            let down = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
            let up = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
            let enter = i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
            let tab = i.consume_key(egui::Modifiers::NONE, egui::Key::Tab);
            let cmd_k = i.consume_key(egui::Modifiers::COMMAND, egui::Key::K);
            (esc, down, up, enter, tab || cmd_k)
        });

        if esc {
            self.action_menu = None;
            self.hide_window(ctx);
            return;
        }

        if open_actions {
            if let Some(item) = self.results.get(self.selected_index).cloned()
                && item.has_secondary_actions
            {
                self.dispatch_secondary_actions(item);
            }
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

fn render_action_row(
    ui: &mut egui::Ui,
    item: &ActionItem,
    is_selected: bool,
    scroll_to: &mut bool,
) -> egui::Response {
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
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(44, 46, 58))
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(badge)
                                        .size(11.0)
                                        .color(egui::Color32::from_rgb(175, 195, 235)),
                                );
                            });
                    });
                }
            });
        })
        .response
        .interact(egui::Sense::click());

    if is_selected && *scroll_to {
        row_response.scroll_to_me(None);
        *scroll_to = false;
    }

    if row_response.hovered() && !is_selected {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    row_response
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
                UiEvent::ActionMenu {
                    request_id,
                    title,
                    items,
                } => {
                    if request_id == self.current_request_id && !items.is_empty() {
                        self.action_menu = Some(ActionMenuState {
                            title,
                            items,
                            selected_index: 0,
                            scroll_to_selection: false,
                        });
                    }
                }
                UiEvent::Executed {
                    request_id,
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
                    ExecutionOutcome::ShowActions { title, items } => {
                        if request_id == self.current_request_id && !items.is_empty() {
                            self.action_menu = Some(ActionMenuState {
                                title,
                                items,
                                selected_index: 0,
                                scroll_to_selection: false,
                            });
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

                        let input_enabled = self.action_menu.is_none();
                        let mut output = ui
                            .add_enabled_ui(input_enabled, |ui| {
                                egui::TextEdit::singleline(&mut self.query)
                                    .id(input_id)
                                    .hint_text(
                                        "Type a command: repo, docker, cmd, config, port, uuid, epoch, b64...",
                                    )
                                    .desired_width(f32::INFINITY)
                                    .frame(egui::Frame::NONE)
                                    .font(egui::TextStyle::Heading)
                                    .show(ui)
                            })
                            .inner;

                        if input_enabled && self.focus_input_on_show {
                            output.response.request_focus();
                            self.focus_input_on_show = false;
                        }

                        if self.move_cursor_to_end {
                            output.state.cursor.set_char_range(Some(end_cursor));
                            output.state.store(ui.ctx(), output.response.id);
                            self.move_cursor_to_end = false;
                            ui.ctx().request_repaint();
                        }

                        if input_enabled && output.response.changed() {
                            self.status = None;
                            self.dispatch_query();
                        }
                    });
                });

                ui.add_space(10.0);

                let footer_height = 26.0;
                let list_height = (ui.available_height() - footer_height - 8.0).max(80.0);
                let mut clicked_item: Option<ActionItem> = None;
                let mut close_menu_after_click = false;

                if let Some(menu) = self.action_menu.as_mut() {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(30, 32, 40))
                        .corner_radius(egui::CornerRadius::same(8))
                        .stroke(egui::Stroke::new(
                            1.0,
                            egui::Color32::from_rgb(64, 72, 94),
                        ))
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(&menu.title)
                                        .strong()
                                        .size(13.0)
                                        .color(egui::Color32::from_rgb(190, 210, 250)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        egui::Frame::new()
                                            .fill(egui::Color32::from_rgb(44, 46, 58))
                                            .corner_radius(egui::CornerRadius::same(6))
                                            .inner_margin(egui::Margin::symmetric(8, 2))
                                            .show(ui, |ui| {
                                                ui.label(
                                                    egui::RichText::new("Esc Back")
                                                        .size(11.0)
                                                        .color(egui::Color32::from_rgb(
                                                            175, 195, 235,
                                                        )),
                                                );
                                            });
                                    },
                                );
                            });
                        });

                    ui.add_space(6.0);
                    let menu_list_height = (list_height - 34.0).max(60.0);
                    egui::ScrollArea::vertical()
                        .id_salt("action_menu_scroll")
                        .max_height(menu_list_height)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (idx, item) in menu.items.iter().enumerate() {
                                let is_selected = idx == menu.selected_index;
                                let row_response = render_action_row(
                                    ui,
                                    item,
                                    is_selected,
                                    &mut menu.scroll_to_selection,
                                );
                                if row_response.clicked() {
                                    menu.selected_index = idx;
                                    clicked_item = Some(item.clone());
                                    close_menu_after_click = true;
                                }
                                ui.add_space(4.0);
                            }
                        });
                } else {
                    egui::ScrollArea::vertical()
                        .id_salt("results_scroll")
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
                                let row_response = render_action_row(
                                    ui,
                                    item,
                                    is_selected,
                                    &mut self.scroll_to_selection,
                                );

                                if row_response.clicked() {
                                    self.selected_index = idx;
                                    clicked_item = Some(item.clone());
                                }

                                ui.add_space(4.0);
                            }
                        });
                }

                if close_menu_after_click {
                    self.action_menu = None;
                    self.focus_input_on_show = true;
                    self.move_cursor_to_end = true;
                }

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
                        let hint = if self.action_menu.is_some() {
                            "Up/Down Choose  •  Enter Run Action  •  Esc Back"
                        } else if self
                            .results
                            .get(self.selected_index)
                            .is_some_and(|item| item.has_secondary_actions)
                        {
                            "Up/Down Navigate  •  Enter Execute  •  Tab / Cmd+K Actions  •  Esc Hide  •  Option+Space Toggle"
                        } else {
                            "Up/Down Navigate  •  Enter Execute  •  Esc Hide  •  Option+Space Toggle"
                        };
                        ui.label(
                            egui::RichText::new(hint)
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
