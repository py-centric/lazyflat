#![forbid(unsafe_code)]
//! GPUI workspace UI for `lazyflat-gpui`.
//!
//! Features live search & filter chips, full Flatpak CLI parity actions with
//! streaming background execution, Flathub search/install, and full vertical
//! scrolling with keyboard Up/Down/PageUp/PageDown navigation.

use std::time::Duration;

use gpui::{
    Context, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render,
    ScrollHandle, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px, rgb,
};

use crate::commands::{CommandRunner, FlatpakAction, LogKind};
use crate::flatpak::{PermissionCategory, RiskLevel, load_installed_flatpaks};
use crate::state::{ActiveInput, FilterChip, LazyflatState};

const BG_BASE: u32 = 0x10131A;
const BG_SURFACE: u32 = 0x181D27;
const BG_CARD: u32 = 0x222938;
const ACCENT: u32 = 0x8B5CF6;
const TEXT_PRIMARY: u32 = 0xF3F4F6;
const TEXT_MUTED: u32 = 0x9CA3AF;
const GREEN: u32 = 0x22C55E;
const AMBER: u32 = 0xF59E0B;
const RED: u32 = 0xEF4444;
const PAGE_STEP: isize = 8;

pub struct LazyflatWorkspace {
    pub focus_handle: FocusHandle,
    pub state: LazyflatState,
    pub runner: CommandRunner,
    pub list_scroll: ScrollHandle,
    pub inspector_scroll: ScrollHandle,
    pub log_scroll: ScrollHandle,
    pub flathub_scroll: ScrollHandle,
}

