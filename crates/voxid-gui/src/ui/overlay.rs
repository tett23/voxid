//! Unified modal backdrops, confirmation dialogs, context menus, toast banners, and tooltip cards
//! (root ADR 0178).

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    px, rgb, rgba,
};

use crate::ui::tokens::{
    ACCENT_BLUE, BACKDROP_MODAL, BG_CARD, BG_PANEL, MODAL_VIEWPORT_MARGIN_PX, TEXT_MUTED,
    TEXT_PRIMARY,
};

/// Structural specification for a modal backdrop and centered card (root ADR 0178).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModalFrameSpec {
    pub backdrop_id: &'static str,
    pub card_id: &'static str,
    pub width_px: f32,
    pub max_height_px: Option<f32>,
    pub border_color: u32,
}

/// Clamps modal card `(width, max_height)` inside the viewport leaving [`MODAL_VIEWPORT_MARGIN_PX`]
/// margin total across opposite edges (root ADR 0199).
#[must_use]
pub fn clamp_modal_card_bounds(
    spec: ModalFrameSpec,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    let safe_vw = if viewport_w.is_finite() && viewport_w > 0.0 {
        viewport_w
    } else {
        spec.width_px + MODAL_VIEWPORT_MARGIN_PX
    };
    let safe_vh = if viewport_h.is_finite() && viewport_h > 0.0 {
        viewport_h
    } else {
        spec.max_height_px.unwrap_or(720.0) + MODAL_VIEWPORT_MARGIN_PX
    };
    let max_w = (safe_vw - MODAL_VIEWPORT_MARGIN_PX).max(240.0);
    let max_h = (safe_vh - MODAL_VIEWPORT_MARGIN_PX).max(160.0);
    let card_w = spec.width_px.min(max_w);
    let card_max_h = spec.max_height_px.unwrap_or(f32::INFINITY).min(max_h);
    (card_w, card_max_h)
}

type MouseDownHandler = Box<dyn Fn(&MouseDownEvent, &mut Window, &mut App) + 'static>;
type KeyDownHandler = Box<dyn Fn(&KeyDownEvent, &mut Window, &mut App) + 'static>;

fn block_all_pointer_and_scroll(el: gpui::Stateful<gpui::Div>) -> gpui::Stateful<gpui::Div> {
    el.on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
        .on_mouse_move(|_, _, cx| cx.stop_propagation())
        .on_scroll(|_, _, cx| cx.stop_propagation())
}

/// Standardized modal container enforcing `.occlude()`, `BACKDROP_MODAL`, and all 8 pointer/scroll
/// propagation blockers on the backdrop (root ADR 0178, invariant `I2`).
pub struct ModalFrame {
    spec: ModalFrameSpec,
    role: gpui::Role,
    aria_label: Option<SharedString>,
    card_max_width_px: Option<f32>,
    viewport_size: Option<(f32, f32)>,
    backdrop_left_down: Option<MouseDownHandler>,
    backdrop_focus: Option<FocusHandle>,
    backdrop_key_down: Option<KeyDownHandler>,
    card_focus: Option<FocusHandle>,
    card_key_down: Option<KeyDownHandler>,
    children: Vec<AnyElement>,
}

impl ModalFrame {
    /// Creates a new modal frame from `spec`.
    #[must_use]
    pub fn new(spec: ModalFrameSpec) -> Self {
        Self {
            spec,
            role: gpui::Role::Dialog,
            aria_label: None,
            card_max_width_px: None,
            viewport_size: None,
            backdrop_left_down: None,
            backdrop_focus: None,
            backdrop_key_down: None,
            card_focus: None,
            card_key_down: None,
            children: Vec::new(),
        }
    }

    /// Overrides the accessible role exposed on the modal card (default `Role::Dialog`).
    #[must_use]
    pub fn role(mut self, role: gpui::Role) -> Self {
        self.role = role;
        self
    }

    /// Sets the accessible label exposed on the modal card.
    #[must_use]
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// Returns the underlying [`ModalFrameSpec`].
    #[must_use]
    pub const fn spec(&self) -> ModalFrameSpec {
        self.spec
    }

    /// Applies an upper width bound to the modal card.
    #[must_use]
    pub fn card_max_width_px(mut self, max_width_px: f32) -> Self {
        self.card_max_width_px = Some(max_width_px);
        self
    }

