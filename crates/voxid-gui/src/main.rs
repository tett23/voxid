//! Desktop and browser trial application of voxid built on GPUI
//! (docs/adr/0004-gpui-shell-and-2d-waveform-view.md,
//! docs/adr/0007-wasm-browser-trial-and-wasi-build.md,
//! docs/adr/0009-gui-engine-and-metering-integration.md).

#![cfg_attr(target_family = "wasm", no_main)]
#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

#[cfg(not(target_family = "wasm"))]
const CLI_HELP_TEXT: &str = "Usage: voxid-gui [OPTIONS]

Options:
  -c, --config <PATH>            Path to config.toml (overrides VOXID_CONFIG)
      --render-tray-preview <DIR> Render tray icon snapshots into <DIR> and exit
      --catalog                  Launch standalone UI component catalog window
                                 (requires `--features native-window`; exclusive with
                                 --config/-c and --render-tray-preview)
  -h, --help                     Print this help message and exit

voxid-gui always connects to the voxid daemon and starts it when it is not running.
";

/// Flags removed by root ADR 0226: the GUI no longer embeds the audio engine.
#[cfg(not(target_family = "wasm"))]
const REMOVED_EMBEDDED_FLAGS: [&str; 2] = ["--embedded", "--allow-embedded-fallback"];

#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(feature = "native-window"), allow(dead_code))]
struct GuiCliArgs {
    config_path: std::path::PathBuf,
    render_tray_preview_dir: Option<std::path::PathBuf>,
    /// Warnings to print once before starting (root ADR 0226 section 10).
    warnings: Vec<String>,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Clone, PartialEq, Eq)]
enum CliOutcome {
    Help(&'static str),
    Catalog,
    Run(GuiCliArgs),
}

#[cfg(not(target_family = "wasm"))]
fn parse_cli_args_from<I>(
    args: I,
    env_config: Option<&str>,
    env_embedded: Option<&str>,
    native_window_enabled: bool,
) -> Result<CliOutcome, String>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    let mut args = args.into_iter();
    let mut cli_arg = None;
    let mut saw_config_flag = false;
    let mut render_tray_preview_dir = None;
    let mut saw_render_tray_preview_flag = false;
    let mut catalog_flag = false;
    let mut help_flag = false;

    while let Some(arg) = args.next() {
        if let Some(removed) = REMOVED_EMBEDDED_FLAGS.iter().find(|flag| arg == **flag) {
            return Err(format!(
                "{removed} was removed (root ADR 0226); voxid-gui always connects to the voxid daemon"
            ));
        }
        if arg == "--help" || arg == "-h" {
            help_flag = true;
        } else if arg == "--catalog" {
            catalog_flag = true;
        } else if arg == "--config" || arg == "-c" {
            saw_config_flag = true;
            cli_arg = args.next().map(std::path::PathBuf::from);
        } else if let Some(s) = arg.to_str()
            && let Some(rest) = s.strip_prefix("--config=")
        {
            saw_config_flag = true;
            cli_arg = Some(std::path::PathBuf::from(rest));
        } else if arg == "--render-tray-preview" {
            saw_render_tray_preview_flag = true;
            render_tray_preview_dir = args.next().map(std::path::PathBuf::from);
        } else if let Some(s) = arg.to_str()
            && let Some(rest) = s.strip_prefix("--render-tray-preview=")
        {
            saw_render_tray_preview_flag = true;
            render_tray_preview_dir = Some(std::path::PathBuf::from(rest));
        }
    }

    if help_flag {
        return Ok(CliOutcome::Help(CLI_HELP_TEXT));
    }

