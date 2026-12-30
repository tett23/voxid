//! `views/assets_sidebar` submodule of `VoxidApp` (root ADR 0178).

use crate::app::*;
use voxid::catalog::{CatalogAppEntry, CatalogDeviceEntry};
use voxid::config::MonitorDeviceMemo;

const SYSTEM_AUDIO_LABEL: &str = "System Audio (Loopback)";

fn device_label(dev: &CatalogDeviceEntry) -> String {
    format!("{} ({} Hz)", dev.name, dev.sample_rate_hz)
}

fn app_label(app: &CatalogAppEntry) -> String {
    format!("{} (PID {})", app.name, app.pid)
}

// The rows of a device picker are named after what they choose, not after their place in the list,
// which can change between the press and the release of the button (root ADR 0278).

fn input_device_row(
    dev: &CatalogDeviceEntry,
    cx: &mut Context<VoxidApp>,
) -> gpui::Stateful<gpui::Div> {
    let (uid, name) = (dev.uid.clone(), dev.name.clone());
    pill_button(format!("pick-phys-in-{uid}"), device_label(dev), false).on_click(cx.listener(
        move |this, _, _, cx| {
            let uid = Some(uid.clone());
            this.add_picked_input(&name, InputSourceKind::PhysicalDevice, uid, None);
            cx.notify();
        },
    ))
}

fn app_row(app: &CatalogAppEntry, cx: &mut Context<VoxidApp>) -> gpui::Stateful<gpui::Div> {
    let id = format!(
        "pick-app-{}-{}",
        app.pid,
        app.bundle_id.as_deref().unwrap_or_default()
    );
    let name = app.name.clone();
    let selector = AppAudioSelector {
        bundle_id: app.bundle_id.clone(),
        process_name: Some(app.name.clone()),
        pid: Some(app.pid),
    };
    pill_button(id, app_label(app), false).on_click(cx.listener(move |this, _, _, cx| {
        let selector = Some(selector.clone());
        this.add_picked_input(&name, InputSourceKind::Application, None, selector);
        cx.notify();
    }))
}

fn system_audio_row(cx: &mut Context<VoxidApp>) -> gpui::Stateful<gpui::Div> {
    pill_button("pick-sys-audio", SYSTEM_AUDIO_LABEL, false).on_click(cx.listener(
        |this, _, _, cx| {
            this.add_picked_input("System Audio", InputSourceKind::SystemAudio, None, None);
            cx.notify();
        },
    ))
}

fn output_device_row(
    dev: &CatalogDeviceEntry,
    cx: &mut Context<VoxidApp>,
) -> gpui::Stateful<gpui::Div> {
    let (uid, name) = (dev.uid.clone(), dev.name.clone());
    pill_button(format!("pick-phys-out-{uid}"), device_label(dev), false).on_click(cx.listener(
        move |this, _, _, cx| {
            let uid = Some(uid.clone());
            this.add_picked_output(&name, OutputTargetKind::PhysicalDevice, uid);
            cx.notify();
        },
    ))
}

fn monitor_device_row(
    dev: &CatalogDeviceEntry,
    cx: &mut Context<VoxidApp>,
) -> gpui::Stateful<gpui::Div> {
    let memo = MonitorDeviceMemo {
        uid: dev.uid.clone(),
        name: dev.name.clone(),
    };
    pill_button(format!("pick-mon-{}", dev.uid), dev.name.clone(), false).on_click(cx.listener(
        move |this, _, _, cx| {
            this.select_monitor_device(Some(memo.uid.clone()), Some(memo.clone()));
            cx.notify();
        },
    ))
}