    /// Clamps modal card dimensions to the supplied viewport `(width, height)` in logical px (root ADR 0199).
    #[must_use]
    pub fn viewport_size(mut self, viewport_w: f32, viewport_h: f32) -> Self {
        self.viewport_size = Some((viewport_w, viewport_h));
        self
    }

    /// Registers a left-button mouse-down handler on the backdrop outside the card.
    ///
    /// `ModalFrame` always invokes `cx.stop_propagation()` after `handler` so clicks never leak
    /// to elements beneath the modal.
    #[must_use]
    pub fn on_backdrop_mouse_down(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.backdrop_left_down = Some(Box::new(handler));
        self
    }

    /// Tracks `focus_handle` on the modal backdrop.
    #[must_use]
    pub fn backdrop_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.backdrop_focus = Some(focus_handle.clone());
        self
    }

    /// Registers a key-down listener on the modal backdrop.
    #[must_use]
    pub fn on_backdrop_key_down(
        mut self,
        handler: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.backdrop_key_down = Some(Box::new(handler));
        self
    }

    /// Tracks `focus_handle` on the modal card.
    #[must_use]
    pub fn card_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.card_focus = Some(focus_handle.clone());
        self
    }

    /// Registers a key-down listener on the modal card.
    #[must_use]
    pub fn on_card_key_down(
        mut self,
        handler: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.card_key_down = Some(Box::new(handler));
        self
    }

    /// Appends a child element to the modal card.
    #[must_use]
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }

    /// Appends multiple child elements to the modal card.
    #[must_use]
    pub fn children(mut self, children: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.children
            .extend(children.into_iter().map(IntoElement::into_any_element));
        self
    }

    /// Builds the GPUI element tree with `.occlude()`, `BACKDROP_MODAL`, and all 8 event blockers.
    #[must_use]
    pub fn build(self) -> gpui::Stateful<gpui::Div> {
        let backdrop_id = self.spec.backdrop_id;
        let card_id = self.spec.card_id;

        let effective_spec = ModalFrameSpec {
            width_px: match self.card_max_width_px {
                Some(max_w) => self.spec.width_px.min(max_w),
                None => self.spec.width_px,
            },
            ..self.spec
        };
        let mut card = div()
            .id(card_id)
            .debug_selector(move || card_id.to_string())
            .role(self.role)
            .accessibility_id(card_id)
            .when_some(self.aria_label, |el, label| el.aria_label(label))
            .tab_group();
        card = match self.viewport_size {
            Some((vw, vh)) => {
                let (clamped_w, clamped_max_h) = clamp_modal_card_bounds(effective_spec, vw, vh);
                card.w(px(clamped_w)).max_w_full().max_h(px(clamped_max_h))
            }
            None => card
                .w(px(effective_spec.width_px))
                .max_w_full()
                .when_some(effective_spec.max_height_px, |el, max_h| {
                    el.max_h(px(max_h))
                })
                .max_h_full(),
        };
        let mut card = card
            .overflow_y_scroll()
            .p_4()
            .rounded_md()
            .bg(rgb(BG_PANEL))
            .border_1()
            .border_color(rgb(self.spec.border_color))
            .flex()
            .flex_col()
            .gap_3()
            // Stop pointer-down inside the card so it never triggers an optional backdrop dismiss.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation());

        if let Some(focus) = self.card_focus {
            card = card.track_focus(&focus);
        }
        if let Some(on_key_down) = self.card_key_down {
            card = card.on_key_down(on_key_down);
        }
        card = card.children(self.children);

        let mut backdrop = div()
            .id(backdrop_id)
            .debug_selector(move || backdrop_id.to_string())
            .absolute()
            .inset_0()
            .p(px(MODAL_VIEWPORT_MARGIN_PX * 0.5))
            .occlude()
            .bg(rgba(BACKDROP_MODAL))
            .flex()
            .items_center()
            .justify_center();

        backdrop = match self.backdrop_left_down {
            Some(handler) => backdrop.on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                handler(ev, window, cx);
                cx.stop_propagation();
            }),
            None => backdrop.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
        };

        backdrop = block_all_pointer_and_scroll(backdrop);

        if let Some(focus) = self.backdrop_focus {
            backdrop = backdrop.track_focus(&focus);
        }
        if let Some(on_key_down) = self.backdrop_key_down {
            backdrop = backdrop.on_key_down(on_key_down);
        }

        backdrop.child(card)
    }
}