    if catalog_flag {
        let mut conflicts = Vec::new();
        if saw_config_flag {
            conflicts.push("--config/-c");
        }
        if saw_render_tray_preview_flag {
            conflicts.push("--render-tray-preview");
        }
        if !conflicts.is_empty() {
            return Err(format!(
                "--catalog cannot be combined with {}",
                conflicts.join(", ")
            ));
        }
        if !native_window_enabled {
            return Err(
                "--catalog requires building voxid-gui with `--features native-window`".to_string(),
            );
        }
        return Ok(CliOutcome::Catalog);
    }

    let warnings = env_embedded
        .map(|_| "VOXID_EMBEDDED is ignored (root ADR 0226)".to_string())
        .into_iter()
        .collect();
    Ok(CliOutcome::Run(GuiCliArgs {
        config_path: voxid_gui::bridge::resolve_config_path(cli_arg.as_deref(), env_config),
        render_tray_preview_dir,
        warnings,
    }))
}

/// Waits for the GUI this process replaces to exit before reading the config,
/// connecting to the daemon, or showing the tray icon (root ADR 0227 section 6).
#[cfg(not(target_family = "wasm"))]
fn wait_for_replaced_gui() {
    use voxid_gui::gui_restart::{
        GUI_RESTART_WAIT_PID_ENV, GUI_RESTART_WAIT_TIMEOUT_MS, parse_wait_pid, wait_for_pid_exit,
    };
    let Some(pid) = parse_wait_pid(std::env::var_os(GUI_RESTART_WAIT_PID_ENV).as_deref()) else {
        return;
    };
    let timeout = std::time::Duration::from_millis(GUI_RESTART_WAIT_TIMEOUT_MS);
    if !wait_for_pid_exit(pid, timeout) {
        eprintln!(
            "warning: previous GUI (PID {pid}) did not exit within {GUI_RESTART_WAIT_TIMEOUT_MS} ms; starting anyway"
        );
    }
}

#[cfg(not(target_family = "wasm"))]
fn parse_cli_args() -> CliOutcome {
    let env_val = std::env::var("VOXID_CONFIG").ok();
    let env_embedded = std::env::var("VOXID_EMBEDDED").ok();
    match parse_cli_args_from(
        std::env::args_os().skip(1),
        env_val.as_deref(),
        env_embedded.as_deref(),
        cfg!(feature = "native-window"),
    ) {
        Ok(outcome) => {
            if let CliOutcome::Run(args) = &outcome {
                for warning in &args.warnings {
                    eprintln!("warning: {warning}");
                }
            }
            outcome
        }
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
    }
}

