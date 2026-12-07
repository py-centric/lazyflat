#![forbid(unsafe_code)]
//! Native GPUI desktop companion entrypoint for Lazyflat (`lazyflat-gpui`).

use gpui::{App, Bounds, WindowBounds, WindowOptions, prelude::*, px, size};
use gpui_platform::application;

use lazyflat_gpui::ui::LazyflatWorkspace;

fn main() {
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1240.0), px(800.0)), cx);
        let _ = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_window, cx| cx.new(|_cx| LazyflatWorkspace::new()),
        );
        cx.activate(true);
    });
}