impl IntoElement for ModalFrame {
    type Element = <gpui::Stateful<gpui::Div> as IntoElement>::Element;

    fn into_element(self) -> Self::Element {
        self.build().into_element()
    }
}

/// Standardized confirmation dialog built on [`ModalFrame`], supporting 2-choice and 3-choice
/// action rows (root ADR 0178).
pub struct ConfirmDialogFrame {
    frame: ModalFrame,
    title: SharedString,
    body_lines: Vec<SharedString>,
    checkbox: Option<AnyElement>,
    actions: Vec<AnyElement>,
}

impl ConfirmDialogFrame {
    /// Creates a confirmation dialog backed by a [`ModalFrame`].
    #[must_use]
    pub fn new(spec: ModalFrameSpec, title: impl Into<SharedString>) -> Self {
        let title: SharedString = title.into();
        Self {
            frame: ModalFrame::new(spec)
                .role(gpui::Role::AlertDialog)
                .aria_label(title.clone()),
            title,
            body_lines: Vec::new(),
            checkbox: None,
            actions: Vec::new(),
        }
    }

    /// Appends an optional consent checkbox above the action row (root ADR 0202).
    #[must_use]
    pub fn checkbox(mut self, checkbox: impl IntoElement) -> Self {
        self.checkbox = Some(checkbox.into_any_element());
        self
    }

    /// Appends a body paragraph line.
    #[must_use]
    pub fn body(mut self, text: impl Into<SharedString>) -> Self {
        self.body_lines.push(text.into());
        self
    }

    /// Appends multiple body lines rendered in a vertical stack.
    #[must_use]
    pub fn body_lines(mut self, lines: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        self.body_lines.extend(lines.into_iter().map(Into::into));
        self
    }

    /// Appends an action button to the right-aligned footer row.
    #[must_use]
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// Registers an optional backdrop left-button handler (still stopping propagation).
    #[must_use]
    pub fn on_backdrop_mouse_down(
        mut self,
        handler: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.frame = self.frame.on_backdrop_mouse_down(handler);
        self
    }

    /// Clamps dialog card dimensions to the supplied viewport `(width, height)` in logical px (root ADR 0199).
    #[must_use]
    pub fn viewport_size(mut self, viewport_w: f32, viewport_h: f32) -> Self {
        self.frame = self.frame.viewport_size(viewport_w, viewport_h);
        self
    }

    /// Tracks `focus_handle` on the dialog backdrop (root ADR 0200).
    #[must_use]
    pub fn backdrop_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.frame = self.frame.backdrop_focus(focus_handle);
        self
    }

    /// Registers a key-down listener on the dialog backdrop (root ADR 0200).
    #[must_use]
    pub fn on_backdrop_key_down(
        mut self,
        handler: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.frame = self.frame.on_backdrop_key_down(handler);
        self
    }

    /// Tracks `focus_handle` on the dialog card (root ADR 0200).
    #[must_use]
    pub fn card_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.frame = self.frame.card_focus(focus_handle);
        self
    }

    /// Registers a key-down listener on the dialog card (root ADR 0200).
    #[must_use]
    pub fn on_card_key_down(
        mut self,
        handler: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.frame = self.frame.on_card_key_down(handler);
        self
    }

    /// Builds the confirmation dialog element tree.
    #[must_use]
    pub fn build(self) -> gpui::Stateful<gpui::Div> {
        let body = if self.body_lines.len() <= 1 {
            div()
                .w_full()
                .min_w(px(0.0))
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .children(self.body_lines)
        } else {
            div()
                .w_full()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .gap_1()
                .text_xs()
                .text_color(rgb(TEXT_MUTED))
                .children(self.body_lines.into_iter().map(|line| div().child(line)))
        };

        self.frame
            .child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .text_sm()
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(self.title),
            )
            .child(body)
            .when_some(self.checkbox, |el, cb| el.child(cb))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .children(self.actions),
            )
            .build()
    }
}

impl IntoElement for ConfirmDialogFrame {
    type Element = <gpui::Stateful<gpui::Div> as IntoElement>::Element;