#[cfg(not(target_family = "wasm"))]
fn run_render_tray_preview(out_dir: &std::path::Path) -> Result<(), String> {
    let written = voxid_gui::tray::write_tray_snapshot_bundle(out_dir)?;
    let log_path = out_dir.join("tray-preview-log.txt");
    let mut log = format!(
        "voxid-gui {} tray preview\nfiles_written={}\n",
        voxid::VERSION,
        written.len()
    );
    #[cfg(feature = "system-tray")]
    {
        log.push_str("feature_system_tray=enabled\n");
        let snapshot =
            voxid_gui::tray::build_tray_menu_snapshot(voxid_gui::tray::TrayStatusInputs {
                daemon_connected: false,
                daemon_lifecycle: &voxid_gui::tray::DaemonLifecycleState::Disconnected,
                degraded: false,
                master_bypass: false,
                os_muted: false,
                window_visible: true,
                tray_resident: false,
                runtime_mode: voxid::engine::RuntimeMode::AttachedClient,
                status: None,
                cpu_usage_pct: None,
            });
        log.push_str(&format!("initial_header={}\n", snapshot.header_label));
        // Native tray registration requires an active main-thread event loop on macOS
        // and a D-Bus StatusNotifierWatcher / desktop session on Linux.
        if cfg!(target_os = "macos") {
            log.push_str("native_tray_smoke=deferred_to_event_loop\n");
        } else {
            match voxid_gui::tray_native::NativeTrayBackend::new(&snapshot) {
                Ok(_backend) => {
                    log.push_str("native_tray_smoke=ok\n");
                }
                Err(err) => {
                    log.push_str(&format!("native_tray_smoke=unavailable:{err}\n"));
                }
            }
        }
    }
    #[cfg(not(feature = "system-tray"))]
    {
        log.push_str("feature_system_tray=disabled\n");
    }
    std::fs::write(&log_path, &log)
        .map_err(|err| format!("failed to write {}: {err}", log_path.display()))?;
    print!("{log}");
    Ok(())
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(inline_js = r#"
export function read_root_font_size_px() {
  try {
    const raw = window.getComputedStyle(document.documentElement).fontSize;
    const parsed = Number.parseFloat(raw);
    return Number.isFinite(parsed) && parsed > 0 ? parsed : 16.0;
  } catch (_err) {
    return 16.0;
  }
}
"#)]
extern "C" {
    fn read_root_font_size_px() -> f32;
}

#[cfg(target_family = "wasm")]
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn wasm_main() {
    use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
    use voxid_gui::app::VoxidApp;

    voxid::profiler::alloc::set_thread_kind(voxid::profiler::ThreadKind::Ui);
    gpui_platform::web_init();
    let initial_text_scale = voxid_gui::ui::normalize_text_scale(
        read_root_font_size_px() / voxid_gui::ui::tokens::BASE_REM_SIZE_PX,
    );
    gpui_platform::single_threaded_web().run(move |cx| {
        let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
        cx.open_window(
            WindowOptions {
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Voxid".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |_, cx| {
                cx.new(|cx| {
                    let mut app = VoxidApp::new(cx);
                    app.ui_text_scale = initial_text_scale;
                    app
                })
            },
        )
        .detach();
    });
}

#[cfg(all(target_os = "macos", feature = "native-window"))]
fn macos_cocoa_screen_rect(display_id: gpui::DisplayId, cx: &gpui::App) -> (f64, f64, f64) {
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
    }

    let target_id = u64::from(display_id) as u32;
    let primary_id = cx.primary_display().map_or_else(
        || unsafe { CGMainDisplayID() },
        |d| u64::from(d.id()) as u32,
    );
    unsafe {
        let primary_rect = CGDisplayBounds(primary_id);
        let target_rect = CGDisplayBounds(target_id);
        let sx = target_rect.origin.x;
        let sy = primary_rect.size.height - (target_rect.origin.y + target_rect.size.height);
        (sx, sy, target_rect.size.height)
    }
}

#[cfg(all(target_os = "macos", feature = "native-window"))]
fn apply_macos_window_frame(x: f64, y: f64, width: f64, height: f64) {
    use std::ffi::{c_char, c_void};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSRect {
        origin: NSPoint,
        size: NSSize,
    }

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    unsafe {
        let ns_app_cls = objc_getClass(c"NSApplication".as_ptr());
        if ns_app_cls.is_null() {
            return;
        }
        let shared_app: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const ());
        let ns_app = shared_app(ns_app_cls, sel_registerName(c"sharedApplication".as_ptr()));
        if ns_app.is_null() {
            return;
        }
        let windows = shared_app(ns_app, sel_registerName(c"orderedWindows".as_ptr()));
        if windows.is_null() {
            return;
        }
        let win = shared_app(windows, sel_registerName(c"firstObject".as_ptr()));
        if win.is_null() {
            return;
        }
        let set_frame: extern "C" fn(*mut c_void, *mut c_void, NSRect, bool) =
            std::mem::transmute(objc_msgSend as *const ());
        let rect = NSRect {
            origin: NSPoint { x, y },
            size: NSSize { width, height },
        };
        set_frame(
            win,
            sel_registerName(c"setFrame:display:".as_ptr()),
            rect,
            true,
        );
    }
}