impl LazyflatWorkspace {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let (apps, status_line) = load_installed_flatpaks();
        Self {
            focus_handle: cx.focus_handle(),
            state: LazyflatState::new(apps, status_line),
            runner: CommandRunner::new(),
            list_scroll: ScrollHandle::new(),
            inspector_scroll: ScrollHandle::new(),
            log_scroll: ScrollHandle::new(),
            flathub_scroll: ScrollHandle::new(),
        }
    }

    fn reload(&mut self) {
        let (apps, status_line) = load_installed_flatpaks();
        self.state.apps = apps;
        self.state.status_line = status_line;
        self.state.ensure_valid_selection();
    }

    fn run_action(&mut self, action: FlatpakAction, cx: &mut Context<Self>) {
        match self.runner.start_action(action) {
            Ok(msg) => {
                self.state.status_line = msg;
                if self.runner.running {
                    self.spawn_runner_poller(cx);
                }
            }
            Err(err) => {
                self.state.status_line = err;
            }
        }
        cx.notify();
    }

    fn spawn_runner_poller(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let keep_going = this
                    .update(cx, |ws, cx| {
                        let (changed, completed) = ws.runner.poll();
                        if let Some(done) = completed {
                            let should_reload = ws.state.apply_completed_action(&done);
                            if should_reload {
                                ws.reload();
                            }
                            cx.notify();
                        } else if changed {
                            cx.notify();
                        }
                        ws.runner.running
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        let has_cmd_mod = mods.control || mods.alt || mods.platform;

        match key {
            "up" => {
                if let Some(pos) = self.state.move_selection(-1) {
                    self.list_scroll.scroll_to_item(pos);
                    cx.notify();
                }
            }
            "down" => {
                if let Some(pos) = self.state.move_selection(1) {
                    self.list_scroll.scroll_to_item(pos);
                    cx.notify();
                }
            }
            "pageup" => {
                if let Some(pos) = self.state.move_selection(-PAGE_STEP) {
                    self.list_scroll.scroll_to_item(pos);
                    cx.notify();
                }
            }
            "pagedown" => {
                if let Some(pos) = self.state.move_selection(PAGE_STEP) {
                    self.list_scroll.scroll_to_item(pos);
                    cx.notify();
                }
            }
            "backspace" => {
                self.state.backspace_input();
                cx.notify();
            }
            "escape" => {
                self.state.clear_active_input();
                cx.notify();
            }
            "enter" => {
                if self.state.active_input == ActiveInput::FlathubSearch {
                    let q = self.state.flathub_query.clone();
                    if !q.trim().is_empty() {
                        self.run_action(FlatpakAction::FlathubSearch(q), cx);
                    }
                }
            }
            _ if !has_cmd_mod => {
                if let Some(ch) = &event.keystroke.key_char
                    && !ch.chars().any(char::is_control)
                {
                    self.state.push_input_str(ch);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn risk_color(level: RiskLevel) -> u32 {
        match level {
            RiskLevel::Low => GREEN,
            RiskLevel::Medium => AMBER,
            RiskLevel::High | RiskLevel::Critical => RED,
        }
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_id = self.state.selected_app().map(|a| a.app_id.clone());
        let search_border = if self.state.active_input == ActiveInput::Search {
            ACCENT
        } else {
            BG_CARD
        };
        let flathub_border = if self.state.active_input == ActiveInput::FlathubSearch {
            ACCENT
        } else {
            BG_CARD
        };

        let mut chips = div().flex().flex_row().flex_wrap().gap_2();
        for chip in FilterChip::ALL {
            let active = self.state.filter == chip;
            chips = chips.child(
                div()
                    .id(chip.label())
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if active { ACCENT } else { BG_CARD }))
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .on_click(cx.listener(move |this, _ev, window, cx| {
                        this.state.set_filter(chip);
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }))
                    .child(chip.label()),
            );
        }

        let sel_upd = selected_id.clone();
        let sel_launch = selected_id.clone();
        let sel_inspect = selected_id.clone();
        let sel_uninst = selected_id;

        div()
            .flex()
            .flex_col()
            .gap_2()
            .px_4()
            .py_2()
            .bg(rgb(BG_SURFACE))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .id("search-input")
                            .flex_1()
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(BG_BASE))
                            .border_1()
                            .border_color(rgb(search_border))
                            .cursor_text()
                            .text_xs()
                            .text_color(rgb(if self.state.search_query.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.state.active_input = ActiveInput::Search;
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            }))
                            .child(if self.state.search_query.is_empty() {
                                "Filter installed (name, app ID, branch, origin)...".to_string()
                            } else {
                                format!("Filter: {}_", self.state.search_query)
                            }),
                    )
                    .child(
                        div()
                            .id("flathub-input")
                            .flex_1()
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .bg(rgb(BG_BASE))
                            .border_1()
                            .border_color(rgb(flathub_border))
                            .cursor_text()
                            .text_xs()
                            .text_color(rgb(if self.state.flathub_query.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                this.state.active_input = ActiveInput::FlathubSearch;
                                window.focus(&this.focus_handle, cx);
                                cx.notify();
                            }))
                            .child(if self.state.flathub_query.is_empty() {
                                "Search Flathub (type query + Enter)...".to_string()
                            } else {
                                format!("Flathub: {}_", self.state.flathub_query)
                            }),
                    )
                    .child(
                        div()
                            .id("flathub-search-btn")
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(rgb(ACCENT))
                            .text_xs()
                            .on_click(cx.listener(|this, _ev, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                let q = this.state.flathub_query.clone();
                                this.run_action(FlatpakAction::FlathubSearch(q), cx);
                            }))
                            .child("Search Flathub"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(chips)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                div()
                                    .id("btn-check-updates")
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(BG_CARD))
                                    .text_xs()
                                    .on_click(cx.listener(|this, _ev, _win, cx| {
                                        this.run_action(FlatpakAction::CheckUpdates, cx);
                                    }))
                                    .child("Check Updates"),
                            )
                            .child(
                                div()
                                    .id("btn-update-all")
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(GREEN))
                                    .text_xs()
                                    .text_color(rgb(0x0B0A10))
                                    .on_click(cx.listener(|this, _ev, _win, cx| {
                                        this.run_action(FlatpakAction::UpdateAll, cx);
                                    }))
                                    .child("Update All"),
                            )
                            .child(
                                div()
                                    .id("btn-update-selected")
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(BG_CARD))
                                    .text_xs()
                                    .on_click(cx.listener(move |this, _ev, _win, cx| {
                                        if let Some(id) = sel_upd.clone() {
                                            this.run_action(FlatpakAction::UpdateSelected(id), cx);
                                        }
                                    }))
                                    .child("Update Selected"),
                            )
                            .child(
                                div()
                                    .id("btn-launch-selected")
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(ACCENT))
                                    .text_xs()
                                    .on_click(cx.listener(move |this, _ev, _win, cx| {
                                        if let Some(id) = sel_launch.clone() {
                                            this.run_action(FlatpakAction::LaunchApp(id), cx);
                                        }
                                    }))
                                    .child("Launch App"),
                            )
                            .child(
                                div()
                                    .id("btn-inspect-perms")
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(BG_CARD))
                                    .text_xs()
                                    .on_click(cx.listener(move |this, _ev, _win, cx| {
                                        if let Some(id) = sel_inspect.clone() {
                                            this.run_action(
                                                FlatpakAction::InspectPermissions(id),
                                                cx,
                                            );
                                        }
                                    }))
                                    .child("Inspect Permissions"),
                            )
                            .child(
                                div()
                                    .id("btn-uninstall-selected")
                                    .px_2()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(RED))
                                    .text_xs()
                                    .on_click(cx.listener(move |this, _ev, _win, cx| {
                                        if let Some(id) = sel_uninst.clone() {
                                            this.run_action(FlatpakAction::Uninstall(id), cx);
                                        }
                                    }))
                                    .child("Uninstall"),
                            ),
                    ),
            )
    }

    fn render_app_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let visible = self.state.filtered_indices();
        let mut list = div()
            .id("app-list-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .flex()
            .flex_col()
            .gap_2()
            .pr_1();

        if visible.is_empty() {
            list = list.child(
                div()
                    .p_3()
                    .rounded_md()
                    .bg(rgb(BG_CARD))
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child("No Flatpak records match current search/filter."),
            );
            return list;
        }

        for idx in visible {
            let Some(app) = self.state.apps.get(idx) else {
                continue;
            };
            let selected = self.state.selected_idx == idx;
            let score = app.risk_score();
            let level = app.risk_level();
            let badge_color = Self::risk_color(level);
            let kind_tag = if app.is_runtime { "RT" } else { "APP" };

            list = list.child(
                div()
                    .id(("flatpak-app", idx))
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .p_3()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if selected { 0x312652 } else { BG_CARD }))
                    .on_click(cx.listener(move |this, _ev, window, cx| {
                        this.state.selected_idx = idx;
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(format!("[{kind_tag}] {}", app.name)),
                            )
                            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(format!(
                                "{} | {} | {} ({})",
                                app.app_id, app.branch, app.origin, app.version
                            ))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .gap_1()
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(rgb(badge_color))
                                    .text_xs()
                                    .text_color(rgb(0x0B0A10))
                                    .child(format!("{} ({score})", level.label())),
                            )
                            .when_some(app.update_available.clone(), |el, ver| {
                                el.child(
                                    div()
                                        .px_2()
                                        .rounded_sm()
                                        .bg(rgb(AMBER))
                                        .text_xs()
                                        .text_color(rgb(0x0B0A10))
                                        .child(format!("UPD {ver}")),
                                )
                            }),
                    ),
            );
        }
        list
    }

    fn render_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(app) = self.state.selected_app() else {
            return div()
                .flex_1()
                .min_h_0()
                .p_4()
                .rounded_md()
                .bg(rgb(BG_SURFACE))
                .text_sm()
                .text_color(rgb(TEXT_MUTED))
                .child("Select a Flatpak application to inspect sandbox permissions.")
                .into_any_element();
        };

        let score = app.risk_score();
        let level = app.risk_level();
        let badge_color = Self::risk_color(level);
        let override_cmd = app.override_preview_command();

        let categories = [
            PermissionCategory::Filesystem,
            PermissionCategory::Network,
            PermissionCategory::Device,
            PermissionCategory::Socket,
        ];

        let mut perms_col = div().flex().flex_col().gap_2();
        for cat in categories {
            let matching: Vec<(usize, &crate::flatpak::PermissionEntry)> = app
                .permissions
                .iter()
                .enumerate()
                .filter(|(_, p)| p.category == cat)
                .collect();
            if matching.is_empty() {
                continue;
            }
            let mut cat_card = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_3()
                .rounded_md()
                .bg(rgb(BG_CARD))
                .child(div().text_xs().text_color(rgb(ACCENT)).child(cat.label()));

            for (p_idx, perm) in matching {
                let enabled = perm.enabled;
                let selected_app = self.state.selected_idx;
                cat_card =
                    cat_card.child(
                        div()
                            .id(("perm-toggle", p_idx))
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .py_1()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _ev, _win, cx| {
                                this.state.toggle_permission(selected_app, p_idx);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(div().text_sm().text_color(rgb(TEXT_PRIMARY)).child(
                                        format!("{} (+{} risk)", perm.token, perm.risk_weight),
                                    ))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_MUTED))
                                            .child(perm.explanation.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(rgb(if enabled { RED } else { GREEN }))
                                    .text_xs()
                                    .text_color(rgb(0x0B0A10))
                                    .child(if enabled { "GRANTED" } else { "REVOKED" }),
                            ),
                    );
            }
            perms_col = perms_col.child(cat_card);
        }

        let mut flathub_box = div().flex().flex_col().gap_1();
        if !self.state.flathub_results.is_empty() {
            flathub_box =
                flathub_box.child(div().text_xs().text_color(rgb(ACCENT)).child(format!(
                    "Flathub Search Results ({})",
                    self.state.flathub_results.len()
                )));
            for (idx, res) in self.state.flathub_results.iter().take(25).enumerate() {
                let install_id = res.app_id.clone();
                flathub_box = flathub_box.child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .p_2()
                        .rounded_sm()
                        .bg(rgb(BG_CARD))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .child(format!("{} ({})", res.name, res.app_id)),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(TEXT_MUTED))
                                        .child(res.description.clone()),
                                ),
                        )
                        .child(
                            div()
                                .id(("flathub-install", idx))
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .cursor_pointer()
                                .bg(rgb(GREEN))
                                .text_xs()
                                .text_color(rgb(0x0B0A10))
                                .on_click(cx.listener(move |this, _ev, _win, cx| {
                                    this.run_action(
                                        FlatpakAction::FlathubInstall(install_id.clone()),
                                        cx,
                                    );
                                }))
                                .child("Install"),
                        ),
                );
            }
        }

        div()
            .id("inspector-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.inspector_scroll)
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .rounded_md()
            .bg(rgb(BG_SURFACE))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_base()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .child(format!("{} - {}", app.name, app.app_id)),
                            )
                            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(format!(
                                "{} | branch={} | origin={}",
                                app.description, app.branch, app.origin
                            ))),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(badge_color))
                            .text_xs()
                            .text_color(rgb(0x0B0A10))
                            .child(format!("Risk: {score}/100 ({})", level.label())),
                    ),
            )
            .child(perms_col)
            .child(
                div()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(BG_BASE))
                    .text_xs()
                    .text_color(rgb(0xD8B4FE))
                    .child(format!("Toggle Preview Command: {override_cmd}")),
            )
            .child(
                div()
                    .id("flathub-results-scroll")
                    .overflow_y_scroll()
                    .track_scroll(&self.flathub_scroll)
                    .child(flathub_box),
            )
            .into_any_element()
    }

    fn render_log_pane(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut lines = div().flex().flex_col().gap_1();
        for entry in &self.runner.logs {
            let color = match entry.kind {
                LogKind::Info => TEXT_MUTED,
                LogKind::Command => ACCENT,
                LogKind::Stdout => TEXT_PRIMARY,
                LogKind::Stderr => RED,
            };
            lines = lines.child(div().text_xs().text_color(rgb(color)).child(format!(
                "{} {}",
                entry.kind.prefix(),
                entry.text
            )));
        }

        div()
            .flex()
            .flex_col()
            .gap_1()
            .px_4()
            .pb_2()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                        if self.runner.running {
                            "Live Command Log (running...)"
                        } else {
                            "Live Command Log (Up/Down/PageUp/PageDown to navigate list)"
                        },
                    ))
                    .child(
                        div()
                            .id("clear-log-btn")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(rgb(BG_CARD))
                            .text_xs()
                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                this.runner.clear_logs();
                                cx.notify();
                            }))
                            .child("Clear Log"),
                    ),
            )
            .child(
                div()
                    .id("command-log-scroll")
                    .h(px(140.0))
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.log_scroll)
                    .p_2()
                    .rounded_md()
                    .bg(rgb(0x0B0E14))
                    .child(lines),
            )
    }
}

impl Render for LazyflatWorkspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("lazyflat-root")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(rgb(BG_BASE))
            .text_color(rgb(TEXT_PRIMARY))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .px_4()
                    .py_3()
                    .bg(rgb(0x161326))
                    .child(
                        div()
                            .text_lg()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child("PyCentric Lazyflat - Flatpak Manager & Sandbox Inspector"),
                    )
                    .child(
                        div()
                            .id("reload-apps")
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .bg(rgb(ACCENT))
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .on_click(cx.listener(|this, _ev, _win, cx| {
                                this.reload();
                                cx.notify();
                            }))
                            .child("Refresh Flatpaks"),
                    ),
            )
            .child(self.render_toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .p_4()
                    .flex()
                    .flex_row()
                    .gap_4()
                    .child(
                        div()
                            .w_1_3()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(self.render_app_list(cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .flex_col()
                            .child(self.render_inspector(cx)),
                    ),
            )
            .child(self.render_log_pane(cx))
            .child(
                div()
                    .px_4()
                    .py_2()
                    .bg(rgb(BG_SURFACE))
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(self.state.status_line.clone()),
            )
    }
}