    fn into_element(self) -> Self::Element {
        self.build().into_element()
    }
}

/// Positioned floating context menu frame with occlusion and pointer/scroll isolation within its
/// own bounds (root ADR 0178).
pub struct ContextMenuFrame {
    id: &'static str,
    left_px: f32,
    top_px: f32,
    width_px: Option<f32>,
    min_width_px: Option<f32>,
    padding_px: f32,
    max_height_px: Option<f32>,
    bg_color: u32,
    border_color: u32,
    children: Vec<AnyElement>,
}

impl ContextMenuFrame {
    /// Creates a floating context menu anchored at `(left_px, top_px)`.
    #[must_use]
    pub fn new(id: &'static str, left_px: f32, top_px: f32) -> Self {
        Self {
            id,
            left_px,
            top_px,
            width_px: None,
            min_width_px: None,
            padding_px: 4.0,
            max_height_px: None,
            bg_color: BG_CARD,
            border_color: ACCENT_BLUE,
            children: Vec::new(),
        }
    }

    /// Sets a fixed menu width in logical pixels.
    #[must_use]
    pub fn width_px(mut self, width_px: f32) -> Self {
        self.width_px = Some(width_px);
        self
    }

    /// Sets a minimum menu width in logical pixels.
    #[must_use]
    pub fn min_width_px(mut self, min_width_px: f32) -> Self {
        self.min_width_px = Some(min_width_px);
        self
    }

    /// Sets uniform inner padding in logical pixels.
    #[must_use]
    pub fn padding_px(mut self, padding_px: f32) -> Self {
        self.padding_px = padding_px;
        self
    }

    /// Caps menu height in logical pixels and enables vertical scrolling when content exceeds it.
    #[must_use]
    pub fn max_height_px(mut self, max_height_px: f32) -> Self {
        self.max_height_px = Some(max_height_px);
        self
    }

    /// Sets the menu surface background color token.
    #[must_use]
    pub fn bg_color(mut self, bg_color: u32) -> Self {
        self.bg_color = bg_color;
        self
    }

    /// Sets the menu border color token.
    #[must_use]
    pub fn border_color(mut self, border_color: u32) -> Self {
        self.border_color = border_color;
        self
    }

    /// Appends a menu item or separator.
    #[must_use]
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }

    /// Builds the context menu element tree with `.occlude()` and all 8 event blockers.
    #[must_use]
    pub fn build(self) -> gpui::Stateful<gpui::Div> {
        let id = self.id;
        let el = div()
            .id(id)
            .debug_selector(move || id.to_string())
            .role(gpui::Role::Menu)
            .accessibility_id(id)
            .absolute()
            .left(px(self.left_px))
            .top(px(self.top_px))
            .occlude()
            .when_some(self.width_px, |el, w| el.w(px(w)))
            .when_some(self.min_width_px, |el, w| el.min_w(px(w)))
            .when_some(self.max_height_px.filter(|h| h.is_finite()), |el, h| {
                el.max_h(px(h.max(0.0))).overflow_y_scroll()
            })
            .p(px(self.padding_px))
            .rounded_md()
            .bg(rgb(self.bg_color))
            .border_1()
            .border_color(rgb(self.border_color))
            .flex()
            .flex_col()
            .gap_1()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        block_all_pointer_and_scroll(el).children(self.children)
    }
}

impl IntoElement for ContextMenuFrame {
    type Element = <gpui::Stateful<gpui::Div> as IntoElement>::Element;

    fn into_element(self) -> Self::Element {
        self.build().into_element()
    }
}

/// Placement strategy for [`ToastBanner`] preventing focus obscuration (root ADR 0200, WCAG 2.4.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToastPlacement {
    #[default]
    BottomRight,
    TopRight,
    BottomLeft,
    TopLeft,
    Inline,
}

/// Axis-aligned rectangle in logical pixels used for toast collision checks (root ADR 0200).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF32 {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl RectF32 {
    #[must_use]
    pub fn right(self) -> f32 {
        self.x + self.width.max(0.0)
    }

    #[must_use]
    pub fn bottom(self) -> f32 {
        self.y + self.height.max(0.0)
    }

    #[must_use]
    pub fn overlap_area(self, other: Self) -> f32 {
        let ox = (self.right().min(other.right()) - self.x.max(other.x)).max(0.0);
        let oy = (self.bottom().min(other.bottom()) - self.y.max(other.y)).max(0.0);
        ox * oy
    }

    #[must_use]
    pub fn intersects(self, other: Self) -> bool {
        self.overlap_area(other) > 0.0
    }

    #[must_use]
    pub fn contains_rect(self, other: Self) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }
}

