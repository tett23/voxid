//! `impl VoxidApp` adapter that opens, renders, and drives the foley waveform
//! editor modal (ADR 0063, root ADR 0178).

use std::path::Path;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    Bounds, Context, InteractiveElement, MouseButton, SharedString, canvas, div, point, px, rgb,
    size,
};
use voxid::config::{EQ_MAX_FREQ_HZ, EQ_MAX_Q, EQ_MIN_FREQ_HZ, EQ_MIN_Q, ParametricEqConfig};
use voxid::engine::audio_edit::{FoleyEqPreset, FrameRange};

use crate::ui::controls::{
    ControlVisualKind, apply_interactive_feedback, control_visual_palette, small_icon_toggle,
    small_toggle, small_toggle_with_icon,
};
use crate::ui::icons::{
    ICON_SIZE_SM_PX, ICON_SIZE_XS_PX, IconKind, render_close_icon, render_svg_icon,
};
use crate::ui::overlay::{ModalFrame, ModalFrameSpec};
use crate::ui::primitives::{BadgeTone, badge};
use crate::ui::tokens::{
    ACCENT_AMBER, ACCENT_BLUE, ACCENT_GREEN, BG_CARD, BG_ROW_SELECTED, BG_TRACK, BORDER_SUBTLE,
    TEXT_MUTED, TEXT_PRIMARY,
};

use crate::app::VoxidApp;
use crate::features::foley_editor::*;

impl VoxidApp {
    /// Opens the non-destructive foley waveform editor modal for `path` (ADR 0063).
    pub fn open_foley_editor_for_path(&mut self, path: &Path, asset_name: Option<String>) {
        if !self.can_open_non_confirmation_overlay() {
            return;
        }
        let Some(bridge) = &mut self.bridge else {
            self.recording_status_notice = Some("audio bridge is unavailable".to_string());
            return;
        };
        // `Overwrite (Backup)` must not replace a file that is still being written.
        #[cfg(not(target_family = "wasm"))]
        if bridge.is_active_recording_file(&self.state.audio_status, path) {
            self.recording_status_notice = Some(
                "波形エディタを開けません: 録音中のファイルです。録音を停止してから開いてください"
                    .to_string(),
            );
            return;
        }
        const ZERO_FRAME_EDITOR_NOTICE: &str =
            "波形エディタを開けません: 音声データが 0 フレームの空 WAV ファイルです";
        match bridge.decode_audio_file_for_editor(path) {
            Ok(clip) if clip.frames.is_empty() => {
                self.recording_status_notice = Some(ZERO_FRAME_EDITOR_NOTICE.to_string());
            }
            Ok(clip) => {
                let name = asset_name.unwrap_or_else(|| {
                    path.file_name().map_or_else(
                        || path.display().to_string(),
                        |s| s.to_string_lossy().into_owned(),
                    )
                });
                self.clear_other_overlays_for(crate::app::state::OverlayKind::FoleyEditor);
                self.foley_editor = Some(WaveformEditorSession::from_clip(
                    path.to_path_buf(),
                    name,
                    clip,
                ));
                let _ = self
                    .ui
                    .open_overlay(crate::app::state::OverlayState::FoleyEditor);
            }
            Err(err) => {
                #[cfg(not(target_family = "wasm"))]
                let zero_frame_file = voxid::file_source::is_zero_frame_wav_file(path);
                #[cfg(target_family = "wasm")]
                let zero_frame_file = false;
                if err.to_string().contains("0 frames") || zero_frame_file {
                    self.recording_status_notice = Some(ZERO_FRAME_EDITOR_NOTICE.to_string());
                } else {
                    self.recording_status_notice = Some(format!("波形エディタを開けません: {err}"));
                }
            }
        }
    }

    /// Closes the foley waveform editor modal and stops any active preview playback.
    pub fn close_foley_editor_force(&mut self) {
        let _ = self.dispatch_effect(crate::app::BridgeEffect::StopFoleyPreview);
        self.previewing_asset_input = None;
        self.foley_editor = None;
        if matches!(
            self.ui.overlay,
            crate::app::state::OverlayState::FoleyEditor
        ) {
            self.ui.close_overlay();
        }
    }

