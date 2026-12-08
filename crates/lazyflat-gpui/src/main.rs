#![forbid(unsafe_code)]
//! Native GPUI desktop companion entrypoint for Lazyflat (`lazyflat-gpui`).

use gpui::{App, Bounds, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;

use lazyflat_gpui::ui::LazyflatWorkspace;

fn main() {
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.0), px(840.0)), cx);
        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| {
                cx.new(|cx| {
                    let ws = LazyflatWorkspace::new(cx);
                    window.focus(&ws.focus_handle, cx);
                    ws
                })
            },
        );
        cx.activate(true);
    });
}
