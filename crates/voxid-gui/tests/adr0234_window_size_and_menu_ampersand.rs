//! Root ADR 0234: persist the window content size and show `&` in tray menu text.

use gpui::{Bounds, Pixels, Size, WindowBounds, point, px, size};
use voxid::config::WindowBoundsConfig;
use voxid_gui::app::lifecycle::persisted_window_bounds;
use voxid_gui::tray::{TRAY_LABEL_STOP_ENGINE_AND_QUIT, escape_menu_text};

const TITLE_BAR_HEIGHT: f32 = 32.0;

fn frame(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
}

fn content(width: f32, height: f32) -> Size<Pixels> {
    size(px(width), px(height))
}

#[test]
fn root_adr0234_i1_saves_content_size_not_frame_size() {
    let uuid = Some("display-1".to_string());
    let expected = WindowBoundsConfig {
        x: -12.0,
        y: 34.0,
        width: 1360.0,
        height: 860.0,
        display_uuid: uuid.clone(),
    };
    // The frame size never affects the result.
    for (frame_w, frame_h) in [(1360.0, 892.0), (1360.0, 860.0), (1.0, 1.0)] {
        assert_eq!(
            persisted_window_bounds(
                WindowBounds::Windowed(frame(-12.0, 34.0, frame_w, frame_h)),
                content(1360.0, 860.0),
                uuid.clone(),
            ),
            Some(expected.clone()),
            "frame {frame_w}x{frame_h}"
        );
    }

    let smallest = persisted_window_bounds(
        WindowBounds::Windowed(frame(0.0, 0.0, 320.0, 272.0)),
        content(320.0, 240.0),
        None,
    )
    .expect("320x240 content is saved");
    assert_eq!((smallest.width, smallest.height), (320.0, 240.0));
    assert_eq!(smallest.display_uuid, None);
}

#[test]
fn root_adr0234_i2_skips_maximized_fullscreen_and_too_small() {
    let b = frame(10.0, 20.0, 1360.0, 892.0);
    for (window_bounds, content_size) in [
        (WindowBounds::Maximized(b), content(1360.0, 860.0)),
        (WindowBounds::Fullscreen(b), content(1360.0, 860.0)),
        (WindowBounds::Windowed(b), content(319.0, 240.0)),
        (WindowBounds::Windowed(b), content(320.0, 239.0)),
    ] {
        assert_eq!(
            persisted_window_bounds(window_bounds, content_size, None),
            None,
            "{window_bounds:?} with content {content_size:?}"
        );
    }
}

#[test]
fn root_adr0234_i3_height_is_stable_over_three_restarts() {
    // Models a window opened with the saved values: they become the content size and the
    // top-left corner of the frame, and the frame is taller by the title bar.
    let save_after_opening = |saved: &WindowBoundsConfig| {
        persisted_window_bounds(
            WindowBounds::Windowed(frame(
                saved.x,
                saved.y,
                saved.width,
                saved.height + TITLE_BAR_HEIGHT,
            )),
            content(saved.width, saved.height),
            saved.display_uuid.clone(),
        )
        .expect("a normal window is saved")
    };
    let first = WindowBoundsConfig {
        x: 100.0,
        y: 50.0,
        width: 1360.0,
        height: 860.0,
        display_uuid: Some("display-1".to_string()),
    };
    let mut saved = first.clone();
    for restart in 1..=3 {
        saved = save_after_opening(&saved);
        assert_eq!(saved, first, "restart {restart}");
    }
}

/// muda's rule: `&&` becomes `&`, and a single `&` is removed.
fn strip_mnemonic(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            out.push(c);
        } else if chars.next_if_eq(&'&').is_some() {
            out.push('&');
        }
    }
    out
}

#[test]
fn root_adr0234_i4_escaped_menu_text_round_trips() {
    for (text, escaped) in [
        ("", ""),
        ("Quit GUI", "Quit GUI"),
        ("&", "&&"),
        (TRAY_LABEL_STOP_ENGINE_AND_QUIT, "Stop Engine && Quit"),
        ("a&&b", "a&&&&b"),
        ("&a &&& 日本語&", "&&a &&&&&& 日本語&&"),
    ] {
        assert_eq!(escape_menu_text(text), escaped, "escape {text:?}");
        assert_eq!(strip_mnemonic(escaped), text, "round trip {text:?}");
    }
}