    /// Requests closing the foley editor (shows discard confirmation when `dirty`).
    pub fn request_close_foley_editor(&mut self) {
        let should_close = self
            .foley_editor
            .as_mut()
            .is_some_and(WaveformEditorSession::request_close);
        if should_close {
            self.close_foley_editor_force();
        }
    }

    /// Starts or stops non-persistent preview playback for the active foley editor session.
    pub fn toggle_foley_editor_preview(&mut self) {
        let Some(bridge) = &mut self.bridge else {
            return;
        };
        let Some(session) = &mut self.foley_editor else {
            return;
        };
        if session.preview_playing {
            let stop_err = bridge.stop_foley_preview().err();
            session.preview_playing = false;
            self.previewing_asset_input = None;
            if stop_err.is_some() {
                self.last_error = stop_err;
            }
            return;
        }
        if let Some((clip, offset)) = session.build_preview_clip() {
            match bridge.load_foley_preview_clip(clip) {
                Ok(()) => {
                    self.previewing_asset_input = None;
                    session.preview_range_offset = offset;
                    session.preview_playing = true;
                }
                Err(err) => {
                    session.status_message = Some(format!("試聴再生エラー: {err}"));
                }
            }
        }
    }

    /// Exports the current foley editor session using `SaveAsNew` or `OverwriteWithBackup`.
    pub fn save_foley_editor(&mut self, overwrite_with_backup: bool) {
        let Some((source_path, export_format, audio_bytes)) =
            self.foley_editor
                .as_ref()
                .and_then(|s| match s.encode_export_audio() {
                    Ok(bytes) => Some((s.source_path.clone(), s.export_format, bytes)),
                    Err(_) => None,
                })
        else {
            if let Some(s) = &mut self.foley_editor
                && let Err(err) = s.encode_export_audio()
            {
                s.status_message = Some(format!("書き出しエラー: {err}"));
            }
            return;
        };

        let Some(bridge) = &mut self.bridge else {
            return;
        };
        match bridge.save_edited_foley_audio(
            &source_path,
            &audio_bytes,
            export_format,
            overwrite_with_backup,
        ) {
            Ok((out_path, backup_path)) => {
                self.asset_catalog = bridge.scan_audio_assets();
                if let Some(s) = &mut self.foley_editor {
                    s.dirty = false;
                    s.confirm_discard_on_close = false;
                    s.status_message = Some(match backup_path {
                        Some(bak) => format!(
                            "上書き保存しました（バックアップ: {}）",
                            bak.file_name().map_or_else(
                                || bak.display().to_string(),
                                |n| n.to_string_lossy().into_owned()
                            )
                        ),
                        None => format!(
                            "新規保存しました: {}",
                            out_path.file_name().map_or_else(
                                || out_path.display().to_string(),
                                |n| n.to_string_lossy().into_owned()
                            )
                        ),
                    });
                }
            }
            Err(err) => {
                if let Some(s) = &mut self.foley_editor {
                    s.status_message = Some(format!("保存失敗: {err}"));
                }
            }
        }
    }

    /// Clears `preview_playing` when the bridge no longer has a preview. Writing the temporary
    /// file and `Loading` count as playing (root ADR 0230).
    pub fn sync_foley_preview_state(&mut self) {
        let (playing, _cursor) = if let Some(bridge) = &self.bridge {
            (
                bridge.is_foley_preview_playing(),
                bridge.foley_preview_cursor_frames(),
            )
        } else {
            (false, 0)
        };
        if let Some(s) = &mut self.foley_editor
            && s.preview_playing
            && !playing
        {
            s.preview_playing = false;
        }
    }