/// Chooses the first corner placement that does not intersect `focused_bounds`, falling back to
/// the minimal-overlap corner that does not completely contain `focused_bounds` (root ADR 0200).
#[must_use]
pub fn resolve_toast_placement(
    viewport: RectF32,
    toast_size: (f32, f32),
    focused_bounds: Option<RectF32>,
) -> ToastPlacement {
    let Some(focused) = focused_bounds else {
        return ToastPlacement::BottomRight;
    };
    let vw = viewport.width.max(0.0);
    let vh = viewport.height.max(0.0);
    let tw = toast_size.0.max(0.0).min(vw);
    let th = toast_size.1.max(0.0).min(vh);
    let side_margin = if vw < 640.0 { 16.0 } else { 20.0 };
    let v_margin = if vh < 320.0 { 12.0 } else { 56.0 };
    let max_x = (vw - tw - side_margin).max(0.0);
    let max_y = (vh - th - v_margin).max(0.0);
    let min_x = side_margin.min(max_x);
    let min_y = v_margin.min(max_y);

    let candidates = [
        (
            ToastPlacement::BottomRight,
            RectF32 {
                x: viewport.x + max_x,
                y: viewport.y + max_y,
                width: tw,
                height: th,
            },
        ),
        (
            ToastPlacement::TopRight,
            RectF32 {
                x: viewport.x + max_x,
                y: viewport.y + min_y,
                width: tw,
                height: th,
            },
        ),
        (
            ToastPlacement::BottomLeft,
            RectF32 {
                x: viewport.x + min_x,
                y: viewport.y + max_y,
                width: tw,
                height: th,
            },
        ),
        (
            ToastPlacement::TopLeft,
            RectF32 {
                x: viewport.x + min_x,
                y: viewport.y + min_y,
                width: tw,
                height: th,
            },
        ),
    ];

    for (placement, rect) in candidates {
        if !rect.intersects(focused) {
            return placement;
        }
    }

    candidates
        .into_iter()
        .filter(|(_, rect)| !rect.contains_rect(focused))
        .min_by(|(_, a), (_, b)| a.overlap_area(focused).total_cmp(&b.overlap_area(focused)))
        .or_else(|| {
            candidates.into_iter().min_by(|(_, a), (_, b)| {
                a.overlap_area(focused).total_cmp(&b.overlap_area(focused))
            })
        })
        .map_or(ToastPlacement::BottomRight, |(p, _)| p)
}

/// Positioned non-modal toast notification banner (root ADR 0178, root ADR 0200).
pub struct ToastBanner {
    id: &'static str,
    placement: ToastPlacement,
    bottom_px: f32,
    right_px: f32,
    max_width_px: Option<f32>,
    viewport_height_px: Option<f32>,
    focused_bounds: Option<RectF32>,
    border_color: u32,
    message: SharedString,
    actions: Vec<AnyElement>,
}

impl ToastBanner {
    /// Creates a toast banner anchored at the bottom-right corner of the viewport.
    #[must_use]
    pub fn new(id: &'static str, message: impl Into<SharedString>) -> Self {
        Self {
            id,
            placement: ToastPlacement::BottomRight,
            bottom_px: 56.0,
            right_px: 20.0,
            max_width_px: None,
            viewport_height_px: None,
            focused_bounds: None,
            border_color: ACCENT_BLUE,
            message: message.into(),
            actions: Vec::new(),
        }
    }

    /// Sets the placement strategy (`Inline` renders as a non-overlay flex row) (root ADR 0200).
    #[must_use]
    pub fn placement(mut self, placement: ToastPlacement) -> Self {
        self.placement = placement;
        self
    }

    /// Supplies viewport `(width, height)` in logical pixels for clamping and collision checks (root ADR 0200).
    #[must_use]
    pub fn viewport_size(mut self, viewport_w: f32, viewport_h: f32) -> Self {
        self = self.viewport_width(viewport_w);
        if viewport_h.is_finite() && viewport_h > 0.0 {
            self.viewport_height_px = Some(viewport_h);
        }
        self
    }

