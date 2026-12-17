//! Desktop and browser trial application of voxid built on GPUI
//! (docs/adr/0004-gpui-shell-and-2d-waveform-view.md,
//! docs/adr/0007-wasm-browser-trial-and-wasi-build.md).

#![cfg_attr(target_family = "wasm", no_main)]

mod app;
#[cfg(target_family = "wasm")]
pub mod web_bridge;

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn wasm_main() {
    use app::VoxidApp;
    use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};

    gpui_platform::web_init();
    gpui_platform::single_threaded_web().run(|cx| {
        let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(VoxidApp::new),
        )
        .detach();
    });
}

#[cfg(all(not(target_family = "wasm"), feature = "native-window"))]
fn main() {
    use app::VoxidApp;
    use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
    use gpui_platform::application;

    application().run(|cx| {
        let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_, cx| cx.new(VoxidApp::new),
        )
        .expect("failed to open voxid-gui window");
    });
}

#[cfg(all(not(target_family = "wasm"), not(feature = "native-window")))]
fn main() {
    // Keep `app::VoxidApp` referenced so the GPUI view layer is always compiled.
    let _ = std::any::type_name::<app::VoxidApp>();
    println!(
        "voxid-gui {} (build with `--features native-window` to launch OS window)",
        voxid::VERSION
    );
}
