//! Desktop and browser trial application of voxid built on GPUI
//! (docs/adr/0004-gpui-shell-and-2d-waveform-view.md,
//! docs/adr/0007-wasm-browser-trial-and-wasi-build.md,
//! docs/adr/0009-gui-engine-and-metering-integration.md).

#![cfg_attr(target_family = "wasm", no_main)]
#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]

#[cfg(not(target_family = "wasm"))]
#[cfg_attr(not(feature = "native-window"), allow(dead_code))]
struct GuiCliArgs {
    config_path: std::path::PathBuf,
    attach_policy: voxid_gui::bridge::DaemonAttachPolicy,
    render_tray_preview_dir: Option<std::path::PathBuf>,
}

#[cfg(not(target_family = "wasm"))]
fn parse_cli_args() -> GuiCliArgs {
    let mut args = std::env::args_os().skip(1);
    let mut cli_arg = None;
    let mut embedded_flag = false;
    let mut allow_embedded_fallback = false;
    let mut render_tray_preview_dir = None;
    while let Some(arg) = args.next() {
        if arg == "--config" || arg == "-c" {
            cli_arg = args.next().map(std::path::PathBuf::from);
        } else if let Some(s) = arg.to_str()
            && let Some(rest) = s.strip_prefix("--config=")
        {
            cli_arg = Some(std::path::PathBuf::from(rest));
        } else if arg == "--embedded" {
            embedded_flag = true;
        } else if arg == "--allow-embedded-fallback" {
            allow_embedded_fallback = true;
        } else if arg == "--render-tray-preview" {
            render_tray_preview_dir = args.next().map(std::path::PathBuf::from);
        } else if let Some(s) = arg.to_str()
            && let Some(rest) = s.strip_prefix("--render-tray-preview=")
        {
            render_tray_preview_dir = Some(std::path::PathBuf::from(rest));
        }
    }
    let env_val = std::env::var("VOXID_CONFIG").ok();
    let env_embedded = std::env::var("VOXID_EMBEDDED").ok();
    GuiCliArgs {
        config_path: voxid_gui::bridge::resolve_config_path(cli_arg.as_deref(), env_val.as_deref()),
        attach_policy: voxid_gui::bridge::resolve_daemon_attach_policy(
            embedded_flag,
            allow_embedded_fallback,
            env_embedded.as_deref(),
        ),
        render_tray_preview_dir,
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
#[wasm_bindgen::prelude::wasm_bindgen(start)]
pub fn wasm_main() {
    use gpui::{AppContext, Bounds, WindowBounds, WindowOptions, px, size};
    use voxid_gui::app::VoxidApp;

    voxid::profiler::alloc::set_thread_kind(voxid::profiler::ThreadKind::Ui);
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

    let cli_args = parse_cli_args();
    if let Some(out_dir) = cli_args.render_tray_preview_dir {
        if let Err(err) = run_render_tray_preview(&out_dir) {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
        return;
    }
    let config_path = cli_args.config_path;
    let attach_policy = cli_args.attach_policy;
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
            set_macos_dock_icon();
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
                match outcome {
                    voxid_gui::quit_guard::QuitRequestOutcome::ProceedQuit(mode) => {
                        match voxid_gui::quit_guard::resolve_quit_execution_action(
                            mode,
                            tray_active,
                        ) {
                            voxid_gui::quit_guard::QuitExecutionAction::EnterTrayResident => {
                                voxid_gui::app::apply_tray_resident_hide(cx);
                            }
                            voxid_gui::quit_guard::QuitExecutionAction::DetachAndExitProcess
                            | voxid_gui::quit_guard::QuitExecutionAction::StopEngineAndExitProcess => {
                                cx.quit();
                            }
                        }
                    }
                    voxid_gui::quit_guard::QuitRequestOutcome::ShowConfirmation(_) => {
                        voxid_gui::app::apply_tray_resident_show(cx);
                    }
                    voxid_gui::quit_guard::QuitRequestOutcome::Ignored => {}
                }
            });
        }
        let placement = resolve_initial_window_bounds(&config_path, cx);
        let window_handle = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(placement.bounds)),
                display_id: placement.display_id,
                ..Default::default()
            },
            move |_, cx| {
                let path = config_path.clone();
                let entity =
                    cx.new(|cx| VoxidApp::new_with_config_and_policy(cx, path, attach_policy));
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
                    | voxid_gui::tray::TrayDispatchOutcome::ShowQuitConfirmation => {
                        cx.update(voxid_gui::app::apply_tray_resident_show);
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
    let cli_args = parse_cli_args();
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

#[cfg(target_os = "macos")]
#[cfg_attr(not(feature = "native-window"), allow(dead_code))]
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGDataProviderCreateWithData(
        info: *mut core::ffi::c_void,
        data: *const core::ffi::c_void,
        size: usize,
        release_data: Option<
            unsafe extern "C" fn(*mut core::ffi::c_void, *const core::ffi::c_void, usize),
        >,
    ) -> *mut core::ffi::c_void;
    fn CGDataProviderRelease(provider: *mut core::ffi::c_void);
}

#[cfg(target_os = "macos")]
#[cfg_attr(not(feature = "native-window"), allow(dead_code))]
unsafe extern "C" fn release_cg_data_box<T>(
    info: *mut core::ffi::c_void,
    _data: *const core::ffi::c_void,
    _size: usize,
) {
    if !info.is_null() {
        // SAFETY: `info` came from `Box::into_raw(Box::new(data))` in
        // `create_owned_cg_data_provider::<T>` and CoreGraphics calls this once on release.
        unsafe {
            drop(Box::from_raw(info.cast::<T>()));
        }
    }
}

#[cfg(target_os = "macos")]
#[cfg_attr(not(feature = "native-window"), allow(dead_code))]
fn create_owned_cg_data_provider<T: AsRef<[u8]>>(data: T) -> *mut core::ffi::c_void {
    let boxed = Box::new(data);
    let slice = (*boxed).as_ref();
    let data_ptr = slice.as_ptr().cast::<core::ffi::c_void>();
    let len = slice.len();
    let info = Box::into_raw(boxed);
    // SAFETY: `data_ptr` lives in the heap allocation owned by `boxed` until
    // `release_cg_data_box::<T>` runs (or immediately below if creation returns null).
    let provider = unsafe {
        CGDataProviderCreateWithData(
            info.cast::<core::ffi::c_void>(),
            data_ptr,
            len,
            Some(release_cg_data_box::<T>),
        )
    };
    if provider.is_null() {
        unsafe {
            drop(Box::from_raw(info));
        }
    }
    provider
}

#[cfg(all(target_os = "macos", feature = "native-window"))]
fn set_macos_dock_icon() {
    use std::{
        ffi::{c_char, c_void},
        ptr,
    };

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
        fn CGColorSpaceRelease(space: *mut c_void);
        fn CGImageCreate(
            width: usize,
            height: usize,
            bits_per_component: usize,
            bits_per_pixel: usize,
            bytes_per_row: usize,
            space: *mut c_void,
            bitmap_info: u32,
            provider: *mut c_void,
            decode: *const f64,
            should_interpolate: bool,
            intent: i32,
        ) -> *mut c_void;
        fn CGImageRelease(image: *mut c_void);
    }

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSSize {
        width: f64,
        height: f64,
    }

    const SIZE: usize = 128;
    let mut rgba = vec![0_u8; SIZE * SIZE * 4];
    let scale = SIZE as f32 / 64.0;
    let rx = 14.0 * scale;
    let margin = 4.0 * scale;
    let inner = SIZE as f32 - margin;

    for y in 0..SIZE {
        for x in 0..SIZE {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let in_rect = px >= margin && px <= inner && py >= margin && py <= inner;
            if !in_rect {
                continue;
            }
            let cx = if px < margin + rx {
                Some(margin + rx)
            } else if px > inner - rx {
                Some(inner - rx)
            } else {
                None
            };
            let cy = if py < margin + rx {
                Some(margin + rx)
            } else if py > inner - rx {
                Some(inner - rx)
            } else {
                None
            };
            if let (Some(cx), Some(cy)) = (cx, cy) {
                let dx = px - cx;
                let dy = py - cy;
                if dx * dx + dy * dy > rx * rx {
                    continue;
                }
            }
            let idx = (y * SIZE + x) * 4;
            rgba[idx] = 0x09;
            rgba[idx + 1] = 0x0D;
            rgba[idx + 2] = 0x16;
            rgba[idx + 3] = 0xFF;
        }
    }

    const SEGMENTS: [((f32, f32), (f32, f32)); 4] = [
        ((14.0, 18.0), (24.0, 46.0)),
        ((24.0, 46.0), (34.0, 18.0)),
        ((34.0, 18.0), (50.0, 46.0)),
        ((50.0, 18.0), (34.0, 46.0)),
    ];
    let half_stroke = 2.25 * scale;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            let mut min_dist = f32::MAX;
            for ((x0, y0), (x1, y1)) in SEGMENTS {
                let ax = x0 * scale;
                let ay = y0 * scale;
                let bx = x1 * scale;
                let by = y1 * scale;
                let vx = bx - ax;
                let vy = by - ay;
                let len_sq = vx * vx + vy * vy;
                let t = (((px - ax) * vx + (py - ay) * vy) / len_sq).clamp(0.0, 1.0);
                let dx = px - (ax + t * vx);
                let dy = py - (ay + t * vy);
                min_dist = min_dist.min((dx * dx + dy * dy).sqrt());
            }
            let alpha = (half_stroke + 0.75 - min_dist).clamp(0.0, 1.0);
            if alpha > 0.0 {
                let ux = px / scale;
                let uy = py / scale;
                let t = (((ux - 12.0) * 40.0 + (uy - 16.0) * 32.0) / 2624.0).clamp(0.0, 1.0);
                let (c0, c1, s) = if t < 0.5 {
                    (
                        (0xF4_u8, 0x72_u8, 0xB6_u8),
                        (0x81_u8, 0x8C_u8, 0xF8_u8),
                        t * 2.0,
                    )
                } else {
                    (
                        (0x81_u8, 0x8C_u8, 0xF8_u8),
                        (0x38_u8, 0xBD_u8, 0xF8_u8),
                        (t - 0.5) * 2.0,
                    )
                };
                let r = c0.0 as f32 + (c1.0 as f32 - c0.0 as f32) * s;
                let g = c0.1 as f32 + (c1.1 as f32 - c0.1 as f32) * s;
                let b = c0.2 as f32 + (c1.2 as f32 - c0.2 as f32) * s;
                let idx = (y * SIZE + x) * 4;
                rgba[idx] = (rgba[idx] as f32 * (1.0 - alpha) + r * alpha).round() as u8;
                rgba[idx + 1] = (rgba[idx + 1] as f32 * (1.0 - alpha) + g * alpha).round() as u8;
                rgba[idx + 2] = (rgba[idx + 2] as f32 * (1.0 - alpha) + b * alpha).round() as u8;
                rgba[idx + 3] = 0xFF;
            }
        }
    }

    unsafe {
        let space = CGColorSpaceCreateDeviceRGB();
        let provider = create_owned_cg_data_provider(rgba);
        if provider.is_null() {
            CGColorSpaceRelease(space);
            return;
        }
        // kCGBitmapByteOrderDefault (0) | kCGImageAlphaLast (3)
        let cg_image = CGImageCreate(
            SIZE,
            SIZE,
            8,
            32,
            SIZE * 4,
            space,
            3,
            provider,
            ptr::null(),
            true,
            0,
        );
        if !cg_image.is_null() {
            let ns_image_cls = objc_getClass(c"NSImage".as_ptr());
            let alloc_sel = sel_registerName(c"alloc".as_ptr());
            let init_sel = sel_registerName(c"initWithCGImage:size:".as_ptr());
            let ns_app_cls = objc_getClass(c"NSApplication".as_ptr());
            let shared_sel = sel_registerName(c"sharedApplication".as_ptr());
            let set_icon_sel = sel_registerName(c"setApplicationIconImage:".as_ptr());
            let release_sel = sel_registerName(c"release".as_ptr());

            let msg_send_0: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as *const ());
            let msg_send_init: unsafe extern "C" fn(
                *mut c_void,
                *mut c_void,
                *mut c_void,
                NSSize,
            ) -> *mut c_void = std::mem::transmute(objc_msgSend as *const ());
            let msg_send_1: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) =
                std::mem::transmute(objc_msgSend as *const ());

            let alloc_img = msg_send_0(ns_image_cls, alloc_sel);
            let ns_img = msg_send_init(
                alloc_img,
                init_sel,
                cg_image,
                NSSize {
                    width: SIZE as f64,
                    height: SIZE as f64,
                },
            );
            let app = msg_send_0(ns_app_cls, shared_sel);
            if !app.is_null() && !ns_img.is_null() {
                msg_send_1(app, set_icon_sel, ns_img);
                msg_send_0(ns_img, release_sel);
            }
            CGImageRelease(cg_image);
        }
        CGDataProviderRelease(provider);
        CGColorSpaceRelease(space);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    struct TrackedBuf {
        bytes: Vec<u8>,
        drops: Arc<AtomicUsize>,
    }

    impl AsRef<[u8]> for TrackedBuf {
        fn as_ref(&self) -> &[u8] {
            &self.bytes
        }
    }

    impl Drop for TrackedBuf {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn adr0186_i5_a3_dock_icon_data_provider_releases_buffer_on_release() {
        let drops = Arc::new(AtomicUsize::new(0));
        let buf = TrackedBuf {
            bytes: vec![0x42_u8; 64],
            drops: Arc::clone(&drops),
        };
        let provider = create_owned_cg_data_provider(buf);
        assert!(!provider.is_null(), "CGDataProvider must be created");
        assert_eq!(
            drops.load(Ordering::SeqCst),
            0,
            "buffer must stay alive until CGDataProviderRelease"
        );
        unsafe { CGDataProviderRelease(provider) };
        assert_eq!(
            drops.load(Ordering::SeqCst),
            1,
            "buffer must be dropped exactly once on CGDataProviderRelease"
        );
    }
}
