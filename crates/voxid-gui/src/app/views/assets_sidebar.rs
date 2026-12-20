//! `views/assets_sidebar` submodule of `VoxidApp` (root ADR 0178).

use crate::app::*;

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
            .track_focus(&self.asset_text_focus)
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
                pill_button("asset-cat-all", "All", self.asset_filter.category.is_none()).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.asset_filter.category = None;
                        cx.notify();
                    }),
                ),
            )
            .child(
                pill_button(
                    "asset-cat-bgm",
                    "BGM",
                    self.asset_filter.category == Some(AudioAssetCategory::Bgm),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.asset_filter.category = Some(AudioAssetCategory::Bgm);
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
                    self.asset_filter.category == Some(AudioAssetCategory::Sfx),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.asset_filter.category = Some(AudioAssetCategory::Sfx);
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
                    self.asset_filter.category == Some(AudioAssetCategory::Recorded),
                )
                .debug_selector(|| "asset-cat-rec".to_string())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.asset_filter.category = Some(AudioAssetCategory::Recorded);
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
        let is_search_focused = self.active_asset_text_field == Some(AssetTextField::SearchQuery);
        let search_display = if self.asset_filter.query.is_empty() {
            "Search assets...".to_string()
        } else {
            self.asset_filter.query.clone()
        };
        panel = panel.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .id("asset-search-input")
                        .flex_1()
                        .px_2()
                        .py_1()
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
                        .text_color(rgb(if self.asset_filter.query.is_empty() {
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
                            this.active_asset_text_field = Some(AssetTextField::SearchQuery);
                            this.asset_text_focus.focus(window, cx);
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
                            if self.show_manual_asset_form {
                                TEXT_ON_ACCENT
                            } else {
                                TEXT_PRIMARY
                            },
                        ),
                        "Register",
                        self.show_manual_asset_form,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_manual_asset_form = !this.show_manual_asset_form;
                        cx.notify();
                    })),
                ),
        );

        // Non-blocking loading indicator when scan or import >= 500ms
        let now_ms = self.now_ms();
        let scan_loading = self.asset_scan_op_id.is_some()
            && self.state.loading_tracker.is_spinner_visible(now_ms);
        let import_loading = self.asset_import_op_id.is_some()
            && self.state.loading_tracker.is_spinner_visible(now_ms);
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
        if let Some(status) = &self.asset_import_status {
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
                            .child(status.clone()),
                    )
                    .child(
                        div()
                            .id("asset-import-status-dismiss")
                            .debug_selector(|| "asset-import-status-dismiss".to_string())
                            .min_w(px(WCAG_TARGET_MIN_PX))
                            .min_h(px(WCAG_TARGET_MIN_PX))
                            .flex_shrink_0()
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(BORDER_SUBTLE))
                            .bg(rgb(BG_CARD))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(render_close_icon(TEXT_PRIMARY))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.asset_import_status = None;
                                cx.notify();
                            })),
                    ),
            );
        }

        // Manual asset registration form
        if self.show_manual_asset_form {
            let name_focused = self.active_asset_text_field == Some(AssetTextField::ManualName);
            let path_focused = self.active_asset_text_field == Some(AssetTextField::ManualPath);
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
                        div()
                            .id("manual-asset-name")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_TRACK))
                            .border_1()
                            .border_color(rgb(if name_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.manual_asset_name.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.manual_asset_name.is_empty() {
                                "Display name (optional)".to_string()
                            } else {
                                self.manual_asset_name.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field = Some(AssetTextField::ManualName);
                                this.asset_text_focus.focus(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("manual-asset-path")
                            .px_2()
                            .py_1()
                            .rounded_sm()
                            .bg(rgb(BG_TRACK))
                            .border_1()
                            .border_color(rgb(if path_focused {
                                ACCENT_BLUE
                            } else {
                                BORDER_SUBTLE
                            }))
                            .text_xs()
                            .text_color(rgb(if self.manual_asset_path.is_empty() {
                                TEXT_MUTED
                            } else {
                                TEXT_PRIMARY
                            }))
                            .child(if self.manual_asset_path.is_empty() {
                                "Path to audio file (.wav, .flac, .mp3, .ogg, .m4a)...".to_string()
                            } else {
                                self.manual_asset_path.clone()
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.active_asset_text_field = Some(AssetTextField::ManualPath);
                                this.asset_text_focus.focus(window, cx);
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
                                            self.manual_asset_category == AudioAssetCategory::Bgm,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.manual_asset_category =
                                                    AudioAssetCategory::Bgm;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle(
                                            "manual-cat-sfx",
                                            "SFX",
                                            self.manual_asset_category == AudioAssetCategory::Sfx,
                                        )
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.manual_asset_category =
                                                    AudioAssetCategory::Sfx;
                                                cx.notify();
                                            }),
                                        ),
                                    )
                                    .child(
                                        small_toggle(
                                            "manual-cat-rec",
                                            "Recorded",
                                            self.manual_asset_category
                                                == AudioAssetCategory::Recorded,
                                        )
                                        .debug_selector(|| "manual-cat-rec".to_string())
                                        .on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.manual_asset_category =
                                                    AudioAssetCategory::Recorded;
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
        match self.asset_catalog.empty_state(&self.asset_filter) {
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
                                    this.show_manual_asset_form = true;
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
                                this.asset_filter.category = None;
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
                                this.asset_filter = AssetBrowserFilter::default();
                                cx.notify();
                            }),
                        ),
                    ),
                );
            }
            AssetBrowserEmptyState::None => {
                for entry in self.asset_catalog.filtered(&self.asset_filter) {
                    let entry_add = entry.clone();
                    let entry_preview = entry.clone();
                    let entry_edit = entry.clone();
                    let is_previewing =
                        self.previewing_asset_input.as_deref() == Some(entry.id.as_str());
                    let drag_payload = DraggedAsset {
                        asset_id: entry.id.clone(),
                        name: entry.name.clone(),
                        path: entry.path.clone(),
                        category: entry.category,
                    };
                    let ghost_label = entry.name.clone();
                    let ghost_cat = entry.category;
                    let row_dbg = entry.id.clone();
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
                                                            this.start_add_asset_as_se_button(
                                                                &entry_se,
                                                            );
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
                                            format!("Add {}", entry.name),
                                            false,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| {
                                                this.add_asset_to_input(&entry_add, None);
                                                cx.notify();
                                            }),
                                        ),
                                    ),
                            ),
                    );
                }
            }
        }

        // Dedicated input drop zone while on the Assets tab (ADR 0019)
        panel = panel.child(
            div()
                .id("assets-input-drop-zone")
                .mt_2()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(BORDER_SUBTLE))
                .bg(rgb(BG_TRACK))
                .drag_over::<DraggedAsset>(|style, _, _, _| {
                    style.border_color(rgb(ACCENT_GREEN)).bg(rgb(BG_DROP_GREEN))
                })
                .on_drop(cx.listener(|this, dragged: &DraggedAsset, _, cx| {
                    let entry = AudioAssetEntry {
                        id: dragged.asset_id.clone(),
                        name: dragged.name.clone(),
                        path: dragged.path.clone(),
                        category: dragged.category,
                        is_manual: false,
                    };
                    this.add_asset_to_input(&entry, None);
                    cx.notify();
                }))
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .child("Drop asset here to add as Input"),
        );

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

        let search_bar = div()
            .id("picker-search-bar")
            .debug_selector(|| "picker-search-bar".to_string())
            .px_2()
            .py_1()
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
                if self.active_picker_replace_channel.is_none()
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
                        for (idx, dev) in self.catalog_snapshot.physical_inputs.iter().enumerate() {
                            let label = format!("{} ({} Hz)", dev.name, dev.sample_rate_hz);
                            if !matches_query(&label) {
                                continue;
                            }
                            let uid = dev.uid.clone();
                            let name = dev.name.clone();
                            list_body = list_body.child(
                                pill_button(format!("pick-phys-in-{idx}"), label, false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.add_picked_input(
                                            &name,
                                            InputSourceKind::PhysicalDevice,
                                            Some(uid.clone()),
                                            None,
                                        );
                                        cx.notify();
                                    }),
                                ),
                            );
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
                        for (idx, app) in self.catalog_snapshot.applications.iter().enumerate() {
                            let label = format!("{} (PID {})", app.name, app.pid);
                            if !matches_query(&label) {
                                continue;
                            }
                            let name = app.name.clone();
                            let selector = AppAudioSelector {
                                bundle_id: app.bundle_id.clone(),
                                process_name: Some(app.name.clone()),
                                pid: Some(app.pid),
                            };
                            list_body = list_body.child(
                                pill_button(format!("pick-app-{idx}"), label, false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.add_picked_input(
                                            &name,
                                            InputSourceKind::Application,
                                            None,
                                            Some(selector.clone()),
                                        );
                                        cx.notify();
                                    }),
                                ),
                            );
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
                        if matches_query("System Audio (Loopback)") {
                            list_body = list_body.child(
                                pill_button("pick-sys-audio", "System Audio (Loopback)", false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.add_picked_input(
                                            "System Audio",
                                            InputSourceKind::SystemAudio,
                                            None,
                                            None,
                                        );
                                        cx.notify();
                                    })),
                            );
                        }
                    }
                }

                if matches_query("Loop Audio (BGM)") {
                    list_body = list_body
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Loop Audio (BGM)"),
                        )
                        .child(
                            pill_button("pick-loop-audio", "Loop Audio (BGM)", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.add_picked_file_input(
                                        "BGM Loop",
                                        InputSourceKind::LoopAudio,
                                        "assets/bgm_loop.wav",
                                        true,
                                    );
                                    cx.notify();
                                }),
                            ),
                        );
                }

                if matches_query("Foley / One-Shot Audio (SFX)") {
                    list_body = list_body
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(TEXT_MUTED))
                                .child("Foley / One-Shot Audio"),
                        )
                        .child(
                            pill_button(
                                "pick-oneshot-audio",
                                "Foley / One-Shot Audio (SFX)",
                                false,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.add_picked_file_input(
                                    "SFX One-Shot",
                                    InputSourceKind::OneShotAudio,
                                    "assets/sfx.wav",
                                    false,
                                );
                                cx.notify();
                            })),
                        );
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
                if self.active_picker_replace_channel.is_none()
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
                        for (idx, dev) in self.catalog_snapshot.physical_outputs.iter().enumerate()
                        {
                            let label = format!("{} ({} Hz)", dev.name, dev.sample_rate_hz);
                            if !matches_query(&label) {
                                continue;
                            }
                            let uid = dev.uid.clone();
                            let name = dev.name.clone();
                            list_body = list_body.child(
                                pill_button(format!("pick-phys-out-{idx}"), label, false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.add_picked_output(
                                            &name,
                                            OutputTargetKind::PhysicalDevice,
                                            Some(uid.clone()),
                                        );
                                        cx.notify();
                                    }),
                                ),
                            );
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
                                    "System Default".to_string(),
                                    Some("System Default".to_string()),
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
                                this.select_monitor_device("None".to_string(), None);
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
                        for (idx, dev) in self.catalog_snapshot.physical_outputs.iter().enumerate()
                        {
                            let label = dev.name.clone();
                            if !matches_query(&label) {
                                continue;
                            }
                            let uid = dev.uid.clone();
                            list_body = list_body.child(
                                pill_button(format!("pick-mon-{idx}"), label.clone(), false)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_monitor_device(
                                            label.clone(),
                                            Some(uid.clone()),
                                        );
                                        cx.notify();
                                    })),
                            );
                        }
                    }
                }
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