impl VoxidApp {
    pub(in crate::app) fn render_assets_sidebar_tab(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut panel = div()
            .id("assets-panel-drop-target")
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(BG_PANEL))
            .track_focus(self.forms.text_focus())
            .on_scroll(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if this.dismiss_tooltip() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.handle_asset_text_key_down(event, cx);
            }))
            .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN))
            })
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                this.start_external_asset_import(None, paths.paths().to_vec());
                cx.notify();
            }));

        // Category filter pills (also act as category-specific external drop targets)
        let cat_bar = div()
            .flex()
            .items_center()
            .gap_1()
            .flex_wrap()
            .child(
                pill_button("asset-cat-all", "All", self.assets.category().is_none()).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.assets.show_category(None);
                        cx.notify();
                    }),
                ),
            )
            .child(
                pill_button(
                    "asset-cat-bgm",
                    "BGM",
                    self.assets.category() == Some(AudioAssetCategory::Bgm),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.assets.show_category(Some(AudioAssetCategory::Bgm));
                    cx.notify();
                }))
                .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN))
                })
                .on_drop(cx.listener(
                    |this, paths: &gpui::ExternalPaths, _, cx| {
                        this.start_external_asset_import(
                            Some(AudioAssetCategory::Bgm),
                            paths.paths().to_vec(),
                        );
                        cx.notify();
                    },
                )),
            )
            .child(
                pill_button(
                    "asset-cat-sfx",
                    "SFX",
                    self.assets.category() == Some(AudioAssetCategory::Sfx),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.assets.show_category(Some(AudioAssetCategory::Sfx));
                    cx.notify();
                }))
                .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN))
                })
                .on_drop(cx.listener(
                    |this, paths: &gpui::ExternalPaths, _, cx| {
                        this.start_external_asset_import(
                            Some(AudioAssetCategory::Sfx),
                            paths.paths().to_vec(),
                        );
                        cx.notify();
                    },
                )),
            )
            .child(
                pill_button(
                    "asset-cat-rec",
                    "Recorded",
                    self.assets.category() == Some(AudioAssetCategory::Recorded),
                )
                .debug_selector(|| "asset-cat-rec".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.assets
                        .show_category(Some(AudioAssetCategory::Recorded));
                    cx.notify();
                }))
                .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN))
                })
                .on_drop(cx.listener(
                    |this, paths: &gpui::ExternalPaths, _, cx| {
                        this.start_external_asset_import(
                            Some(AudioAssetCategory::Recorded),
                            paths.paths().to_vec(),
                        );
                        cx.notify();
                    },
                )),
            );
        panel = panel.child(cat_bar);

        // Search box & action buttons
        let is_search_focused = self.forms.is_editing(AssetTextField::SearchQuery);
        let search_display = if self.assets.search_text().is_empty() {
            "Search assets...".to_string()
        } else {
            self.assets.search_text().to_string()
        };
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    apply_control_height(div(), 1.0)
                        .id("asset-search-input")
                        .debug_selector(|| "asset-search-input".to_string())
                        .flex_1()
                        .px_2()
                        .rounded_sm()
                        .bg(rgb(BG_TRACK))
                        .border_1()
                        .border_color(rgb(if is_search_focused {
                            ACCENT_BLUE
                        } else {
                            BORDER_SUBTLE
                        }))
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_xs()
                        .text_color(rgb(if self.assets.search_text().is_empty() {
                            TEXT_MUTED
                        } else {
                            TEXT_PRIMARY
                        }))
                        .child(render_svg_icon(
                            IconKind::Search,
                            ICON_SIZE_SM_PX,
                            TEXT_MUTED,
                        ))
                        .child(search_display)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus_asset_text_field(AssetTextField::SearchQuery, window, cx);
                            cx.notify();
                        })),
                )
                .child(
                    pill_button("asset-rescan", "Rescan", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.start_asset_scan();
                            cx.notify();
                        },
                    )),
                )
                .child(
                    pill_button_with_icon(
                        "asset-toggle-manual",
                        render_svg_icon(
                            IconKind::Plus,
                            ICON_SIZE_SM_PX,
                            if self.forms.is_manual_asset_form_shown() {
                                TEXT_ON_ACCENT
                            } else {
                                TEXT_PRIMARY
                            },
                        ),
                        "Register",
                        self.forms.is_manual_asset_form_shown(),
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.forms.toggle_manual_asset_form();
                        cx.notify();
                    })),
                ),
        );

        // Non-blocking loading indicator when scan or import >= 500ms
        let now_ms = self.now_ms();
        let scan_loading =
            self.assets.is_scanning() && self.state.loading_tracker.is_spinner_visible(now_ms);
        let import_loading =
            self.assets.is_importing() && self.state.loading_tracker.is_spinner_visible(now_ms);
        if scan_loading || import_loading {
            let msg = if import_loading {
                "Importing dropped audio assets..."
            } else {
                "Scanning audio assets..."
            };
            panel = panel.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(BG_DROP_BLUE))
                    .border_1()
                    .border_color(rgb(ACCENT_BLUE))
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(msg),
            );
        }

        // Non-blocking status notification for skipped/failed external drop items (ADR 0020)
        if let Some(status) = self.assets.import_status() {
            panel = panel.child(
                div()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(0x2a1f1d))
                    .border_1()
                    .border_color(rgb(ACCENT_AMBER))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(status.to_string()),
                    )
                    .child(
                        crate::ui::controls::icon_button(
                            "asset-import-status-dismiss",
                            render_close_icon(TEXT_PRIMARY),
                            "Dismiss Import Status",
                            crate::ui::controls::ButtonVariant::Secondary,
                        )
                        .debug_selector(|| "asset-import-status-dismiss".to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.assets.dismiss_import_status();
                            cx.notify();
                        })),
                    ),
            );
        }

        // Manual asset registration form
        if self.forms.is_manual_asset_form_shown() {
            let name_focused = self.forms.is_editing(AssetTextField::ManualName);
            let path_focused = self.forms.is_editing(AssetTextField::ManualPath);
            panel = panel.child(
                div()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(BG_CARD))
                    .border_1()
                    .border_color(rgb(BORDER_SUBTLE))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("Register Manual Audio Asset"),
                    )
                    .child(
                        apply_control_height(div(), 1.0)
                            .id("manual-asset-name")
                            .debug_selector(|| "manual-asset-name".to_string())
                            .px_2()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .rounded_sm()
                            .bg(rgb(BG_TRACK))
                            .border_1()
                            .border_color(rgb(if name_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(
                                if self.forms.text(AssetTextField::ManualName).is_empty() {
                                    TEXT_MUTED
                                } else {
                                    TEXT_PRIMARY
                                },
                            ))
                            .child(if self.forms.text(AssetTextField::ManualName).is_empty() {
                                "Display name (optional)".to_string()
                            } else {
                                self.forms.text(AssetTextField::ManualName).to_string()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.focus_asset_text_field(AssetTextField::ManualName, window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        apply_control_height(div(), 1.0)
                            .id("manual-asset-path")
                            .debug_selector(|| "manual-asset-path".to_string())
                            .px_2()
                            .flex()
                            .flex_col()
                            .justify_center()
                            .rounded_sm()
                            .bg(rgb(BG_TRACK))
                            .border_1()
                            .border_color(rgb(if path_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(
                                if self.forms.text(AssetTextField::ManualPath).is_empty() {
                                    TEXT_MUTED
                                } else {
                                    TEXT_PRIMARY
                                },
                            ))
                            .child(if self.forms.text(AssetTextField::ManualPath).is_empty() {
                                "Path to audio file (.wav, .flac, .mp3, .ogg, .m4a)...".to_string()
                            } else {
                                self.forms.text(AssetTextField::ManualPath).to_string()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.focus_asset_text_field(AssetTextField::ManualPath, window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        small_toggle(
                                            "manual-cat-bgm",
                                            "BGM",
                                            self.forms.manual_asset_category()
                                                == AudioAssetCategory::Bgm,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.forms.choose_manual_asset_category(
                                                    AudioAssetCategory::Bgm,
                                                );
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle(
                                            "manual-cat-sfx",
                                            "SFX",
                                            self.forms.manual_asset_category()
                                                == AudioAssetCategory::Sfx,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.forms.choose_manual_asset_category(
                                                    AudioAssetCategory::Sfx,
                                                );
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle(
                                            "manual-cat-rec",
                                            "Recorded",
                                            self.forms.manual_asset_category()
                                                == AudioAssetCategory::Recorded,
                                        )
                                        .debug_selector(|| "manual-cat-rec".to_string())
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.forms.choose_manual_asset_category(
                                                    AudioAssetCategory::Recorded,
                                                );
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            )
                            .child(pill_button("manual-asset-save", "Save", true).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.register_manual_asset_from_form();
                                    cx.notify();
                                }),
                            )),
                    ),
            );
        }

        // Empty state or asset rows
        match self.assets.empty_state() {
            AssetBrowserEmptyState::NoAssetsInLibrary => {
                panel = panel.child(
                    empty_state_card(
                        "No audio assets found",
                        "Place audio files (.wav, .flac, .mp3, .ogg, .m4a, .aac) in assets/bgm, assets/sfx, or recordings, or register a file manually.",
                    )
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                pill_button_with_icon(
                                    "empty-reg-asset",
                                    render_svg_icon(IconKind::Plus, ICON_SIZE_SM_PX, TEXT_PRIMARY),
                                    "Register Asset",
                                    false,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.forms.show_manual_asset_form();
                                    cx.notify();
                                })),
                            )
                            .child(
                                pill_button("empty-rescan-asset", "Rescan", false).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.start_asset_scan();
                                        cx.notify();
                                    }),
                                ),
                            ),
                    ),
                );
            }
            AssetBrowserEmptyState::NoAssetsInCategory(cat) => {
                panel = panel.child(
                    empty_state_card(
                        &format!("No {} assets", cat.display_name()),
                        "No supported audio assets were found in this category.",
                    )
                    .child(
                        pill_button("empty-cat-all", "Show All", false).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.assets.show_category(None);
                                cx.notify();
                            },
                        )),
                    ),
                );
            }
            AssetBrowserEmptyState::NoFilterMatches { .. } => {
                panel = panel.child(
                    empty_state_card(
                        "No matching assets",
                        "No assets match the current category and search filter.",
                    )
                    .child(
                        pill_button("empty-clear-asset-filter", "Clear Filter", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.assets.clear_filter();
                                cx.notify();
                            }),
                        ),
                    ),
                );
            }
            AssetBrowserEmptyState::None => {
                for entry in self.assets.visible_entries() {
                    let entry_add = entry.clone();
                    let entry_preview = entry.clone();
                    let entry_edit = entry.clone();
                    let is_previewing = self.assets.previewing() == Some(entry.id.as_str());
                    let drag_payload = DraggedAsset {
                        asset_id: entry.id.clone(),
                        name: entry.name.clone(),
                        path: entry.path.clone(),
                        category: entry.category,
                    };
                    let ghost_label = entry.name.clone();
                    let ghost_cat = entry.category;
                    let row_dbg = entry.id.clone();
                    let add_dbg = format!("asset-add-{}", entry.id);
                    panel = panel.child(
                        div()
                            .id(SharedString::from(format!("asset-row-{}", entry.id)))
                            .debug_selector(move || format!("asset-row-{row_dbg}"))
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_TRACK))
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .on_drag(drag_payload, move |_, _, _, cx| {
                                cx.new(|_| DragAssetGhost {
                                    label: ghost_label.clone(),
                                    category: ghost_cat,
                                })
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .px_1()
                                            .rounded_sm()
                                            .bg(rgb(BG_CARD))
                                            .text_xs()
                                            .text_color(rgb(ACCENT_GREEN))
                                            .child(entry.category.display_name()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(rgb(TEXT_PRIMARY))
                                            .child(entry.name.clone()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_1()
                                    .child(
                                        small_toggle(
                                            format!("asset-prev-{}", entry.id),
                                            if is_previewing { "Stop" } else { "Play" },
                                            is_previewing,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.toggle_asset_preview(&entry_preview);
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle(
                                            format!("asset-edit-{}", entry.id),
                                            "Edit",
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.open_foley_editor_for_path(
                                                    std::path::Path::new(&entry_edit.path),
                                                    Some(entry_edit.name.clone()),
                                                );
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .when(
                                        matches!(
                                            entry.category,
                                            AudioAssetCategory::Sfx | AudioAssetCategory::Recorded
                                        ),
                                        |actions| {
                                            let entry_se = entry.clone();
                                            let btn_id = format!("asset-add-se-{}", entry.id);
                                            let dbg = btn_id.clone();
                                            actions.child(
                                                small_toggle(btn_id, "+ SE", false)
                                                    .debug_selector(move || dbg.clone())
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            let target =
                                                                this.selected_se_pad_target();
                                                            this.start_add_asset(&entry_se, target);
                                                            cx.notify();
                                                        },
                                                    )),
                                            )
                                        },
                                    )
                                    .child(
                                        small_icon_toggle(
                                            format!("asset-add-{}", entry.id),
                                            render_svg_icon(
                                                IconKind::Plus,
                                                ICON_SIZE_XS_PX,
                                                TEXT_PRIMARY,
                                            ),
                                            format!(
                                                "Add {} to {}",
                                                entry.name,
                                                AssetDeck::for_category(entry.category).label()
                                            ),
                                            false,
                                        )
                                        .debug_selector(move || add_dbg.clone())
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.add_asset_to_default_deck(&entry_add);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    );
                }
            }
        }

        panel
    }

    pub(in crate::app) fn render_picker_panel(
        &self,
        kind: PickerKind,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let caps = self.catalog_snapshot.capabilities;
        let is_browser = self.trial_banner.is_native_only_disabled();
        let query = self.picker_search_query.trim().to_ascii_lowercase();
        let matches_query = |label: &str| -> bool {
            query.is_empty() || label.to_ascii_lowercase().contains(&query)
        };

        let search_bar = apply_control_height(div(), 1.0)
            .id("picker-search-bar")
            .debug_selector(|| "picker-search-bar".to_string())
            .px_2()
            .rounded_sm()
            .bg(rgb(BG_WINDOW))
            .border_1()
            .border_color(rgb(ACCENT_BLUE))
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.picker_focus, cx);
                }),
            )
            .child(render_svg_icon(
                IconKind::Search,
                ICON_SIZE_SM_PX,
                TEXT_MUTED,
            ))
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(rgb(if self.picker_search_query.is_empty() {
                        TEXT_MUTED
                    } else {
                        TEXT_PRIMARY
                    }))
                    .child(if self.picker_search_query.is_empty() {
                        "Search...".to_string()
                    } else {
                        format!("{}|", self.picker_search_query)
                    }),
            )
            .when(!self.picker_search_query.is_empty(), |d| {
                d.child(
                    small_icon_toggle(
                        "picker-search-clear",
                        render_close_icon(TEXT_MUTED),
                        "Clear Picker Search",
                        false,
                    )
                    .debug_selector(|| "picker-search-clear".to_string())
                    .h(px(WCAG_TARGET_MIN_PX))
                    .min_h(px(WCAG_TARGET_MIN_PX))
                    .py_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.picker_search_query.clear();
                        cx.notify();
                    })),
                )
            });

        let mut list_body = div()
            .id("picker-scroll-list")
            .debug_selector(|| "picker-scroll-list".to_string())
            .track_scroll(&self.picker_scroll_handle)
            .max_h(px(260.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_1();

        match kind {
            PickerKind::InputSource => {
                if matches_query(VIRTUAL_INPUT_PICKER_LABEL) {
                    list_body = list_body.child(
                        pill_button("pick-in-virtual", VIRTUAL_INPUT_PICKER_LABEL, false)
                            .debug_selector(|| "pick-in-virtual".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_picked_input(
                                    "Virtual In",
                                    InputSourceKind::Virtual,
                                    None,
                                    None,
                                );
                                cx.notify();
                            })),
                    );
                }
                if self.ui.picker_replace_channel().is_none()
                    && matches_virtual_io_pair_query(&query)
                {
                    list_body = list_body.child(
                        pill_button("pick-in-virtual-pair", VIRTUAL_IO_PAIR_PICKER_LABEL, false)
                            .debug_selector(|| "pick-in-virtual-pair".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_virtual_io_pair();
                                cx.notify();
                            })),
                    );
                }

                list_body = list_body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("Physical Input"),
                );
                match picker_category_state(
                    !is_browser && caps.supports_physical_inputs,
                    self.catalog_snapshot.physical_inputs.len(),
                ) {
                    PickerCategoryState::Unsupported => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Native only (unavailable in browser)"),
                        );
                    }
                    PickerCategoryState::Empty => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("No physical input devices found"),
                        );
                    }
                    PickerCategoryState::Available(_) => {
                        for dev in &self.catalog_snapshot.physical_inputs {
                            if matches_query(&device_label(dev)) {
                                list_body = list_body.child(input_device_row(dev, cx));
                            }
                        }
                    }
                }

                list_body = list_body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("Application Audio"),
                );
                match picker_category_state(
                    !is_browser && caps.supports_application_audio,
                    self.catalog_snapshot.applications.len(),
                ) {
                    PickerCategoryState::Unsupported => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Native only (unavailable in browser)"),
                        );
                    }
                    PickerCategoryState::Empty => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("No playing or enumerable applications found"),
                        );
                    }
                    PickerCategoryState::Available(_) => {
                        for app in &self.catalog_snapshot.applications {
                            if matches_query(&app_label(app)) {
                                list_body = list_body.child(app_row(app, cx));
                            }
                        }
                    }
                }

                list_body = list_body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("System Audio"),
                );
                match picker_category_state(
                    !is_browser && caps.supports_system_audio,
                    usize::from(self.catalog_snapshot.system_audio_available),
                ) {
                    PickerCategoryState::Unsupported => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Native only (unavailable in browser)"),
                        );
                    }
                    PickerCategoryState::Empty => {
                        list_body = list_body
                            .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(
                            "System audio capture unavailable (check permissions or OS version)",
                        ));
                    }
                    PickerCategoryState::Available(_) => {
                        if matches_query(SYSTEM_AUDIO_LABEL) {
                            list_body = list_body.child(system_audio_row(cx));
                        }
                    }
                }

                for (deck, id) in [
                    (TrackDeck::Bgm, "pick-bgm-deck"),
                    (TrackDeck::Foley, "pick-foley-loops"),
                ] {
                    let label = Self::deck_picker_label(deck);
                    if !matches_query(label) {
                        continue;
                    }
                    let button = if self.has_deck_input(deck) {
                        pill_button_disabled(id, format!("{label} (already added)"))
                    } else {
                        pill_button(id, label, false).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.add_picked_deck_input(deck);
                                cx.notify();
                            },
                        ))
                    };
                    list_body = list_body
                        .child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(label))
                        .child(button.debug_selector(move || id.to_string()));
                }

                let unlinked_queues = self
                    .bridge
                    .as_ref()
                    .map(|b| b.unlinked_se_queues())
                    .unwrap_or_default();
                let show_new_se_queue = matches_query("SE Queue (SFX / Foley)")
                    || matches_query("+ New SE Queue (SFX / Foley)");
                let visible_unlinked: Vec<_> = unlinked_queues
                    .into_iter()
                    .filter(|q| {
                        let label = format!("Connect SE Queue: {}", q.name);
                        matches_query("SE Queue (SFX / Foley)") || matches_query(&label)
                    })
                    .collect();

                if show_new_se_queue || !visible_unlinked.is_empty() {
                    list_body = list_body.child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_MUTED))
                            .child("SE Queue (SFX / Foley)"),
                    );
                    if show_new_se_queue {
                        list_body = list_body.child(
                            pill_button("pick-se-queue-new", "+ New SE Queue (SFX / Foley)", false)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.add_se_queue_from_picker(None, None);
                                    cx.notify();
                                })),
                        );
                    }
                    for q in visible_unlinked {
                        let label = format!("Connect SE Queue: {}", q.name);
                        let qid = q.id.clone();
                        let qname = q.name.clone();
                        list_body = list_body.child(
                            pill_button(format!("pick-se-queue-link-{}", q.id), label, false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.add_se_queue_from_picker(Some(&qid), Some(&qname));
                                    cx.notify();
                                })),
                        );
                    }
                }
            }
            PickerKind::OutputTarget => {
                if matches_query(VIRTUAL_OUTPUT_PICKER_LABEL) {
                    list_body = list_body.child(
                        pill_button("pick-out-virtual", VIRTUAL_OUTPUT_PICKER_LABEL, false)
                            .debug_selector(|| "pick-out-virtual".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_picked_output(
                                    "Virtual Out",
                                    OutputTargetKind::Virtual,
                                    None,
                                );
                                cx.notify();
                            })),
                    );
                }
                if self.ui.picker_replace_channel().is_none()
                    && matches_virtual_io_pair_query(&query)
                {
                    list_body = list_body.child(
                        pill_button("pick-out-virtual-pair", VIRTUAL_IO_PAIR_PICKER_LABEL, false)
                            .debug_selector(|| "pick-out-virtual-pair".to_string())
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_virtual_io_pair();
                                cx.notify();
                            })),
                    );
                }
                list_body = list_body.child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT_MUTED))
                        .child("Physical Output"),
                );
                match picker_category_state(
                    !is_browser && caps.supports_physical_outputs,
                    self.catalog_snapshot.physical_outputs.len(),
                ) {
                    PickerCategoryState::Unsupported => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Native only (unavailable in browser)"),
                        );
                    }
                    PickerCategoryState::Empty => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("No physical output devices found"),
                        );
                    }
                    PickerCategoryState::Available(_) => {
                        for dev in &self.catalog_snapshot.physical_outputs {
                            if matches_query(&device_label(dev)) {
                                list_body = list_body.child(output_device_row(dev, cx));
                            }
                        }
                    }
                }
            }
            PickerKind::MonitorDevice => {
                if matches_query("System Default") {
                    list_body = list_body.child(
                        pill_button("pick-mon-default", "System Default", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.select_monitor_device(
                                    Some("System Default".to_string()),
                                    None,
                                );
                                cx.notify();
                            }),
                        ),
                    );
                }
                if matches_query("None") {
                    list_body =
                        list_body.child(pill_button("pick-mon-none", "None", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.select_monitor_device(None, None);
                                cx.notify();
                            }),
                        ));
                }
                match picker_category_state(
                    !is_browser && caps.supports_physical_outputs,
                    self.catalog_snapshot.physical_outputs.len(),
                ) {
                    PickerCategoryState::Unsupported => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Native only (unavailable in browser)"),
                        );
                    }
                    PickerCategoryState::Empty => {
                        list_body = list_body.child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("No physical output devices found"),
                        );
                    }
                    PickerCategoryState::Available(_) => {
                        for dev in &self.catalog_snapshot.physical_outputs {
                            if matches_query(&dev.name) {
                                list_body = list_body.child(monitor_device_row(dev, cx));
                            }
                        }
                    }
                }
            }
        }
        if !is_browser && let Some(found) = self.found_since_picker_opened() {
            let caps = found.capabilities;
            let mut rows = Vec::new();
            match kind {
                PickerKind::InputSource => {
                    if caps.supports_physical_inputs {
                        let devices = found.physical_inputs.iter();
                        let devices = devices.filter(|dev| matches_query(&device_label(dev)));
                        rows.extend(devices.map(|dev| input_device_row(dev, cx)));
                    }
                    if caps.supports_application_audio {
                        let apps = found.applications.iter();
                        let apps = apps.filter(|app| matches_query(&app_label(app)));
                        rows.extend(apps.map(|app| app_row(app, cx)));
                    }
                    if caps.supports_system_audio
                        && found.system_audio_available
                        && matches_query(SYSTEM_AUDIO_LABEL)
                    {
                        rows.push(system_audio_row(cx));
                    }
                }
                PickerKind::OutputTarget if caps.supports_physical_outputs => {
                    let devices = found.physical_outputs.iter();
                    let devices = devices.filter(|dev| matches_query(&device_label(dev)));
                    rows.extend(devices.map(|dev| output_device_row(dev, cx)));
                }
                PickerKind::MonitorDevice if caps.supports_physical_outputs => {
                    let devices = found.physical_outputs.iter();
                    let devices = devices.filter(|dev| matches_query(&dev.name));
                    rows.extend(devices.map(|dev| monitor_device_row(dev, cx)));
                }
                PickerKind::OutputTarget | PickerKind::MonitorDevice => {}
            }
            if !rows.is_empty() {
                let heading = div().text_xs().text_color(rgb(TEXT_MUTED));
                list_body = list_body.child(heading.child("Newly Found")).children(rows);
            }
        }

        div()
            .id("picker-panel-container")
            .p_2()
            .rounded_sm()
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(ACCENT_BLUE))
            .flex()
            .flex_col()
            .gap_1()
            .track_focus(&self.picker_focus)
            .on_scroll(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                if this.dismiss_tooltip() {
                    cx.notify();
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                this.handle_picker_key_down(event, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.picker_focus, cx);
                }),
            )
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.close_picker() {
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(TEXT_PRIMARY))
                            .child(match kind {
                                PickerKind::InputSource => "Select Input Source",
                                PickerKind::OutputTarget => "Select Output Target",
                                PickerKind::MonitorDevice => "Select Monitor Output",
                            }),
                    )
                    .child(
                        small_icon_toggle(
                            "picker-close",
                            render_close_icon(TEXT_MUTED),
                            "Close Picker",
                            false,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.close_picker();
                            cx.notify();
                        })),
                    ),
            )
            .child(search_bar)
            .child(list_body)
    }
}
