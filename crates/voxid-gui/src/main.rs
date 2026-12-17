//! Desktop and browser trial application of voxid built on GPUI
//! (docs/adr/0004-gpui-shell-and-2d-waveform-view.md,
//! docs/adr/0007-wasm-browser-trial-and-wasi-build.md,
//! docs/adr/0009-gui-engine-and-metering-integration.md).

#![cfg_attr(target_family = "wasm", no_main)]

#[cfg(not(target_family = "wasm"))]
fn resolve_cli_config_path() -> std::path::PathBuf {
    let mut args = std::env::args_os().skip(1);
    let mut cli_arg = None;
    while let Some(arg) = args.next() {
        if arg == "--config" || arg == "-c" {
            cli_arg = args.next().map(std::path::PathBuf::from);
            break;
        }
        if let Some(s) = arg.to_str()
            && let Some(rest) = s.strip_prefix("--config=")
        {
            cli_arg = Some(std::path::PathBuf::from(rest));
            break;
        }
    }
    let env_val = std::env::var("VOXID_CONFIG").ok();
    voxid_gui::bridge::resolve_config_path(cli_arg.as_deref(), env_val.as_deref())
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn wasm_main() {
    use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
    use voxid_gui::app::VoxidApp;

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
    use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
    use gpui_platform::application;
    use voxid_gui::app::VoxidApp;

    let config_path = resolve_cli_config_path();
    application().run(move |cx| {
        cx.activate(true);
        let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |_, cx| {
                let path = config_path.clone();
                cx.new(|cx| VoxidApp::new_with_config(cx, path))
            },
        )
        .detach();
    });
}

#[cfg(all(not(target_family = "wasm"), not(feature = "native-window")))]
fn main() {
    let _ = std::any::type_name::<voxid_gui::app::VoxidApp>();
    let _ = resolve_cli_config_path();
    println!(
        "voxid-gui {} (build with `--features native-window` to launch OS window)",
        voxid::VERSION
    );
}