    pub fn render_foley_editor_modal(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_foley_preview_state();
        let preview_cursor = self
            .bridge
            .as_ref()
            .map_or(0, |b| b.foley_preview_cursor_frames() as usize);

        let Some(session) = self.foley_editor.clone() else {
            return div().id("foley-editor-empty").into_any_element();
        };

        let total_frames = session.working_frames.len();
        let sr = session.sample_rate_hz.max(1);
        let duration_str = format_frames_mm_ss_mmm(total_frames, sr);
        let view_span = session.view_end.saturating_sub(session.view_start).max(1);
        let zoom_ratio = if total_frames > 0 {
            total_frames as f32 / view_span as f32
        } else {
            1.0
        };
        let sel_summary = match session.selection {
            Some(sel) => format!(
                "Sel: {} - {} ({})",
                format_frames_mm_ss_mmm(sel.start, sr),
                format_frames_mm_ss_mmm(sel.end, sr),
                format_frames_mm_ss_mmm(sel.len(), sr),
            ),
            None => "Sel: None (drag waveform to select)".to_string(),
        };

        let overview_frames = session.working_frames.clone();
        let main_frames = session.working_frames.clone();
        let main_view_start = session.view_start;
        let main_view_end = session.view_end;
        let main_selection = session.selection;
        let playhead_frame = if session.preview_playing {
            Some(session.preview_range_offset + preview_cursor)
        } else {
            None
        };

        let eq_for_curve = if session.eq_preview_enabled {
            session.eq_config.clone()
        } else {
            ParametricEqConfig {
                bypass: true,
                bands: session.eq_config.bands.clone(),
            }
        };
        let eq_curve_cache = Rc::clone(&session.eq_curve_cache);

        let mut band_rows = div().flex().flex_col().gap_1();
        for (idx, band) in session.eq_config.bands.iter().enumerate() {
            let selected = idx == session.selected_eq_band;
            let b = *band;
            let mut band_palette = control_visual_palette(ControlVisualKind::MenuItem);
            if selected {
                band_palette.default.bg_color = BG_ROW_SELECTED;
                band_palette.default.border_color = Some(ACCENT_BLUE);
            }
            band_rows = band_rows.child(
                apply_interactive_feedback(
                    div()
                        .id(SharedString::from(format!("foley-eq-band-{idx}")))
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .when(selected, |d| d.border_2())
                        .when(!selected, |d| d.border_1())
                        .border_color(rgb(band_palette
                            .default
                            .border_color
                            .unwrap_or(BORDER_SUBTLE)))
                        .bg(rgb(band_palette.default.bg_color))
                        .flex()
                        .flex_wrap()
                        .min_w(px(0.0))
                        .items_center()
                        .justify_between()
                        .gap_2(),
                    band_palette,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = &mut this.foley_editor {
                        s.selected_eq_band = idx;
                    }
                    cx.notify();
                }))
                .when(selected, |d| {
                    let sel_dbg = format!("foley-eq-band-sel-{idx}");
                    d.child(
                        div()
                            .id(SharedString::from(sel_dbg.clone()))
                            .debug_selector(move || sel_dbg.clone())
                            .flex_shrink_0()
                            .child(badge("SEL", BadgeTone::Info)),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .min_w(px(0.0))
                        .items_center()
                        .gap_1()
                        .child(
                            small_toggle(
                                format!("foley-eq-en-{idx}"),
                                if b.enabled { "ON" } else { "OFF" },
                                b.enabled,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.toggle_eq_band(idx);
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            small_toggle(
                                format!("foley-eq-type-{idx}"),
                                b.filter_type.label(),
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.cycle_eq_band_filter_type(idx);
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .min_w(px(0.0))
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .text_color(rgb(TEXT_PRIMARY))
                        .child(format!("{:.0} Hz", b.freq_hz))
                        .child(
                            small_toggle(format!("foley-eq-fdec-{idx}"), "-F", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.set_eq_band_params(
                                            idx,
                                            (b.freq_hz / 1.25).max(EQ_MIN_FREQ_HZ),
                                            b.gain_db,
                                            b.q,
                                            false,
                                        );
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            small_toggle(format!("foley-eq-finc-{idx}"), "+F", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.set_eq_band_params(
                                            idx,
                                            (b.freq_hz * 1.25).min(EQ_MAX_FREQ_HZ),
                                            b.gain_db,
                                            b.q,
                                            false,
                                        );
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(format!("{:+.1} dB", b.gain_db))
                        .child(
                            small_toggle(format!("foley-eq-gdec-{idx}"), "-G", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.set_eq_band_params(
                                            idx,
                                            b.freq_hz,
                                            b.gain_db - 1.0,
                                            b.q,
                                            false,
                                        );
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            small_toggle(format!("foley-eq-ginc-{idx}"), "+G", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.set_eq_band_params(
                                            idx,
                                            b.freq_hz,
                                            b.gain_db + 1.0,
                                            b.q,
                                            false,
                                        );
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(format!("Q {:.2}", b.q))
                        .child(
                            small_toggle(format!("foley-eq-qdec-{idx}"), "-Q", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.set_eq_band_params(
                                            idx,
                                            b.freq_hz,
                                            b.gain_db,
                                            (b.q / 1.2).max(EQ_MIN_Q),
                                            false,
                                        );
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            small_toggle(format!("foley-eq-qinc-{idx}"), "+Q", false).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.set_eq_band_params(
                                            idx,
                                            b.freq_hz,
                                            b.gain_db,
                                            (b.q * 1.2).min(EQ_MAX_Q),
                                            false,
                                        );
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                        .child(
                            small_icon_toggle(
                                format!("foley-eq-rm-{idx}"),
                                render_close_icon(TEXT_PRIMARY),
                                "Remove EQ Band",
                                false,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.remove_eq_band(idx);
                                    }
                                    cx.notify();
                                },
                            )),
                        ),
                ),
            );
        }

        let sel_start_input_val = session.range_start_input.clone();
        let sel_end_input_val = session.range_end_input.clone();
        let active_range_field = session.active_range_field;
        let (vp_w, vp_h) = self.last_viewport_size.get();
        ModalFrame::new(ModalFrameSpec {
            backdrop_id: "foley-editor-overlay",
            card_id: "foley-editor-modal",
            width_px: 920.0,
            max_height_px: Some(720.0),
            border_color: BORDER_SUBTLE,
        })
        .aria_label(format!("Foley Editor — {}", session.asset_name))
        .viewport_size(vp_w, vp_h)
        .card_focus(&self.modal_focus.foley_editor)
        .on_card_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, window, cx| {
            let card = this.modal_focus.foley_editor.clone();
            if this.handle_modal_card_tab_key(ev, &card, window, cx) {
                return;
            }
            let key = ev.keystroke.key.as_str();
            if key == "escape" {
                if this.active_context_menu().is_some() || this.active_picker.is_some() {
                    if this.handle_escape_key() != crate::app::EscapeOutcome::None {
                        cx.notify();
                        cx.stop_propagation();
                    }
                    return;
                }
                if let Some(s) = &mut this.foley_editor
                    && s.active_range_field.take().is_some()
                {
                    s.sync_range_inputs();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                this.request_close_foley_editor();
                cx.notify();
                cx.stop_propagation();
                return;
            }
            if let Some(s) = &mut this.foley_editor
                && let Some(field) = s.active_range_field
            {
                let buf = match field {
                    FoleyRangeField::StartSec => &mut s.range_start_input,
                    FoleyRangeField::EndSec => &mut s.range_end_input,
                };
                if key == "enter" {
                    let _ = s.commit_range_input(field);
                    s.active_range_field = None;
                } else if key == "backspace" {
                    buf.pop();
                } else if let Some(ch) = &ev.keystroke.key_char
                    && !ev.keystroke.modifiers.control
                    && !ev.keystroke.modifiers.platform
                    && ch.chars().all(|c| c.is_ascii_digit() || c == '.')
                {
                    buf.push_str(ch);
                }
                cx.notify();
                cx.stop_propagation();
            }
        }))
        // 1. Header
        .child(
            div()
                .flex()
                .flex_wrap()
                .min_w(px(0.0))
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .min_w(px(0.0))
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(TEXT_PRIMARY))
                                .child(format!("Foley Editor — {}", session.asset_name)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child(format!("{sr} Hz · {duration_str}")),
                        )
                        .when(session.dirty, |row| {
                            row.child(
                                div()
                                    .px_1()
                                    .rounded_sm()
                                    .bg(rgb(BG_CARD))
                                    .text_xs()
                                    .text_color(rgb(ACCENT_AMBER))
                                    .child("* Modified"),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(session.confirm_discard_on_close, |row| {
                            row.child(
                                small_toggle("foley-editor-discard-close", "Discard & Close", true)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_foley_editor_force();
                                        cx.notify();
                                    })),
                            )
                            .child(
                                small_toggle("foley-editor-cancel-close", "Cancel", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(s) = &mut this.foley_editor {
                                            s.confirm_discard_on_close = false;
                                        }
                                        cx.notify();
                                    })),
                            )
                        })
                        .child(small_toggle("foley-editor-close", "Close", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.request_close_foley_editor();
                                cx.notify();
                            }),
                        )),
                ),
        )
        // 2. Overview bar
        .child(
            div()
                .id("foley-editor-overview")
                .h(px(36.0))
                .w_full()
                .min_w(px(0.0))
                .rounded_sm()
                .bg(rgb(BG_TRACK))
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |bounds, _, window, _| {
                            paint_foley_waveform(
                                bounds,
                                &overview_frames,
                                0,
                                overview_frames.len(),
                                Some(FrameRange {
                                    start: main_view_start,
                                    end: main_view_end,
                                }),
                                None,
                                window,
                            );
                        },
                    )
                    .size_full(),
                ),
        )
        // 3. Main waveform canvas
        .child(
            div()
                .id("foley-editor-waveform")
                .h(px(160.0))
                .w_full()
                .min_w(px(0.0))
                .rounded_sm()
                .bg(rgb(BG_TRACK))
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .on_scroll(cx.listener(|this, ev: &gpui::ScrollEvent, _, cx| {
                    if let Some(s) = &mut this.foley_editor {
                        let dy: f32 = ev.delta.pixel_delta(px(20.0)).y.into();
                        let dx: f32 = ev.delta.pixel_delta(px(20.0)).x.into();
                        if dx.abs() > dy.abs() {
                            s.scroll_by_fraction(-dx * 0.002);
                        } else if dy > 0.0 {
                            s.zoom_by(1.15, 0.5);
                        } else if dy < 0.0 {
                            s.zoom_by(0.87, 0.5);
                        }
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                        if let Some(s) = &mut this.foley_editor {
                            let total = s.working_frames.len();
                            let view_start = s.view_start;
                            let view_end = s.view_end;
                            let click_x: f32 = ev.position.x.into();
                            // Approximate frame using last known or normalized modal width
                            let approx_bounds = Bounds {
                                origin: point(px(0.0), px(0.0)),
                                size: size(px(888.0), px(160.0)),
                            };
                            let frame = frame_from_canvas_x(
                                click_x.min(888.0),
                                approx_bounds,
                                view_start,
                                view_end,
                            )
                            .min(total);
                            s.drag_anchor_frame = Some(frame);
                            s.set_selection(None);
                            cx.notify();
                        }
                    }),
                )
                .on_mouse_move(cx.listener(|this, ev: &gpui::MouseMoveEvent, _, cx| {
                    if let Some(s) = &mut this.foley_editor
                        && let Some(anchor) = s.drag_anchor_frame
                    {
                        let click_x: f32 = ev.position.x.into();
                        let approx_bounds = Bounds {
                            origin: point(px(0.0), px(0.0)),
                            size: size(px(888.0), px(160.0)),
                        };
                        let cur = frame_from_canvas_x(
                            click_x.min(888.0),
                            approx_bounds,
                            s.view_start,
                            s.view_end,
                        );
                        s.set_selection(Some(FrameRange {
                            start: anchor,
                            end: cur,
                        }));
                        cx.notify();
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| {
                        if let Some(s) = &mut this.foley_editor {
                            s.drag_anchor_frame = None;
                        }
                    }),
                )
                .child(
                    canvas(
                        |bounds, _, _| bounds,
                        move |bounds, _, window, _| {
                            paint_foley_waveform(
                                bounds,
                                &main_frames,
                                main_view_start,
                                main_view_end,
                                main_selection,
                                playhead_frame,
                                window,
                            );
                        },
                    )
                    .size_full(),
                ),
        )
        // 4. Zoom, scroll, selection & preview controls
        .child(
            div()
                .flex()
                .flex_wrap()
                .min_w(px(0.0))
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .min_w(px(0.0))
                        .items_center()
                        .gap_1()
                        .child(
                            small_toggle(
                                "foley-play-preview",
                                if session.preview_playing {
                                    "Stop"
                                } else {
                                    "Play"
                                },
                                session.preview_playing,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_foley_editor_preview();
                                cx.notify();
                            })),
                        )
                        .child(small_toggle("foley-zoom-in", "Zoom +", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(s) = &mut this.foley_editor {
                                    s.zoom_in();
                                }
                                cx.notify();
                            }),
                        ))
                        .child(small_toggle("foley-zoom-out", "Zoom -", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                if let Some(s) = &mut this.foley_editor {
                                    s.zoom_out();
                                }
                                cx.notify();
                            }),
                        ))
                        .child(
                            small_toggle("foley-zoom-fit", "Fit", false).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Some(s) = &mut this.foley_editor {
                                        s.zoom_fit();
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .child(
                            small_icon_toggle(
                                "foley-scroll-left",
                                render_svg_icon(
                                    IconKind::ChevronLeft,
                                    ICON_SIZE_SM_PX,
                                    TEXT_PRIMARY,
                                ),
                                "Scroll Waveform Left",
                                false,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(s) = &mut this.foley_editor {
                                    s.scroll_by_fraction(-0.25);
                                }
                                cx.notify();
                            })),
                        )
                        .child(
                            small_icon_toggle(
                                "foley-scroll-right",
                                render_svg_icon(
                                    IconKind::ChevronRight,
                                    ICON_SIZE_SM_PX,
                                    TEXT_PRIMARY,
                                ),
                                "Scroll Waveform Right",
                                false,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(s) = &mut this.foley_editor {
                                    s.scroll_by_fraction(0.25);
                                }
                                cx.notify();
                            })),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child(format!("{zoom_ratio:.1}x")),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child(sel_summary),
                ),
        )
        // 4b. Single-pointer selection range bar (root ADR 0200, SC 2.5.7; scoped inside modal per ADR 0201)
        .child(
            div()
                .id("foley-selection-bar")
                .debug_selector(|| "foley-selection-bar".to_string())
                .w_full()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("Start (s):"),
                )
                .child(
                    small_toggle("foley-sel-start-minus", "-100ms", false)
                        .debug_selector(|| "foley-sel-start-minus".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                s.step_selection_ms(FoleyRangeField::StartSec, -100.0);
                            }
                            cx.notify();
                        })),
                )
                .child(crate::ui::apply_focus_ring(
                    div()
                        .id("foley-sel-start-input")
                        .debug_selector(|| "foley-sel-start-input".to_string())
                        .role(gpui::Role::TextInput)
                        .accessibility_id("foley-sel-start-input")
                        .aria_label("Selection Start Seconds")
                        .aria_value(sel_start_input_val.clone())
                        .min_w(px(64.0))
                        .min_h(px(crate::ui::tokens::WCAG_TARGET_MIN_PX))
                        .px_2()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(
                            if active_range_field == Some(FoleyRangeField::StartSec) {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            },
                        ))
                        .bg(rgb(BG_TRACK))
                        .flex()
                        .items_center()
                        .font_family("Menlo")
                        .text_xs()
                        .text_color(rgb(TEXT_PRIMARY))
                        .cursor_text()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                s.active_range_field = Some(FoleyRangeField::StartSec);
                            }
                            cx.notify();
                        }))
                        .child(sel_start_input_val),
                    true,
                    true,
                ))
                .child(
                    small_toggle("foley-sel-start-plus", "+100ms", false)
                        .debug_selector(|| "foley-sel-start-plus".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                s.step_selection_ms(FoleyRangeField::StartSec, 100.0);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    small_toggle("foley-set-start", "Set Start", false)
                        .debug_selector(|| "foley-set-start".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                let start = s.view_start;
                                let end = s.selection.map_or(s.working_frames.len(), |r| r.end);
                                s.set_selection_bounds_frames(start, end.max(start));
                            }
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .ml_2()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("End (s):"),
                )
                .child(
                    small_toggle("foley-sel-end-minus", "-100ms", false)
                        .debug_selector(|| "foley-sel-end-minus".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                s.step_selection_ms(FoleyRangeField::EndSec, -100.0);
                            }
                            cx.notify();
                        })),
                )
                .child(crate::ui::apply_focus_ring(
                    div()
                        .id("foley-sel-end-input")
                        .debug_selector(|| "foley-sel-end-input".to_string())
                        .role(gpui::Role::TextInput)
                        .accessibility_id("foley-sel-end-input")
                        .aria_label("Selection End Seconds")
                        .aria_value(sel_end_input_val.clone())
                        .min_w(px(64.0))
                        .min_h(px(crate::ui::tokens::WCAG_TARGET_MIN_PX))
                        .px_2()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(
                            if active_range_field == Some(FoleyRangeField::EndSec) {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            },
                        ))
                        .bg(rgb(BG_TRACK))
                        .flex()
                        .items_center()
                        .font_family("Menlo")
                        .text_xs()
                        .text_color(rgb(TEXT_PRIMARY))
                        .cursor_text()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                s.active_range_field = Some(FoleyRangeField::EndSec);
                            }
                            cx.notify();
                        }))
                        .child(sel_end_input_val),
                    true,
                    true,
                ))
                .child(
                    small_toggle("foley-sel-end-plus", "+100ms", false)
                        .debug_selector(|| "foley-sel-end-plus".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                s.step_selection_ms(FoleyRangeField::EndSec, 100.0);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    small_toggle("foley-set-end", "Set End", false)
                        .debug_selector(|| "foley-set-end".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                let start = s.selection.map_or(0, |r| r.start);
                                let end = s.view_end;
                                s.set_selection_bounds_frames(start.min(end), end);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    small_toggle("foley-sel-all", "Select All", false)
                        .debug_selector(|| "foley-sel-all".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                let total = s.working_frames.len();
                                s.set_selection_bounds_frames(0, total);
                            }
                            cx.notify();
                        })),
                )
                .child(
                    small_toggle("foley-sel-clear", "Clear", false)
                        .debug_selector(|| "foley-sel-clear".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                s.set_selection(None);
                            }
                            cx.notify();
                        })),
                ),
        )
        // 5. Editing toolbar
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .flex_wrap()
                .child(
                    small_toggle("foley-trim", "Trim", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor
                                && let Err(err) = s.trim_selection()
                            {
                                s.status_message = Some(err);
                            }
                            cx.notify();
                        },
                    )),
                )
                .child(
                    small_toggle("foley-cut", "Cut", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor
                                && let Err(err) = s.cut_selection()
                            {
                                s.status_message = Some(err);
                            }
                            cx.notify();
                        },
                    )),
                )
                .child(
                    small_toggle("foley-auto-trim", "Auto Trim Silence", false).on_click(
                        cx.listener(|this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor
                                && let Err(err) = s.auto_trim_silence()
                            {
                                s.status_message = Some(err);
                            }
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    small_toggle("foley-fade-in", "Fade In", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                s.apply_fade(true);
                            }
                            cx.notify();
                        },
                    )),
                )
                .child(
                    small_toggle("foley-fade-out", "Fade Out", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            if let Some(s) = &mut this.foley_editor {
                                s.apply_fade(false);
                            }
                            cx.notify();
                        },
                    )),
                )
                .child(
                    small_toggle(
                        "foley-undo",
                        format!("Undo ({})", session.undo_stack.len()),
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = &mut this.foley_editor {
                            s.undo();
                        }
                        cx.notify();
                    })),
                )
                .child(
                    small_toggle(
                        "foley-redo",
                        format!("Redo ({})", session.redo_stack.len()),
                        false,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = &mut this.foley_editor {
                            s.redo();
                        }
                        cx.notify();
                    })),
                ),
        )
        // 6. EQ preview panel
        .child(
            div()
                .p_2()
                .rounded_sm()
                .bg(rgb(BG_CARD))
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .min_w(px(0.0))
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .min_w(px(0.0))
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(TEXT_PRIMARY))
                                        .child("Offline EQ Preview"),
                                )
                                .child(
                                    small_toggle(
                                        "foley-eq-preview-toggle",
                                        if session.eq_preview_enabled {
                                            "EQ Preview: ON"
                                        } else {
                                            "EQ Preview: BYPASS"
                                        },
                                        session.eq_preview_enabled,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.eq_preview_enabled = !s.eq_preview_enabled;
                                            }
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .min_w(px(0.0))
                                .items_center()
                                .gap_1()
                                .child(small_toggle("foley-eq-flat", "Flat", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        if let Some(s) = &mut this.foley_editor {
                                            s.apply_eq_preset(FoleyEqPreset::Flat);
                                        }
                                        cx.notify();
                                    }),
                                ))
                                .child(
                                    small_toggle("foley-eq-rumble", "Rumble Cut", false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.apply_eq_preset(FoleyEqPreset::FoleyRumbleCut);
                                            }
                                            cx.notify();
                                        }),
                                    ),
                                )
                                .child(
                                    small_toggle("foley-eq-presence", "Voice Presence", false)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.apply_eq_preset(FoleyEqPreset::VoicePresence);
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(small_toggle("foley-eq-crisp", "Crisp", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        if let Some(s) = &mut this.foley_editor {
                                            s.apply_eq_preset(FoleyEqPreset::CrispFoley);
                                        }
                                        cx.notify();
                                    }),
                                ))
                                .child(
                                    small_toggle_with_icon(
                                        "foley-eq-add-band",
                                        render_svg_icon(
                                            IconKind::Plus,
                                            ICON_SIZE_XS_PX,
                                            TEXT_PRIMARY,
                                        ),
                                        "Band",
                                        false,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, _, cx| {
                                            if let Some(s) = &mut this.foley_editor {
                                                s.add_eq_band();
                                            }
                                            cx.notify();
                                        },
                                    )),
                                ),
                        ),
                )
                .child(
                    div()
                        .h(px(64.0))
                        .w_full()
                        .rounded_sm()
                        .bg(rgb(BG_TRACK))
                        .border_1()
                        .border_color(rgb(BORDER_SUBTLE))
                        .child(
                            canvas(
                                |bounds, _, _| bounds,
                                move |bounds, _, window, _| {
                                    paint_foley_eq_curve(
                                        bounds,
                                        &eq_for_curve,
                                        sr as f32,
                                        &mut eq_curve_cache.borrow_mut(),
                                        window,
                                    );
                                },
                            )
                            .size_full(),
                        ),
                )
                .child(band_rows),
        )
        // 7. Export controls
        .child(
            div()
                .flex()
                .flex_wrap()
                .min_w(px(0.0))
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(ACCENT_GREEN))
                        .child(session.status_message.unwrap_or_default()),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .min_w(px(0.0))
                        .items_center()
                        .gap_2()
                        .child(small_toggle("foley-save-new", "Save New", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.save_foley_editor(false);
                                cx.notify();
                            }),
                        ))
                        .child(
                            small_toggle("foley-save-overwrite", "Overwrite (Backup)", false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_foley_editor(true);
                                    cx.notify();
                                })),
                        ),
                ),
        )
        .into_any_element()
    }
}