    /// Supplies focused element bounds so overlay toasts dodge the focused control (root ADR 0200).
    #[must_use]
    pub fn focused_bounds(mut self, focused_bounds: Option<RectF32>) -> Self {
        self.focused_bounds = focused_bounds;
        self
    }

    /// Clamps the toast width within the given viewport width (root ADR 0199).
    #[must_use]
    pub fn viewport_width(mut self, viewport_w: f32) -> Self {
        if viewport_w.is_finite() && viewport_w > 0.0 {
            self.max_width_px = Some((viewport_w - 32.0).max(200.0));
            if viewport_w < 640.0 {
                self.right_px = self.right_px.min(16.0);
            }
        }
        self
    }

    /// Overrides the bottom offset in logical pixels.
    #[must_use]
    pub fn bottom_px(mut self, bottom_px: f32) -> Self {
        self.bottom_px = bottom_px;
        self
    }

    /// Overrides the right offset in logical pixels.
    #[must_use]
    pub fn right_px(mut self, right_px: f32) -> Self {
        self.right_px = right_px;
        self
    }

    /// Overrides the border color token.
    #[must_use]
    pub fn border_color(mut self, border_color: u32) -> Self {
        self.border_color = border_color;
        self
    }

    /// Appends an action button to the toast row.
    #[must_use]
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// Builds the toast banner element tree.
    #[must_use]
    pub fn build(self) -> gpui::Stateful<gpui::Div> {
        let id = self.id;
        let base = div()
            .id(id)
            .debug_selector(move || id.to_string())
            .role(gpui::Role::Status)
            .accessibility_id(id)
            .aria_label(self.message.clone())
            .occlude()
            .p_3()
            .rounded_md()
            .bg(rgb(BG_PANEL))
            .border_1()
            .border_color(rgb(self.border_color))
            .flex()
            .flex_wrap()
            .items_center()
            .gap_3()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation());

        let positioned = if self.placement == ToastPlacement::Inline {
            base.w_full().max_w_full().flex_shrink_0()
        } else {
            let effective = if self.focused_bounds.is_some()
                && let Some(vw) = self.max_width_px.map(|m| m + 32.0)
                && let Some(vh) = self.viewport_height_px
            {
                resolve_toast_placement(
                    RectF32 {
                        x: 0.0,
                        y: 0.0,
                        width: vw,
                        height: vh,
                    },
                    (self.max_width_px.unwrap_or(320.0).min(360.0), 56.0),
                    self.focused_bounds,
                )
            } else {
                self.placement
            };
            let el = base
                .absolute()
                .max_w_full()
                .when_some(self.max_width_px, |el, max_w| el.max_w(px(max_w)));
            match effective {
                ToastPlacement::BottomRight | ToastPlacement::Inline => {
                    el.bottom(px(self.bottom_px)).right(px(self.right_px))
                }
                ToastPlacement::TopRight => el.top(px(self.bottom_px)).right(px(self.right_px)),
                ToastPlacement::BottomLeft => el.bottom(px(self.bottom_px)).left(px(self.right_px)),
                ToastPlacement::TopLeft => el.top(px(self.bottom_px)).left(px(self.right_px)),
            }
        };

        positioned
            .child(
                div()
                    .min_w(px(0.0))
                    .flex_shrink(1.0)
                    .text_xs()
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(self.message),
            )
            .children(self.actions)
    }
}

impl IntoElement for ToastBanner {
    type Element = <gpui::Stateful<gpui::Div> as IntoElement>::Element;

    fn into_element(self) -> Self::Element {
        self.build().into_element()
    }
}

/// Non-interactive floating tooltip card positioned in viewport coordinates (root ADR 0178).
pub struct TooltipCard {
    left_px: f32,
    top_px: f32,
    max_width_px: f32,
    title: SharedString,
    description: Option<SharedString>,
}

