#![forbid(unsafe_code)]
//! GPUI workspace UI for `lazyflat-gpui`.

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, Window, div, rgb,
};

use crate::flatpak::{
    FlatpakAppRecord, PermissionCategory, RiskLevel, launch_flatpak_app, load_installed_flatpaks,
};

const BG_BASE: u32 = 0x10131A;
const BG_SURFACE: u32 = 0x181D27;
const BG_CARD: u32 = 0x222938;
const ACCENT: u32 = 0x8B5CF6;
const TEXT_PRIMARY: u32 = 0xF3F4F6;
const TEXT_MUTED: u32 = 0x9CA3AF;
const GREEN: u32 = 0x22C55E;
const AMBER: u32 = 0xF59E0B;
const RED: u32 = 0xEF4444;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RiskFilter {
    All,
    HighRisk,
}

pub struct LazyflatWorkspace {
    pub apps: Vec<FlatpakAppRecord>,
    pub selected_idx: usize,
    pub filter: RiskFilter,
    pub status_line: String,
}

impl LazyflatWorkspace {
    pub fn new() -> Self {
        let (apps, status_line) = load_installed_flatpaks();
        Self {
            apps,
            selected_idx: 0,
            filter: RiskFilter::All,
            status_line,
        }
    }

    fn reload(&mut self) {
        let (apps, status_line) = load_installed_flatpaks();
        self.apps = apps;
        self.selected_idx = 0;
        self.status_line = status_line;
    }

    fn risk_color(level: RiskLevel) -> u32 {
        match level {
            RiskLevel::Low => GREEN,
            RiskLevel::Medium => AMBER,
            RiskLevel::High | RiskLevel::Critical => RED,
        }
    }

    fn render_app_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = div().flex().flex_col().gap_2();
        for (idx, app) in self.apps.iter().enumerate() {
            if self.filter == RiskFilter::HighRisk && app.risk_score() < 50 {
                continue;
            }
            let selected = self.selected_idx == idx;
            let score = app.risk_score();
            let level = app.risk_level();
            let badge_color = Self::risk_color(level);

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
                    .on_click(cx.listener(move |this, _ev, _win, cx| {
                        this.selected_idx = idx;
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
                                    .child(app.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child(format!("{} ({})", app.app_id, app.version)),
                            ),
                    )
                    .child(
                        div()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(badge_color))
                            .text_xs()
                            .text_color(rgb(0x0B0A10))
                            .child(format!("{} ({score})", level.label())),
                    ),
            );
        }
        list
    }

    fn render_inspector(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(app) = self.apps.get(self.selected_idx) else {
            return div()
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
        let app_id = app.app_id.clone();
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
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(ACCENT))
                        .child(cat.label()),
                );

            for (p_idx, perm) in matching {
                let enabled = perm.enabled;
                let selected_app = self.selected_idx;
                cat_card = cat_card.child(
                    div()
                        .id(("perm-toggle", p_idx))
                        .flex()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .py_1()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _ev, _win, cx| {
                            if let Some(a) = this.apps.get_mut(selected_app)
                                && let Some(p) = a.permissions.get_mut(p_idx)
                            {
                                p.enabled = !p.enabled;
                                let cat_label = p.category.label();
                                let tok = p.token.clone();
                                let score = a.risk_score();
                                this.status_line = format!(
                                    "Preview toggled {cat_label}={tok} -> Sandbox Risk Score: {score}/100"
                                );
                            }
                            cx.notify();
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .child(format!("{} (+{} risk)", perm.token, perm.risk_weight)),
                                )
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

        div()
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
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(TEXT_MUTED))
                                    .child(app.description.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(rgb(badge_color))
                                    .text_xs()
                                    .text_color(rgb(0x0B0A10))
                                    .child(format!("Risk: {score}/100 ({})", level.label())),
                            )
                            .child(
                                div()
                                    .id("launch-flatpak-btn")
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(ACCENT))
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .on_click(cx.listener(move |this, _ev, _win, cx| {
                                        match launch_flatpak_app(&app_id) {
                                            Ok(pid) => {
                                                this.status_line =
                                                    format!("Launched {app_id} (PID {pid})");
                                            }
                                            Err(e) => {
                                                this.status_line = format!("Launch error: {e}");
                                            }
                                        }
                                        cx.notify();
                                    }))
                                    .child("Launch App"),
                            ),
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
            .into_any_element()
    }
}

impl Default for LazyflatWorkspace {
    fn default() -> Self {
        Self::new()
    }
}

impl Render for LazyflatWorkspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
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
                            .child("PyCentric Lazyflat - Flatpak Sandbox & Permission Inspector"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(
                                div()
                                    .id("filter-toggle")
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(rgb(BG_CARD))
                                    .text_xs()
                                    .text_color(rgb(TEXT_PRIMARY))
                                    .on_click(cx.listener(|this, _ev, _win, cx| {
                                        this.filter = match this.filter {
                                            RiskFilter::All => RiskFilter::HighRisk,
                                            RiskFilter::HighRisk => RiskFilter::All,
                                        };
                                        cx.notify();
                                    }))
                                    .child(match self.filter {
                                        RiskFilter::All => "Filter: All Apps",
                                        RiskFilter::HighRisk => "Filter: High Risk (>=50)",
                                    }),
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
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .p_4()
                    .flex()
                    .flex_row()
                    .gap_4()
                    .child(div().w_1_3().child(self.render_app_list(cx)))
                    .child(div().flex_1().child(self.render_inspector(cx))),
            )
            .child(
                div()
                    .px_4()
                    .py_2()
                    .bg(rgb(BG_SURFACE))
                    .text_xs()
                    .text_color(rgb(TEXT_MUTED))
                    .child(self.status_line.clone()),
            )
    }
}