#[cfg(all(not(target_family = "wasm"), feature = "native-window"))]
struct InitialWindowPlacement {
    display_id: Option<gpui::DisplayId>,
    bounds: gpui::Bounds<gpui::Pixels>,
    #[cfg(target_os = "macos")]
    macos_frame: Option<(f64, f64, f64, f64)>,
}

#[cfg(all(not(target_family = "wasm"), feature = "native-window"))]
fn resolve_initial_window_bounds(
    config_path: &std::path::Path,
    cx: &gpui::App,
) -> InitialWindowPlacement {
    use gpui::{Bounds, point, px, size};

    struct DisplayEntry {
        uuid: Option<String>,
        id: gpui::DisplayId,
        rect: (f32, f32, f32, f32),
    }

    let all_displays = cx.displays();
    let displays_info: Vec<DisplayEntry> = all_displays
        .iter()
        .map(|d| {
            let b = d.bounds();
            DisplayEntry {
                uuid: d.uuid().ok().map(|u| u.to_string()),
                id: d.id(),
                rect: (
                    b.origin.x.into(),
                    b.origin.y.into(),
                    b.size.width.into(),
                    b.size.height.into(),
                ),
            }
        })
        .collect();

    if let Ok(text) = std::fs::read_to_string(config_path)
        && let Ok(cfg) = voxid::config::VoxidConfig::from_toml_str(&text)
        && let Some(wb) = cfg.window_bounds
    {
        if let Some(target_uuid) = wb.display_uuid.as_deref()
            && let Some(entry) = displays_info
                .iter()
                .find(|e| e.uuid.as_deref() == Some(target_uuid))
            && wb.is_visible_within_displays(&[entry.rect])
        {
            #[cfg(target_os = "macos")]
            let macos_frame = {
                let (sx, sy, sh) = macos_cocoa_screen_rect(entry.id, cx);
                Some((
                    sx + f64::from(wb.x),
                    (sy + sh) - (f64::from(wb.y) + f64::from(wb.height)),
                    f64::from(wb.width),
                    f64::from(wb.height),
                ))
            };
            return InitialWindowPlacement {
                display_id: Some(entry.id),
                bounds: Bounds {
                    origin: point(px(wb.x), px(wb.y)),
                    size: size(px(wb.width), px(wb.height)),
                },
                #[cfg(target_os = "macos")]
                macos_frame,
            };
        }

        let rects: Vec<(f32, f32, f32, f32)> = displays_info.iter().map(|e| e.rect).collect();
        if wb.is_visible_within_displays(&rects) {
            #[cfg(target_os = "macos")]
            let macos_frame = displays_info.first().map(|entry| {
                let (sx, sy, sh) = macos_cocoa_screen_rect(entry.id, cx);
                (
                    sx + f64::from(wb.x),
                    (sy + sh) - (f64::from(wb.y) + f64::from(wb.height)),
                    f64::from(wb.width),
                    f64::from(wb.height),
                )
            });
            return InitialWindowPlacement {
                display_id: None,
                bounds: Bounds {
                    origin: point(px(wb.x), px(wb.y)),
                    size: size(px(wb.width), px(wb.height)),
                },
                #[cfg(target_os = "macos")]
                macos_frame,
            };
        }
    }
    InitialWindowPlacement {
        display_id: None,
        bounds: Bounds::centered(None, size(px(1360.0), px(860.0)), cx),
        #[cfg(target_os = "macos")]
        macos_frame: None,
    }
}

#[cfg(all(target_os = "macos", feature = "native-window"))]
gpui::actions!(voxid, [QuitVoxid]);