impl TooltipCard {
    /// Creates a tooltip card anchored at `(left_px, top_px)`.
    #[must_use]
    pub fn new(
        left_px: f32,
        top_px: f32,
        max_width_px: f32,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            left_px,
            top_px,
            max_width_px,
            title: title.into(),
            description: None,
        }
    }

    /// Sets optional descriptive body text; empty strings are omitted.
    #[must_use]
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        let desc: SharedString = description.into();
        self.description = (!desc.is_empty()).then_some(desc);
        self
    }

    /// Builds the tooltip card element tree.
    #[must_use]
    pub fn build(self) -> gpui::Div {
        div()
            .absolute()
            .left(px(self.left_px))
            .top(px(self.top_px))
            .max_w(px(self.max_width_px))
            .px(px(8.0))
            .py(px(6.0))
            .rounded_md()
            .bg(rgb(BG_CARD))
            .border_1()
            .border_color(rgb(ACCENT_BLUE))
            .shadow_md()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .text_xs()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(TEXT_PRIMARY))
                    .child(self.title),
            )
            .when_some(self.description, |card, desc| {
                card.child(div().text_xs().text_color(rgb(TEXT_MUTED)).child(desc))
            })
    }
}

impl IntoElement for TooltipCard {
    type Element = gpui::Div;

    fn into_element(self) -> Self::Element {
        self.build()
    }
}

/// Positioned overflow popover menu backed by [`ContextMenuFrame`] (root ADR 0201).
pub struct OverflowMenuFrame {
    inner: ContextMenuFrame,
}

impl OverflowMenuFrame {
    /// Creates an overflow menu anchored at `(left_px, top_px)`.
    #[must_use]
    pub fn new(id: &'static str, left_px: f32, top_px: f32) -> Self {
        Self {
            inner: ContextMenuFrame::new(id, left_px, top_px)
                .min_width_px(210.0)
                .padding_px(6.0),
        }
    }

    /// Sets a fixed menu width in logical pixels.
    #[must_use]
    pub fn width_px(mut self, width_px: f32) -> Self {
        self.inner = self.inner.width_px(width_px);
        self
    }

    /// Sets a minimum menu width in logical pixels.
    #[must_use]
    pub fn min_width_px(mut self, min_width_px: f32) -> Self {
        self.inner = self.inner.min_width_px(min_width_px);
        self
    }

    /// Appends a menu item or separator.
    #[must_use]
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.inner = self.inner.child(child);
        self
    }

    /// Builds the overflow menu element tree.
    #[must_use]
    pub fn build(self) -> gpui::Stateful<gpui::Div> {
        self.inner.build()
    }
}

impl IntoElement for OverflowMenuFrame {
    type Element = <gpui::Stateful<gpui::Div> as IntoElement>::Element;

    fn into_element(self) -> Self::Element {
        self.build().into_element()
    }
}

/// Positioned categorized node palette popover backed by [`ContextMenuFrame`] (root ADR 0201).
pub struct AddNodePaletteMenuFrame {
    inner: ContextMenuFrame,
}

impl AddNodePaletteMenuFrame {
    /// Creates a node palette menu anchored at `(left_px, top_px)`.
    #[must_use]
    pub fn new(id: &'static str, left_px: f32, top_px: f32) -> Self {
        Self {
            inner: ContextMenuFrame::new(id, left_px, top_px)
                .width_px(240.0)
                .padding_px(8.0),
        }
    }

    /// Appends a category section header label.
    #[must_use]
    pub fn category_header(mut self, label: impl Into<SharedString>) -> Self {
        self.inner = self.inner.child(
            div()
                .px_1()
                .pt_1()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(TEXT_MUTED))
                .child(label.into()),
        );
        self
    }

    /// Appends a palette item element.
    #[must_use]
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.inner = self.inner.child(child);
        self
    }

    /// Builds the node palette menu element tree.
    #[must_use]
    pub fn build(self) -> gpui::Stateful<gpui::Div> {
        self.inner.build()
    }
}

impl IntoElement for AddNodePaletteMenuFrame {
    type Element = <gpui::Stateful<gpui::Div> as IntoElement>::Element;

    fn into_element(self) -> Self::Element {
        self.build().into_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::tokens::BORDER_SUBTLE;

    #[test]
    fn modal_frame_spec_preserves_fields() {
        let spec = ModalFrameSpec {
            backdrop_id: "sample-backdrop",
            card_id: "sample-card",
            width_px: 420.0,
            max_height_px: Some(360.0),
            border_color: BORDER_SUBTLE,
        };
        let frame = ModalFrame::new(spec);
        assert_eq!(frame.spec(), spec);
    }
}
