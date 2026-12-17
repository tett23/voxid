//! Desktop application of voxid built on GPUI
//! (docs/adr/0004-gpui-shell-and-2d-waveform-view.md).

mod app;

#[cfg(feature = "native-window")]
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

#[cfg(not(feature = "native-window"))]
fn main() {
    // Keep `app::VoxidApp` referenced so the GPUI view layer is always compiled.
    let _ = std::any::type_name::<app::VoxidApp>();
    println!(
        "voxid-gui {} (build with `--features native-window` to launch OS window)",
        voxid::VERSION
    );
}