#[cfg(all(not(target_family = "wasm"), feature = "native-window"))]
fn main() {
    use gpui::{AppContext, WindowBounds, WindowOptions};
    use gpui_platform::application;
    use voxid_gui::app::VoxidApp;

    wait_for_replaced_gui();
    let cli_args = match parse_cli_args() {
        CliOutcome::Help(text) => {
            print!("{text}");
            return;
        }
        CliOutcome::Catalog => {
            let app = application();
            app.run(|cx| {
                voxid::profiler::alloc::set_thread_kind(voxid::profiler::ThreadKind::Ui);
                cx.activate(true);
                #[cfg(target_os = "macos")]
                {
                    voxid_gui::platform::macos_dock::set_macos_dock_icon();
                    cx.bind_keys([gpui::KeyBinding::new("cmd-q", QuitVoxid, None)]);
                    cx.set_menus([gpui::Menu::new("voxid")
                        .items([gpui::MenuItem::action("Quit voxid", QuitVoxid)])]);
                    cx.on_action(|_: &QuitVoxid, cx| cx.quit());
                }
                let bounds =
                    gpui::Bounds::centered(None, gpui::size(gpui::px(1360.0), gpui::px(860.0)), cx);
                cx.open_window(
                    WindowOptions {
                        titlebar: Some(gpui::TitlebarOptions {
                            title: Some("Voxid UI Catalog".into()),
                            ..Default::default()
                        }),
                        window_bounds: Some(WindowBounds::Windowed(bounds)),
                        ..Default::default()
                    },
                    |_, cx| cx.new(|_| voxid_gui::ui::catalog::UiCatalogView::new()),
                )
                .detach();
            });
            return;
        }
        CliOutcome::Run(args) => args,
    };
    if let Some(out_dir) = cli_args.render_tray_preview_dir {
        if let Err(err) = run_render_tray_preview(&out_dir) {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
        return;
    }
    let config_path = cli_args.config_path;
    let app = application();
    let app_slot: std::rc::Rc<std::cell::RefCell<Option<gpui::Entity<VoxidApp>>>> =
        std::rc::Rc::new(std::cell::RefCell::new(None));
    {
        let reopen_slot = std::rc::Rc::clone(&app_slot);
        app.on_reopen(move |cx| {
            let Some(app_entity) = reopen_slot.borrow().clone() else {
                return;
            };
            app_entity.update(cx, |app, cx| {
                app.restore_window_from_hidden();
                voxid_gui::app::apply_tray_resident_show(cx);
                cx.notify();
            });
        });
    }
    let open_app_slot = std::rc::Rc::clone(&app_slot);
    #[cfg(target_os = "macos")]
    let quit_app_slot = std::rc::Rc::clone(&app_slot);
    app.run(move |cx| {
        voxid::profiler::alloc::set_thread_kind(voxid::profiler::ThreadKind::Ui);
        cx.activate(true);
        #[cfg(target_os = "macos")]
        {
            voxid_gui::platform::macos_dock::set_macos_dock_icon();
            cx.bind_keys([gpui::KeyBinding::new("cmd-q", QuitVoxid, None)]);
            cx.set_menus([
                gpui::Menu::new("voxid").items([gpui::MenuItem::action("Quit voxid", QuitVoxid)])
            ]);
            let quit_slot = std::rc::Rc::clone(&quit_app_slot);
            cx.on_action(move |_: &QuitVoxid, cx| {
                let Some(app_entity) = quit_slot.borrow().clone() else {
                    return;
                };
                let (outcome, tray_active) = app_entity.update(cx, |app, cx| {
                    let outcome =
                        app.request_quit(voxid_gui::quit_guard::QuitRequestSource::MenuQuit);
                    let tray_active = app.tray_active;
                    cx.notify();
                    (outcome, tray_active)
                });
                let _ = voxid_gui::app::quit_controller::handle_quit_request_outcome(
                    outcome,
                    tray_active,
                    cx,
                );
            });
        }
        let placement = resolve_initial_window_bounds(&config_path, cx);
        let window_handle = cx.open_window(
            WindowOptions {
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("Voxid".into()),
                    ..Default::default()
                }),
                window_bounds: Some(WindowBounds::Windowed(placement.bounds)),
                display_id: placement.display_id,
                ..Default::default()
            },
            move |_, cx| {
                let path = config_path.clone();
                let entity = cx.new(|cx| VoxidApp::new_with_config(cx, path));
                *open_app_slot.borrow_mut() = Some(entity.clone());
                entity
            },
        );
        #[cfg(target_os = "macos")]
        if let Some((fx, fy, fw, fh)) = placement.macos_frame {
            apply_macos_window_frame(fx, fy, fw, fh);
        }
        #[cfg(feature = "system-tray")]
        start_system_tray_loop(window_handle, cx);
        #[cfg(not(feature = "system-tray"))]
        window_handle.detach();
    });
}

#[cfg(all(
    not(target_family = "wasm"),
    feature = "native-window",
    feature = "system-tray"
))]
fn start_system_tray_loop(
    window_handle: gpui::Task<gpui::Result<gpui::WindowHandle<voxid_gui::app::VoxidApp>>>,
    cx: &mut gpui::App,
) {
    cx.spawn(async move |cx| {
        let Ok(window) = window_handle.await else {
            return;
        };
        let app_entity = cx.update(|cx| window.entity(cx)).ok();
        let Some(app_entity) = app_entity else {
            return;
        };
        let initial = cx.update(|cx| app_entity.read(cx).tray_menu_snapshot());
        let mut tray_backend = match voxid_gui::tray_native::NativeTrayBackend::new(&initial) {
            Ok(backend) => backend,
            Err(err) => {
                eprintln!("warning: system tray unavailable: {err}");
                return;
            }
        };
        cx.update(|cx| {
            cx.set_quit_mode(gpui::QuitMode::Explicit);
            app_entity.update(cx, |app, _| {
                app.tray_active = true;
            });
        });
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            let outcomes = app_entity.update(cx, |app, cx| {
                let outcomes = app.poll_tray_backend(&mut tray_backend);
                if app.window_visible && !outcomes.is_empty() {
                    cx.notify();
                }
                outcomes
            });
            let mut should_quit = false;
            for outcome in outcomes {
                match outcome {
                    voxid_gui::tray::TrayDispatchOutcome::None
                    | voxid_gui::tray::TrayDispatchOutcome::RestartDaemonStarted => {}
                    voxid_gui::tray::TrayDispatchOutcome::SetWindowVisible(visible) => {
                        cx.update(|cx| {
                            if visible {
                                cx.activate(true);
                            } else {
                                cx.hide();
                            }
                        });
                    }
                    voxid_gui::tray::TrayDispatchOutcome::EnterTrayResident => {
                        cx.update(voxid_gui::app::apply_tray_resident_hide);
                    }
                    voxid_gui::tray::TrayDispatchOutcome::ShowWindowFromTray
                    | voxid_gui::tray::TrayDispatchOutcome::ConfirmRestartWhileRecording
                    | voxid_gui::tray::TrayDispatchOutcome::ShowQuitConfirmation
                    | voxid_gui::tray::TrayDispatchOutcome::ShowGuiRestartConfirmation => {
                        cx.update(voxid_gui::app::apply_tray_resident_show);
                    }
                    voxid_gui::tray::TrayDispatchOutcome::RestartGui => {
                        let mut launcher = voxid_gui::gui_restart::OsGuiRestartLauncher;
                        if app_entity.update(cx, |app, _| app.execute_gui_restart(&mut launcher)) {
                            should_quit = true;
                        }
                    }
                    voxid_gui::tray::TrayDispatchOutcome::QuitGuiKeepDaemon
                    | voxid_gui::tray::TrayDispatchOutcome::StopEngineAndQuit => {
                        should_quit = true;
                    }
                }
            }
            if should_quit {
                cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}

#[cfg(all(not(target_family = "wasm"), not(feature = "native-window")))]
fn main() {
    let _ = std::any::type_name::<voxid_gui::app::VoxidApp>();
    wait_for_replaced_gui();
    let cli_args = match parse_cli_args() {
        CliOutcome::Help(text) => {
            print!("{text}");
            return;
        }
        CliOutcome::Catalog => {
            eprintln!(
                "error: --catalog requires building voxid-gui with `--features native-window`"
            );
            std::process::exit(1);
        }
        CliOutcome::Run(args) => args,
    };
    if let Some(out_dir) = cli_args.render_tray_preview_dir {
        if let Err(err) = run_render_tray_preview(&out_dir) {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
        return;
    }
    println!(
        "voxid-gui {} (build with `--features native-window` to launch OS window)",
        voxid::VERSION
    );
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::*;

    fn os_args(items: &[&str]) -> Vec<std::ffi::OsString> {
        items.iter().map(std::ffi::OsString::from).collect()
    }

    #[test]
    fn cli_help_flags_return_help_text_and_exclusivity_rules() {
        for flag in ["--help", "-h"] {
            let outcome = parse_cli_args_from(os_args(&[flag]), None, None, false).unwrap();
            let CliOutcome::Help(text) = outcome else {
                panic!("expected Help for {flag}");
            };
            assert!(text.contains("--catalog"));
            assert!(text.contains("--config"));
            assert!(!text.contains("--embedded"));
            assert!(!text.contains("--allow-embedded-fallback"));
            assert!(text.contains("--render-tray-preview"));
            assert!(text.contains("--help"));
            assert!(text.contains("exclusive"));
        }
    }

    #[test]
    fn cli_catalog_requires_native_window_and_rejects_conflicting_flags() {
        assert_eq!(
            parse_cli_args_from(os_args(&["--catalog"]), None, None, true),
            Ok(CliOutcome::Catalog)
        );
        let err = parse_cli_args_from(os_args(&["--catalog"]), None, None, false).unwrap_err();
        assert!(err.contains("native-window"));

        for conflict in [
            &["--catalog", "--config", "a.toml"][..],
            &["--catalog", "-c", "a.toml"][..],
            &["--catalog", "--config=a.toml"][..],
            &["--catalog", "--render-tray-preview", "/tmp/tray"][..],
            &["--catalog", "--render-tray-preview=/tmp/tray"][..],
        ] {
            let err = parse_cli_args_from(os_args(conflict), None, None, true).unwrap_err();
            assert!(
                err.contains("--catalog"),
                "missing --catalog for {conflict:?}: {err}"
            );
        }
    }

    #[test]
    fn cli_help_overrides_conflicting_flags() {
        let outcome = parse_cli_args_from(
            os_args(&["--catalog", "--config", "a.toml", "--help"]),
            None,
            None,
            false,
        )
        .unwrap();
        assert!(matches!(outcome, CliOutcome::Help(_)));
    }

    #[test]
    fn adr0226_i10_removed_flags_rejected() {
        for flag in ["--embedded", "--allow-embedded-fallback"] {
            for args in [
                &[flag][..],
                &["--config", "a.toml", flag][..],
                &[flag, "--help"][..],
            ] {
                let err = parse_cli_args_from(os_args(args), None, None, true).unwrap_err();
                assert!(err.contains("root ADR 0226"), "{args:?}: {err}");
                assert!(err.starts_with(flag), "{args:?}: {err}");
                assert!(err.contains("always connects to the voxid daemon"));
            }
        }

        let CliOutcome::Run(args) =
            parse_cli_args_from(os_args(&["--config", "a.toml"]), None, Some("1"), true).unwrap()
        else {
            panic!("VOXID_EMBEDDED=1 alone must still run");
        };
        assert_eq!(
            args.warnings,
            vec!["VOXID_EMBEDDED is ignored (root ADR 0226)".to_string()]
        );
        let CliOutcome::Run(args) = parse_cli_args_from(os_args(&[]), None, None, true).unwrap()
        else {
            panic!("expected Run");
        };
        assert!(args.warnings.is_empty());
    }
}
