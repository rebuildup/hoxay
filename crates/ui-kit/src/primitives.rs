//! GPUI design-system primitives (issue #322, contract `ui-shell@1`).
//!
//! Semantics ported from `src/components/ui/*`: variant/size roles,
//! disabled/pressed/hover/focus-visible states, label content. DOM
//! structure and Tailwind classes are intentionally not reproduced —
//! #238 asserts roles, visual review asserts fidelity.

use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    canvas, div, point, px, AnimationExt, AnyElement, App, ClickEvent, Div, ElementId,
    InteractiveElement, IntoElement, ParentElement, PathBuilder, PathStyle,
    prelude::FluentBuilder, Stateful, StatefulInteractiveElement, StrokeOptions, Styled, Window,
};
use lyon::tessellation::LineCap;

use crate::tokens::Palette;

/// Click handler signature shared by interactive primitives — same shape
/// as gpui's `on_click` listener payload.
pub type ClickHandler = Arc<dyn Fn(&ClickEvent, &mut Window, &mut App) + Send + Sync>;
/// Leading-glyph factory for `MenuItem::icon` (issue #863) — produces
/// a fresh `AnyElement` per render since elements are not `Clone`.
pub type IconFactory = Arc<dyn Fn() -> AnyElement + Send + Sync>;

/* -------------------------------- Button ------------------------------- */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonVariant {
    Default,
    Secondary,
    Outline,
    Ghost,
    GhostMuted,
    GhostDestructive,
    Destructive,
    DestructiveOutline,
    WarningOutline,
    Link,
    /// `surface-glass` is not yet ported — T3's own note degrades glass to
    /// the base style; we render the base secondary look until glass lands.
    Glass,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonSize {
    Default,
    Xs,
    Sm,
    Compact,
    Lg,
    Xl,
    Micro,
    Multiline,
    Icon,
    IconSm,
    IconXs,
    IconMicro,
    IconLg,
    IconXl,
}

impl ButtonSize {
    /// (height px, horizontal padding px, font size px, radius px)
    fn metrics(self) -> (f32, f32, f32, f32) {
        match self {
            Self::Default => (36.0, 11.0, 14.0, 8.0),
            Self::Xs => (28.0, 8.0, 12.0, 8.0),
            Self::Sm => (32.0, 10.0, 13.0, 8.0),
            Self::Compact => (28.0, 7.0, 12.0, 6.0),
            Self::Lg => (40.0, 14.0, 15.0, 8.0),
            Self::Xl => (44.0, 16.0, 16.0, 8.0),
            Self::Micro => (20.0, 6.0, 11.0, 4.0),
            Self::Multiline => (36.0, 11.0, 14.0, 8.0),
            Self::Icon => (36.0, 0.0, 14.0, 8.0),
            Self::IconSm => (32.0, 0.0, 13.0, 8.0),
            Self::IconXs => (28.0, 0.0, 12.0, 8.0),
            Self::IconMicro => (20.0, 0.0, 11.0, 4.0),
            Self::IconLg => (40.0, 0.0, 15.0, 8.0),
            Self::IconXl => (44.0, 0.0, 16.0, 8.0),
        }
    }

    fn is_icon(self) -> bool {
        matches!(
            self,
            Self::Icon | Self::IconSm | Self::IconXs | Self::IconMicro | Self::IconLg | Self::IconXl
        )
    }
}

#[derive(Clone)]
pub struct Button {
    pub id: ElementId,
    pub label: gpui::SharedString,
    pub variant: ButtonVariant,
    pub size: ButtonSize,
    pub disabled: bool,
    /// `data-pressed` equivalent — toggle/active state styling.
    pub pressed: bool,
    pub on_click: Option<ClickHandler>,
    /// Optional debug selector (`ui.button.<id>`) for conformance hit
    /// testing — mirrors `data-*` hooks in the DOM implementation.
    pub selector: Option<gpui::SharedString>,
    /// Optional leading glyph — same factory contract as
    /// [`MenuItem::icon`] so the host owns icon resolution/tinting.
    pub icon: Option<IconFactory>,
}

impl Button {
    pub fn new(id: impl Into<ElementId>, label: impl Into<gpui::SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            variant: ButtonVariant::Default,
            size: ButtonSize::Default,
            disabled: false,
            pressed: false,
            on_click: None,
            selector: None,
            icon: None,
        }
    }

    pub fn variant(mut self, v: ButtonVariant) -> Self {
        self.variant = v;
        self
    }
    pub fn size(mut self, s: ButtonSize) -> Self {
        self.size = s;
        self
    }
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }
    pub fn pressed(mut self, p: bool) -> Self {
        self.pressed = p;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + Send + Sync + 'static) -> Self {
        self.on_click = Some(Arc::new(f));
        self
    }
    pub fn selector(mut self, s: impl Into<gpui::SharedString>) -> Self {
        self.selector = Some(s.into());
        self
    }

    /// Leading icon element — rendered before the label with the
    /// button's existing `gap-2` rhythm. Icon-only buttons pass an
    /// empty label and own centering through the icon factory.
    pub fn icon(mut self, f: impl Fn() -> AnyElement + Send + Sync + 'static) -> Self {
        self.icon = Some(Arc::new(f));
        self
    }

    /// Background for the current state — the semantic variant table.
    fn bg(&self, p: &Palette, hovered: bool) -> Option<gpui::Hsla> {
        let v = self.variant;
        Some(match v {
            ButtonVariant::Default | ButtonVariant::Glass => {
                if hovered || self.pressed {
                    p.primary.opacity(0.9)
                } else {
                    p.primary
                }
            }
            ButtonVariant::Secondary => p.secondary,
            ButtonVariant::Outline => {
                if hovered || self.pressed {
                    p.accent.opacity(0.5)
                } else {
                    p.popover
                }
            }
            ButtonVariant::Ghost | ButtonVariant::GhostMuted => {
                if hovered || self.pressed {
                    p.accent
                } else {
                    gpui::transparent_black()
                }
            }
            ButtonVariant::GhostDestructive => {
                if hovered || self.pressed {
                    p.accent
                } else {
                    gpui::transparent_black()
                }
            }
            ButtonVariant::Destructive => {
                if hovered || self.pressed {
                    p.destructive.opacity(0.9)
                } else {
                    p.destructive
                }
            }
            ButtonVariant::DestructiveOutline => {
                if hovered || self.pressed {
                    p.destructive.opacity(0.04)
                } else {
                    p.popover
                }
            }
            ButtonVariant::WarningOutline => {
                if hovered || self.pressed {
                    p.warning.opacity(0.16)
                } else {
                    p.warning.opacity(0.08)
                }
            }
            ButtonVariant::Link => gpui::transparent_black(),
        })
    }

    fn fg(&self, p: &Palette) -> gpui::Hsla {
        match self.variant {
            ButtonVariant::Default | ButtonVariant::Destructive | ButtonVariant::Glass => {
                if matches!(self.variant, ButtonVariant::Default | ButtonVariant::Glass) {
                    p.primary_foreground
                } else {
                    gpui::white()
                }
            }
            ButtonVariant::Secondary => p.secondary_foreground,
            ButtonVariant::Outline | ButtonVariant::DestructiveOutline => p.foreground,
            ButtonVariant::Ghost | ButtonVariant::GhostMuted | ButtonVariant::GhostDestructive => {
                if matches!(self.variant, ButtonVariant::GhostMuted) || hovered_fg(self.variant) {
                    p.foreground
                } else {
                    p.muted_foreground
                }
            }
            ButtonVariant::WarningOutline => p.warning_foreground,
            ButtonVariant::Link => p.primary,
        }
    }

    fn border(&self, p: &Palette) -> Option<gpui::Hsla> {
        match self.variant {
            ButtonVariant::Outline | ButtonVariant::DestructiveOutline => Some(p.input),
            ButtonVariant::WarningOutline => Some(p.warning.opacity(0.32)),
            ButtonVariant::Glass => Some(p.border.opacity(0.6)),
            _ => None,
        }
    }
}

fn hovered_fg(v: ButtonVariant) -> bool {
    matches!(v, ButtonVariant::GhostDestructive)
}

impl Button {
    /// Render into a `div` element. `hovered`/`focused` are supplied by
    /// the caller's state tracking — GPUI hitbox state isn't readable
    /// outside the element tree, so interactive parents pass them in.
    pub fn render(
        &self,
        theme: &Palette,
        hovered: bool,
        focused: bool,
    ) -> Stateful<Div> {
        let (h, px_, fs, radius) = self.size.metrics();
        let mut el = div()
            .id(self.id.clone())
            .h(px(h))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.0))
            .rounded(px(radius))
            .text_size(px(fs))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(self.fg(theme))
            .when(!self.size.is_icon(), |el| el.px(px(px_)))
            .when(self.size.is_icon(), |el| el.w(px(h)))
            .when_some(self.icon.as_ref().cloned(), |el, icon| {
                el.child((icon)())
            })
            .when(!self.label.is_empty(), |el| el.child(self.label.clone()))
            .when_some(self.bg(theme, hovered), |el, bg| el.bg(bg))
            .when_some(self.border(theme), |el, b| {
                el.border_1().border_color(b)
            })
            .when(self.disabled, |el| el.opacity(0.64))
            .when(focused, |el| {
                el.border_2().border_color(theme.ring)
            })
            .when_some(self.selector.clone(), |el, sel| {
                el.debug_selector(move || sel.to_string())
            });
        if let Some(cb) = &self.on_click {
            let cb = cb.clone();
            let disabled = self.disabled;
            el = el.on_click(move |ev, window, cx| {
                if !disabled {
                    cb(ev, window, cx);
                }
            });
        }
        el
    }
}

/* -------------------------------- Badge -------------------------------- */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeVariant {
    Default,
    Secondary,
    Outline,
    Destructive,
    Error,
    Warning,
    Success,
    Info,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeSize {
    Default,
    Sm,
    Lg,
    Control,
}

impl BadgeSize {
    fn metrics(self) -> (f32, f32, f32) {
        match self {
            Self::Default => (22.0, 7.0, 12.0),
            Self::Sm => (20.0, 7.0, 10.0),
            Self::Lg => (26.0, 9.0, 14.0),
            Self::Control => (28.0, 7.0, 14.0),
        }
    }
}

pub struct Badge {
    pub id: ElementId,
    pub label: gpui::SharedString,
    pub variant: BadgeVariant,
    pub size: BadgeSize,
}

impl Badge {
    pub fn new(id: impl Into<ElementId>, label: impl Into<gpui::SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            variant: BadgeVariant::Default,
            size: BadgeSize::Default,
        }
    }

    pub fn variant(mut self, v: BadgeVariant) -> Self {
        self.variant = v;
        self
    }
    pub fn size(mut self, s: BadgeSize) -> Self {
        self.size = s;
        self
    }

    fn colors(&self, p: &Palette) -> (Option<gpui::Hsla>, gpui::Hsla) {
        match self.variant {
            BadgeVariant::Default => (Some(p.primary), p.primary_foreground),
            BadgeVariant::Secondary => (Some(p.secondary), p.secondary_foreground),
            BadgeVariant::Outline => (None, p.foreground),
            BadgeVariant::Destructive => (Some(p.destructive), gpui::white()),
            BadgeVariant::Error => (Some(p.destructive.opacity(0.08)), p.destructive_foreground),
            BadgeVariant::Warning => (Some(p.warning.opacity(0.08)), p.warning_foreground),
            BadgeVariant::Success => (Some(p.success.opacity(0.08)), p.success_foreground),
            BadgeVariant::Info => (Some(p.info.opacity(0.08)), p.info_foreground),
        }
    }

    pub fn render(&self, theme: &Palette) -> Stateful<Div> {
        let (h, px_, fs) = self.size.metrics();
        let (bg, fg) = self.colors(theme);
        let mut el = div()
            .id(self.id.clone())
            .h(px(h))
            .min_w(px(h))
            .px(px(px_))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .rounded(px(2.0))
            .text_size(px(fs))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(fg)
            .when(!self.label.is_empty(), |el| el.child(self.label.clone()));
        if let Some(bg) = bg {
            el = el.bg(bg);
        } else {
            el = el.border_1().border_color(theme.input);
        }
        el
    }
}

/* --------------------------------- Kbd --------------------------------- */

/// Keyboard-shortcut hint chip (`kbd.tsx`): muted surface, mono label.
pub struct Kbd {
    pub id: ElementId,
    pub label: gpui::SharedString,
}

impl Kbd {
    pub fn new(id: impl Into<ElementId>, label: impl Into<gpui::SharedString>) -> Self {
        Self { id: id.into(), label: label.into() }
    }

    pub fn render(&self, theme: &Palette) -> Stateful<Div> {
        div()
            .id(self.id.clone())
            .h(px(20.0))
            .min_w(px(20.0))
            .px(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .bg(theme.muted)
            .border_1()
            .border_color(theme.border)
            .text_size(px(11.0))
            .font_family("Menlo")
            .text_color(theme.muted_foreground)
            .child(self.label.clone())
    }
}

/* ------------------------------- Separator ----------------------------- */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeparatorOrientation {
    Horizontal,
    Vertical,
}

/// Hairline divider (`separator.tsx`): 1px in the border role.
pub struct Separator {
    pub id: ElementId,
    pub orientation: SeparatorOrientation,
}

impl Separator {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), orientation: SeparatorOrientation::Horizontal }
    }
    pub fn vertical(mut self) -> Self {
        self.orientation = SeparatorOrientation::Vertical;
        self
    }

    pub fn render(&self, theme: &Palette) -> Stateful<Div> {
        match self.orientation {
            SeparatorOrientation::Horizontal => div()
                .id(self.id.clone())
                .h(px(1.0))
                .w_full()
                .bg(theme.border),
            SeparatorOrientation::Vertical => div()
                .id(self.id.clone())
                .w(px(1.0))
                .h_full()
                .bg(theme.border),
        }
    }
}

/* ------------------------------- MenuItem ------------------------------ */

/// Context-/dropdown-menu row (`src/components/ui/overlays/menu.tsx` item
/// semantics): label, destructive role, disabled dimming, and a
/// keyboard-highlight (`selected`) state. The menu container,
/// positioning and item model stay with the host — this is the row
/// visual + activation contract (issue #748).
pub struct MenuItem {
    pub id: ElementId,
    pub label: gpui::SharedString,
    /// `variant="destructive"` — destructive text role.
    pub destructive: bool,
    pub disabled: bool,
    /// Arrow-key highlight — same accent fill a hovered row gets.
    pub selected: bool,
    pub on_click: Option<ClickHandler>,
    /// Optional leading glyph (issue #863) — a factory because
    /// `AnyElement` is not `Clone`; the host renders its own icon
    /// element (e.g. `herdr_ui::icons::svg_icon`) tinted to the row's
    /// text role.
    pub icon: Option<IconFactory>,
}

impl MenuItem {
    pub fn new(id: impl Into<ElementId>, label: impl Into<gpui::SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            destructive: false,
            disabled: false,
            selected: false,
            on_click: None,
            icon: None,
        }
    }

    /// Leading icon element — rendered before the label with the
    /// upstream `gap-2` row rhythm.
    pub fn icon(mut self, f: impl Fn() -> AnyElement + Send + Sync + 'static) -> Self {
        self.icon = Some(Arc::new(f));
        self
    }

    pub fn destructive(mut self, d: bool) -> Self {
        self.destructive = d;
        self
    }
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }
    pub fn selected(mut self, s: bool) -> Self {
        self.selected = s;
        self
    }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + Send + Sync + 'static) -> Self {
        self.on_click = Some(Arc::new(f));
        self
    }

    /// Menu row metrics mirror the palette row rhythm (mx 4 / h 30 /
    /// px 8 / radius 6 / 13px) so overlays share one row grammar.
    pub fn render(&self, theme: &Palette) -> Stateful<Div> {
        let fg = if self.destructive {
            theme.destructive
        } else {
            theme.foreground
        };
        // `hover` closures are 'static — copy the accent role out.
        let accent = theme.accent;
        let mut el = div()
            .id(self.id.clone())
            .mx(px(4.0))
            .h(px(30.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .rounded(px(6.0))
            .text_size(px(13.0))
            .text_color(fg)
            .cursor_pointer()
            .gap(px(8.0))
            .when_some(self.icon.as_ref().map(|f| f()), |el, icon| {
                el.child(icon)
            })
            .child(self.label.clone())
            .when(self.disabled, |el| el.opacity(0.5))
            .when(!self.disabled, |el| {
                el.hover(move |s| s.bg(accent))
            })
            .when(self.selected && !self.disabled, |el| el.bg(theme.accent));
        if let Some(cb) = &self.on_click {
            let cb = cb.clone();
            let disabled = self.disabled;
            el = el.on_click(move |ev, window, cx| {
                if !disabled {
                    cb(ev, window, cx);
                }
            });
        }
        el
    }
}

/* ----------------------------- MenuSurface ----------------------------- */

/// Context-/dropdown-menu popup container (`context-menu.tsx`
/// `ContextMenuContent`, issue #804): the floating panel chrome —
/// width floor, padding rhythm, rounded popover surface, border and
/// elevation. Positioning, focus tracking, dismissal and the item list
/// stay with the host; rows are `MenuItem`s (or `Separator`s) appended
/// as children.
pub struct MenuSurface {
    /// Base id — the panel element gets `{id}.panel` so hosts keep
    /// stable debug selectors (`contextmenu.panel`).
    pub id: gpui::SharedString,
}

impl MenuSurface {
    pub fn new(id: impl Into<gpui::SharedString>) -> Self {
        Self { id: id.into() }
    }

    /// Popup chrome only. The host layers position, occlusion, focus
    /// and key handling onto the returned element.
    pub fn render(&self, theme: &Palette) -> Stateful<Div> {
        let panel_id = format!("{}.panel", self.id);
        div()
            .id(gpui::SharedString::from(panel_id.clone()))
            .debug_selector(move || panel_id.clone())
            .min_w(px(200.0))
            .py(px(4.0))
            .flex()
            .flex_col()
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
    }
}

/* --------------------------------- Switch -------------------------------- */

/// Toggle switch (`switch.tsx` semantics, issue #804): rounded track
/// with a sliding thumb — primary track + light thumb when checked,
/// input track + muted thumb otherwise. `disabled` dims the control
/// and drops pointer/click handling. The TS `size="sm"`/`mixed` variants
/// have no GPUI consumer yet and are intentionally not ported.
pub struct Switch {
    pub id: ElementId,
    pub checked: bool,
    pub disabled: bool,
    pub on_click: Option<ClickHandler>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>, checked: bool) -> Self {
        Self {
            id: id.into(),
            checked,
            disabled: false,
            on_click: None,
        }
    }

    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }

    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + Send + Sync + 'static) -> Self {
        self.on_click = Some(Arc::new(f));
        self
    }

    /// Track 36×20 / thumb 16 — the metrics the settings rows already
    /// shipped (TS default is thumb-20 → 38×22; recorded drift, not yet
    /// re-verified against visual evidence).
    pub fn render(&self, theme: &Palette) -> Stateful<Div> {
        let mut el = div()
            .id(self.id.clone())
            .w(px(36.0))
            .h(px(20.0))
            .rounded_full()
            .flex()
            .items_center()
            .px(px(2.0))
            .bg(if self.checked {
                theme.primary
            } else {
                theme.input
            })
            .when(self.checked, |el| el.justify_end())
            .when(!self.disabled, |el| el.cursor_pointer())
            .when(self.disabled, |el| el.opacity(0.5))
            .child(
                div()
                    .w(px(16.0))
                    .h(px(16.0))
                    .rounded_full()
                    .bg(if self.checked {
                        theme.primary_foreground
                    } else {
                        theme.muted_foreground
                    }),
            );
        if let Some(cb) = &self.on_click {
            let cb = cb.clone();
            let disabled = self.disabled;
            el = el.on_click(move |ev, window, cx| {
                if !disabled {
                    cb(ev, window, cx);
                }
            });
        }
        el
    }
}

/* --------------------------------- Input -------------------------------- */

/// Single-line text field (`input.tsx` semantics): bordered control,
/// placeholder, disabled dimming, focus ring. Value/IME handling stays
/// with the caller — this is the visual + focus contract only.
pub struct Input {
    pub id: ElementId,
    pub value: gpui::SharedString,
    pub placeholder: gpui::SharedString,
    pub disabled: bool,
    pub focused: bool,
}

impl Input {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            value: "".into(),
            placeholder: "".into(),
            disabled: false,
            focused: false,
        }
    }
    pub fn value(mut self, v: impl Into<gpui::SharedString>) -> Self {
        self.value = v.into();
        self
    }
    pub fn placeholder(mut self, v: impl Into<gpui::SharedString>) -> Self {
        self.placeholder = v.into();
        self
    }
    pub fn disabled(mut self, d: bool) -> Self {
        self.disabled = d;
        self
    }
    pub fn focused(mut self, f: bool) -> Self {
        self.focused = f;
        self
    }

    pub fn render(&self, theme: &Palette) -> Stateful<Div> {
        let mut el = div()
            .id(self.id.clone())
            .h(px(36.0))
            .w_full()
            .px(px(11.0))
            .flex()
            .items_center()
            .rounded(px(8.0))
            .border_1()
            .border_color(if self.focused { theme.ring } else { theme.input })
            .bg(theme.popover)
            .text_size(px(14.0))
            .text_color(theme.foreground);
        if self.disabled {
            el = el.opacity(0.64);
        }
        if self.value.is_empty() {
            el.child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(self.placeholder.clone()),
            )
        } else {
            el.child(self.value.clone())
        }
    }
}

/* -------------------------------- Skeleton ----------------------------- */

/// Placeholder block while content loads (`skeleton.tsx` semantics):
/// `bg-muted-foreground/15` fill, `block`/`card`/`pill` corner shapes,
/// 2.4s opacity pulse. Sizing is caller-owned via `w`/`h`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkeletonShape {
    Block,
    Card,
    Pill,
}

pub struct Skeleton {
    pub id: ElementId,
    pub shape: SkeletonShape,
    pub width: f32,
    pub height: f32,
    /// When set, width is a fraction of the parent instead of `width`
    /// px — the `w-3/5`-style flexible bars in `SurfaceLoadingRows`.
    pub frac_width: Option<f32>,
    pub animate: bool,
}

impl Skeleton {
    pub fn new(id: impl Into<ElementId>, width: f32, height: f32) -> Self {
        Self {
            id: id.into(),
            shape: SkeletonShape::Block,
            width,
            height,
            frac_width: None,
            animate: true,
        }
    }
    pub fn shape(mut self, s: SkeletonShape) -> Self {
        self.shape = s;
        self
    }
    pub fn frac_width(mut self, f: f32) -> Self {
        self.frac_width = Some(f);
        self
    }
    pub fn animate(mut self, a: bool) -> Self {
        self.animate = a;
        self
    }

    fn radius(&self) -> f32 {
        match self.shape {
            SkeletonShape::Block => 2.0,   // rounded-sm = radius - 4px
            SkeletonShape::Card => 6.0,    // rounded-lg = radius
            SkeletonShape::Pill => self.height / 2.0,
        }
    }

    /// `animate && !prefers-reduced-motion` — the gate both animated
    /// primitives share (issue #807).
    fn animating(&self) -> bool {
        self.animate && !crate::metrics::reduced_motion()
    }

    pub fn render(&self, theme: &Palette) -> AnyElement {
        let mut fill = theme.muted_foreground;
        fill.a *= 0.15;
        let el = div().id(self.id.clone());
        let el = match self.frac_width {
            Some(f) => el.w(gpui::relative(f)),
            None => el.w(px(self.width)),
        };
        let el = el
            .h(px(self.height))
            .rounded(px(self.radius()))
            .bg(fill);
        if self.animating() {
            el.with_animation(
                (self.id.clone(), "pulse"),
                gpui::Animation::new(std::time::Duration::from_millis(2400))
                    .repeat()
                    .with_easing(crate::metrics::motion().ease_standard.easing()),
                |el, delta| {
                    el.opacity(0.55 + 0.45 * (delta * std::f32::consts::TAU).sin().abs())
                },
            )
            .into_any_element()
        } else {
            el.into_any_element()
        }
    }
}

/* --------------------------------- Spinner ------------------------------ */

/// Loading spinner (`spinner.tsx` semantics): `LoaderCircle`-style arc,
/// sizes xs–lg (12/14/16/20px), `current`/`muted` tone. Rotation is a
/// 1s linear repeat — the CSS `animate-spin` period.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpinnerSize {
    Xs,
    Sm,
    Md,
    Lg,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpinnerTone {
    Current,
    Muted,
}

pub struct Spinner {
    pub id: ElementId,
    pub size: SpinnerSize,
    pub tone: SpinnerTone,
    pub animate: bool,
}

impl Spinner {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: SpinnerSize::Md,
            tone: SpinnerTone::Current,
            animate: true,
        }
    }
    pub fn size(mut self, s: SpinnerSize) -> Self {
        self.size = s;
        self
    }
    pub fn tone(mut self, t: SpinnerTone) -> Self {
        self.tone = t;
        self
    }
    pub fn animate(mut self, a: bool) -> Self {
        self.animate = a;
        self
    }

    /// Same `animate && !prefers-reduced-motion` gate as `Skeleton`.
    fn animating(&self) -> bool {
        self.animate && !crate::metrics::reduced_motion()
    }

    fn px_size(&self) -> f32 {
        match self.size {
            SpinnerSize::Xs => 12.0,
            SpinnerSize::Sm => 14.0,
            SpinnerSize::Md => 16.0,
            SpinnerSize::Lg => 20.0,
        }
    }

    pub fn render(&self, theme: &Palette) -> AnyElement {
        let size = self.px_size();
        let color = match self.tone {
            SpinnerTone::Current => theme.foreground,
            SpinnerTone::Muted => theme.muted_foreground,
        };
        // LoaderCircle glyph: ~270° arc with round caps on a ring, rotating
        // clockwise once per second. GPUI `Div` has no per-side border
        // colors or element rotation, so the arc is painted each frame by
        // a canvas; the animation delta reaches the paint callback through
        // a shared cell written by the animator during request_layout.
        let delta = Rc::new(Cell::new(0.0f32));
        let paint_delta = delta.clone();
        let arc = canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let side = f32::from(bounds.size.width.min(bounds.size.height));
                let stroke = (side / 12.0).max(1.0);
                let radius = (side - stroke) / 2.0;
                if radius <= 0.0 {
                    return;
                }
                let cx = f32::from(bounds.origin.x) + f32::from(bounds.size.width) / 2.0;
                let cy = f32::from(bounds.origin.y) + f32::from(bounds.size.height) / 2.0;
                let theta = paint_delta.get() * std::f32::consts::TAU;
                let sweep = std::f32::consts::TAU * 0.75;
                let (sin_t, cos_t) = theta.sin_cos();
                let (sin_e, cos_e) = (theta + sweep).sin_cos();
                let mut path = PathBuilder::fill().with_style(PathStyle::Stroke(
                    StrokeOptions::default()
                        .with_line_width(stroke)
                        .with_line_cap(LineCap::Round),
                ));
                path.move_to(point(px(cx + radius * cos_t), px(cy + radius * sin_t)));
                path.arc_to(
                    point(px(radius), px(radius)),
                    px(0.0),
                    true,
                    true,
                    point(px(cx + radius * cos_e), px(cy + radius * sin_e)),
                );
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            },
        )
        .size_full();
        let el = div().id(self.id.clone()).size(px(size)).child(arc);
        if self.animating() {
            el.with_animation(
                (self.id.clone(), "spin"),
                gpui::Animation::new(std::time::Duration::from_millis(1000)).repeat(),
                move |el, d| {
                    delta.set(d);
                    el
                },
            )
            .into_any_element()
        } else {
            el.into_any_element()
        }
    }
}

/* --------------------------------- Alert ------------------------------- */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertVariant {
    Default,
    Sidebar,
    Error,
    Info,
    Success,
    Warning,
}

/// `controlAlignment` — center the icon/action against the block or
/// align them to the first text line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertAlign {
    Center,
    FirstLine,
}

/// Inline status banner (`alert.tsx`): rounded border box with an
/// optional leading icon, medium title, muted description and a
/// trailing action slot. `surface: glass` is not ported (T3 degrades
/// it to the default surface as well).
pub struct Alert {
    pub id: ElementId,
    pub variant: AlertVariant,
    pub align: AlertAlign,
    pub icon: Option<AnyElement>,
    pub title: Option<gpui::SharedString>,
    pub description: Option<gpui::SharedString>,
    pub action: Option<AnyElement>,
}

impl Alert {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            variant: AlertVariant::Default,
            align: AlertAlign::Center,
            icon: None,
            title: None,
            description: None,
            action: None,
        }
    }
    pub fn variant(mut self, v: AlertVariant) -> Self {
        self.variant = v;
        self
    }
    pub fn align(mut self, a: AlertAlign) -> Self {
        self.align = a;
        self
    }
    pub fn icon(mut self, el: impl IntoElement) -> Self {
        self.icon = Some(el.into_any_element());
        self
    }
    pub fn title(mut self, t: impl Into<gpui::SharedString>) -> Self {
        self.title = Some(t.into());
        self
    }
    pub fn description(mut self, d: impl Into<gpui::SharedString>) -> Self {
        self.description = Some(d.into());
        self
    }
    pub fn action(mut self, el: impl IntoElement) -> Self {
        self.action = Some(el.into_any_element());
        self
    }

    /// (border, background, text, description, icon) — mirrors
    /// `alertVariants` + the per-variant svg/description color rules.
    fn colors(&self, p: &Palette) -> (gpui::Hsla, Option<gpui::Hsla>, gpui::Hsla, gpui::Hsla, gpui::Hsla) {
        match self.variant {
            AlertVariant::Default => (
                p.border,
                if p.is_dark { Some(p.input.opacity(0.32)) } else { None },
                p.card_foreground,
                p.muted_foreground,
                p.muted_foreground,
            ),
            AlertVariant::Sidebar => (
                p.sidebar_border,
                Some(p.sidebar_control_surface),
                p.sidebar_foreground,
                p.sidebar_muted_foreground,
                p.sidebar_muted_foreground,
            ),
            AlertVariant::Error => (
                p.error.opacity(0.32),
                Some(p.error_surface),
                p.error_foreground,
                p.error_foreground.opacity(0.8),
                p.error,
            ),
            AlertVariant::Info => (
                p.info.opacity(0.32),
                Some(p.info.opacity(0.04)),
                p.card_foreground,
                p.muted_foreground,
                p.info,
            ),
            AlertVariant::Success => (
                p.success.opacity(0.32),
                Some(p.success.opacity(0.04)),
                p.card_foreground,
                p.muted_foreground,
                p.success,
            ),
            AlertVariant::Warning => (
                p.warning.opacity(0.32),
                Some(p.warning_surface),
                p.warning_foreground,
                p.warning_foreground.opacity(0.8),
                p.warning,
            ),
        }
    }

    pub fn render(self, p: &Palette) -> AnyElement {
        let Self {
            id,
            variant,
            align,
            icon,
            title,
            description,
            action,
        } = self;
        let (border, bg, text, desc, icon_color) = Self {
            id: id.clone(),
            variant,
            align,
            icon: None,
            title: None,
            description: None,
            action: None,
        }
        .colors(p);
        let sidebar = variant == AlertVariant::Sidebar;
        let mut el = div()
            .id(id)
            .flex()
            .flex_col()
            .border_1()
            .border_color(border)
            .when(sidebar, |el| {
                el.rounded(px(8.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(11.0))
                    .line_height(gpui::relative(16.0 / 11.0))
            })
            .when(!sidebar, |el| {
                el.rounded(px(12.0)).px(px(14.0)).py(px(12.0)).text_size(px(14.0))
            })
            .text_color(text);
        if let Some(bg) = bg {
            el = el.bg(bg);
        }
        let mut row = div().flex().gap(px(8.0));
        row = match align {
            AlertAlign::Center => row.items_center(),
            AlertAlign::FirstLine => row.items_start(),
        };
        if let Some(icon) = icon {
            row = row.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .w(px(16.0))
                    .when(align == AlertAlign::Center, |el| el.h(px(16.0)))
                    .text_color(icon_color)
                    .child(icon),
            );
        }
        let mut content = div()
            .flex()
            .flex_1()
            .min_w(px(0.0))
            .flex_col()
            .gap(px(2.0));
        if let Some(title) = title {
            content = content.child(
                div().font_weight(gpui::FontWeight::MEDIUM).child(title),
            );
        }
        if let Some(description) = description {
            content = content.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .text_color(desc)
                    .child(description),
            );
        }
        row = row.child(content);
        if let Some(action) = action {
            row = row.child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .child(action),
            );
        }
        el.child(row).into_any_element()
    }
}

/* ---------------------------------- Empty ------------------------------ */

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptySize {
    Compact,
    Default,
    Hero,
}

/// Centered empty-state block (`empty.tsx`): optional media (icon in a
/// bordered card box or free-form), semibold title, muted description
/// and a content slot for actions. The `icon` media variant's
/// decorative rotated underlay copies are not reproducible — GPUI has
/// no element rotation — so only the front tile is rendered.
pub struct Empty {
    pub id: ElementId,
    pub size: EmptySize,
    pub media: Option<AnyElement>,
    /// `EmptyMedia variant="icon"` — wrap media in the 36px bordered
    /// card tile.
    pub media_icon: bool,
    pub title: Option<gpui::SharedString>,
    pub description: Option<gpui::SharedString>,
    pub content: Vec<AnyElement>,
}

impl Empty {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: EmptySize::Default,
            media: None,
            media_icon: false,
            title: None,
            description: None,
            content: Vec::new(),
        }
    }
    pub fn size(mut self, s: EmptySize) -> Self {
        self.size = s;
        self
    }
    pub fn media(mut self, el: impl IntoElement) -> Self {
        self.media = Some(el.into_any_element());
        self
    }
    pub fn media_icon(mut self, v: bool) -> Self {
        self.media_icon = v;
        self
    }
    pub fn title(mut self, t: impl Into<gpui::SharedString>) -> Self {
        self.title = Some(t.into());
        self
    }
    pub fn description(mut self, d: impl Into<gpui::SharedString>) -> Self {
        self.description = Some(d.into());
        self
    }
    pub fn content(mut self, el: impl IntoElement) -> Self {
        self.content.push(el.into_any_element());
        self
    }

    pub fn render(self, p: &Palette) -> AnyElement {
        let Self {
            id,
            size,
            media,
            media_icon,
            title,
            description,
            content,
        } = self;
        let compact = size == EmptySize::Compact;
        let hero = size == EmptySize::Hero;
        // `emptySizeClassName`: compact min-h-64 gap-4 p-6, default/hero
        // gap-6 p-6 md:p-12 — the md: step is approximated by p-10.
        let mut el = div()
            .id(id)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .text_center()
            .gap(px(if compact { 16.0 } else { 24.0 }))
            .p(if compact { px(24.0) } else { px(40.0) })
            .when(compact, |el| el.min_h(px(256.0)));
        if let Some(media) = media {
            let tile = if media_icon {
                div()
                    .size(px(36.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.card)
                    .shadow_sm()
                    .child(media)
            } else {
                div().child(media)
            };
            el = el.child(div().mb(px(24.0)).child(tile));
        }
        // EmptyHeader — max-w-sm column, centered.
        let mut header = div()
            .flex()
            .flex_col()
            .items_center()
            .text_center()
            .max_w(px(384.0));
        if let Some(title) = title {
            header = header.child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_size(px(if compact {
                        17.0
                    } else if hero {
                        30.0
                    } else {
                        20.0
                    }))
                    .text_color(p.foreground)
                    .child(title),
            );
        }
        if let Some(description) = description {
            header = header.child(
                div()
                    .mt(px(4.0))
                    .text_size(px(if compact { 13.0 } else { 14.0 }))
                    .text_color(p.muted_foreground)
                    .child(description),
            );
        }
        el = el.child(header);
        if !content.is_empty() {
            let mut slot = div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(16.0))
                .w_full()
                .max_w(px(384.0))
                .text_size(px(14.0));
            for child in content {
                slot = slot.child(child);
            }
            el = el.child(slot);
        }
        el.into_any_element()
    }
}

/* ------------------------------ DialogFrame ----------------------------- */

/// `{base}.{suffix}` element-id/debug-selector derivation shared by
/// `DialogFrame` sections (`dialog.<kind>.panel` etc.).
fn dialog_section_id(base: &str, suffix: &str) -> String {
    format!("{base}.{suffix}")
}

/// Modal dialog panel chrome (`dialog.tsx` popup + the app_view frame
/// port, issue #804): rounded popover panel with a semibold title row,
/// optional muted description, a padded body slot and a bordered footer
/// action row. The scrim/overlay, focus tracking and key routing stay
/// with the host — this is the panel structure only.
pub struct DialogFrame {
    /// Base id (e.g. `dialog.<kind>`) — the panel and its sections
    /// derive `{id}.panel|.title|.description|.body|.footer` element
    /// ids and debug selectors.
    pub id: gpui::SharedString,
    pub title: gpui::SharedString,
    pub description: Option<gpui::SharedString>,
    pub width: f32,
}

impl DialogFrame {
    pub fn new(id: impl Into<gpui::SharedString>, title: impl Into<gpui::SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            description: None,
            width: 420.0,
        }
    }

    pub fn description(mut self, d: Option<impl Into<gpui::SharedString>>) -> Self {
        self.description = d.map(Into::into);
        self
    }

    pub fn width(mut self, w: f32) -> Self {
        self.width = w;
        self
    }

    /// Builds the panel. `body`/`footer` are the caller's content
    /// slots; section chrome (padding, gaps, footer border) is owned
    /// here.
    pub fn render(
        self,
        theme: &Palette,
        body: impl IntoElement,
        footer: impl IntoElement,
    ) -> Stateful<Div> {
        let id = self.id;
        let section_id = |suffix: &str| {
            let s = dialog_section_id(&id, suffix);
            (gpui::SharedString::from(s.clone()), s)
        };
        let (panel_id, panel_sel) = section_id("panel");
        let (title_id, title_sel) = section_id("title");
        let (desc_id, desc_sel) = section_id("description");
        let (body_id, body_sel) = section_id("body");
        let (footer_id, footer_sel) = section_id("footer");

        let mut header = div()
            .px(px(20.0))
            .pt(px(20.0))
            .pb(px(8.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .id(title_id)
                    .debug_selector(move || title_sel.clone())
                    .text_size(px(15.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(self.title),
            );
        if let Some(description) = self.description {
            header = header.child(
                div()
                    .id(desc_id)
                    .debug_selector(move || desc_sel.clone())
                    .text_size(px(13.0))
                    .text_color(theme.muted_foreground)
                    .child(description),
            );
        }

        div()
            .id(panel_id)
            .debug_selector(move || panel_sel.clone())
            .w(px(self.width))
            .flex()
            .flex_col()
            .rounded(px(10.0))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .child(header)
            .child(
                div()
                    .id(body_id)
                    .debug_selector(move || body_sel.clone())
                    .px(px(20.0))
                    .pb(px(12.0))
                    .child(body),
            )
            .child(
                div()
                    .id(footer_id)
                    .debug_selector(move || footer_sel.clone())
                    .h(px(52.0))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .px(px(20.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(footer),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens;

    #[test]
    fn skeleton_shape_radii_match_tailwind_radii() {
        // rounded-sm = radius-4px → 2px at the 6px radius scale;
        // rounded-lg = radius → 6px (skeleton.tsx shape contract).
        assert_eq!(Skeleton::new("t", 10.0, 10.0).radius(), 2.0);
        let s = Skeleton::new("t", 10.0, 10.0);
        assert_eq!(s.shape(SkeletonShape::Card).radius(), 6.0);
        assert_eq!(Skeleton::new("t", 10.0, 10.0).shape(SkeletonShape::Pill).radius(), 5.0);
        assert_eq!(Skeleton::new("t", 0.0, 8.0).shape(SkeletonShape::Pill).radius(), 4.0);
    }

    #[test]
    fn spinner_sizes_match_spinner_tsx() {
        // size-3/3.5/4/5 → 12/14/16/20px.
        assert_eq!(Spinner::new("t").px_size(), 16.0);
        assert_eq!(Spinner::new("t").size(SpinnerSize::Xs).px_size(), 12.0);
        assert_eq!(Spinner::new("t").size(SpinnerSize::Sm).px_size(), 14.0);
        assert_eq!(Spinner::new("t").size(SpinnerSize::Lg).px_size(), 20.0);
    }

    /// #807 acceptance leg: `prefers-reduced-motion` must stop the
    /// animated primitives outright — same gate the CSS `motion-safe:`
    /// variants apply upstream.
    #[test]
    fn reduced_motion_gate_stops_animated_primitives() {
        crate::metrics::set_reduced_motion(false);
        assert!(Skeleton::new("t", 10.0, 10.0).animating());
        assert!(Spinner::new("t").animating());
        assert!(!Skeleton::new("t", 10.0, 10.0).animate(false).animating());
        assert!(!Spinner::new("t").animate(false).animating());
        crate::metrics::set_reduced_motion(true);
        assert!(!Skeleton::new("t", 10.0, 10.0).animating());
        assert!(!Spinner::new("t").animating());
        crate::metrics::set_reduced_motion(false);
    }

    #[test]
    fn dialog_frame_section_ids_derive_from_base() {
        assert_eq!(
            dialog_section_id("dialog.rename", "panel"),
            "dialog.rename.panel"
        );
        assert_eq!(
            dialog_section_id("dialog.rename", "footer"),
            "dialog.rename.footer"
        );
        assert_eq!(MenuSurface::new("contextmenu").id.as_ref(), "contextmenu");
    }

    #[test]
    fn alert_variant_colors_resolve_expected_roles() {
        let p = tokens::light();
        let err = Alert::new("t")
            .variant(AlertVariant::Error)
            .colors(&p);
        assert!((err.0.a - p.error.a * 0.32).abs() < 1e-6);
        assert_eq!(err.1, Some(p.error_surface));
        assert_eq!(err.2, p.error_foreground);
        assert!((err.3.a - p.error_foreground.a * 0.8).abs() < 1e-6);
        assert_eq!(err.4, p.error);

        let warn = Alert::new("t")
            .variant(AlertVariant::Warning)
            .colors(&p);
        assert!((warn.0.a - p.warning.a * 0.32).abs() < 1e-6);
        assert_eq!(warn.1, Some(p.warning_surface));
        assert_eq!(warn.4, p.warning);

        let info = Alert::new("t")
            .variant(AlertVariant::Info)
            .colors(&p);
        assert!((info.0.a - p.info.a * 0.32).abs() < 1e-6);
        // bg-info/4 — 4% alpha info wash.
        assert_eq!(info.1.map(|c| c.h), Some(p.info.h));
        assert!((info.1.unwrap().a - 0.04).abs() < 1e-6);
    }

    #[test]
    fn alert_default_surface_is_scheme_conditional() {
        // bg-transparent in light, bg-input/32 only under @variant dark.
        let light = Alert::new("t").colors(&tokens::light());
        assert_eq!(light.1, None);
        let dark = Alert::new("t").colors(&tokens::dark());
        let bg = dark.1.expect("dark default alert has input wash");
        // bg-input/32 — the /32 modifier multiplies --input's own alpha.
        let dp = tokens::dark();
        assert!((bg.a - dp.input.a * 0.32).abs() < 1e-6);
        assert_eq!(bg.h, dp.input.h);
    }

    #[test]
    fn alert_sidebar_uses_sidebar_scoped_roles() {
        let p = tokens::dark();
        let c = Alert::new("t")
            .variant(AlertVariant::Sidebar)
            .colors(&p);
        assert_eq!(c.0, p.sidebar_border);
        assert_eq!(c.1, Some(p.sidebar_control_surface));
        assert_eq!(c.2, p.sidebar_foreground);
        assert_eq!(c.3, p.sidebar_muted_foreground);
    }
}

/* ----------------------------- MiddleTruncate -------------------------- */

const DEFAULT_TAIL: usize = 10;
const MAX_SEGMENT_TAIL: usize = 16;
const MIN_WORD_TAIL: usize = 4;

fn is_word_break(c: char) -> bool {
    matches!(c, '-' | '_' | '.' | '/')
}

/// `splitForMiddleTruncate` — decides the head/tail cut for
/// `middle-truncate.tsx`. Returns `None` when the value fits or the
/// tail would swallow it. `tail` counts raw characters; when omitted,
/// a trailing `/segment` (≤16 chars) becomes the tail, else 10 chars
/// snapped to a word boundary when possible.
pub fn split_for_middle_truncate(value: &str, tail: Option<usize>) -> Option<(String, String)> {
    let chars: Vec<char> = value.chars().collect();
    let mut keep = tail.unwrap_or(DEFAULT_TAIL);
    if tail.is_none() {
        if let Some(slash) = chars.iter().rposition(|&c| c == '/') {
            if slash > 0 && slash + 1 < chars.len() {
                let segment = chars.len() - slash - 1;
                keep = if segment <= MAX_SEGMENT_TAIL {
                    segment
                } else {
                    DEFAULT_TAIL
                };
            }
        }
    }
    if keep == 0 || chars.len() <= keep + 4 {
        return None;
    }
    let mut cut = chars.len() - keep;
    if tail.is_none() && !is_word_break(chars[cut - 1]) {
        let starts_word = |index: usize| index > 0 && is_word_break(chars[index - 1]);
        let mut snapped: Option<usize> = None;
        let mut index = cut + 1;
        while index <= chars.len().saturating_sub(MIN_WORD_TAIL) {
            if starts_word(index) {
                snapped = Some(index);
                break;
            }
            index += 1;
        }
        let mut index = cut as isize - 1;
        while snapped.is_none()
            && index >= 0
            && (chars.len() - index as usize) <= MAX_SEGMENT_TAIL
            && index as usize > 4
        {
            if starts_word(index as usize) {
                snapped = Some(index as usize);
            }
            index -= 1;
        }
        if let Some(s) = snapped {
            if s > 0 {
                cut = s;
            }
        }
    }
    Some((
        chars[..cut].iter().collect(),
        chars[cut..].iter().collect(),
    ))
}

/// Middle-truncating label (`middle-truncate.tsx`): keeps the tail
/// visible and lets the head absorb the ellipsis. The TS fit pass
/// (scrollWidth measurement + clip slack) has no GPUI analog; the
/// flex+ellipsis composition is the same contract — head truncates,
/// tail never does.
pub struct MiddleTruncate {
    pub id: ElementId,
    pub value: gpui::SharedString,
    pub tail: Option<usize>,
}

impl MiddleTruncate {
    pub fn new(id: impl Into<ElementId>, value: impl Into<gpui::SharedString>) -> Self {
        Self {
            id: id.into(),
            value: value.into(),
            tail: None,
        }
    }
    pub fn tail(mut self, t: usize) -> Self {
        self.tail = Some(t);
        self
    }

    pub fn render(&self) -> Stateful<Div> {
        let el = div()
            .id(self.id.clone())
            .flex()
            .overflow_hidden()
            .whitespace_nowrap()
            .min_w(px(0.0));
        match split_for_middle_truncate(&self.value, self.tail) {
            Some((head, tail)) => el
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(head),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .child(tail),
                ),
            None => el.child(
                div()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .child(self.value.clone()),
            ),
        }
    }
}

#[cfg(test)]
mod middle_truncate_tests {
    use super::split_for_middle_truncate;

    #[test]
    fn short_value_does_not_split() {
        assert_eq!(split_for_middle_truncate("short", None), None);
        assert_eq!(split_for_middle_truncate("a/b", Some(2)), None);
    }

    #[test]
    fn explicit_tail_keeps_exact_count() {
        let (head, tail) = split_for_middle_truncate("/very/long/path/file.rs", Some(4)).unwrap();
        assert_eq!(tail, "e.rs");
        assert_eq!(head.len() + tail.len(), "/very/long/path/file.rs".chars().count());
    }

    #[test]
    fn automatic_tail_prefers_path_segment() {
        let (head, tail) =
            split_for_middle_truncate("/Users/rebui/work/hoxay-804/crates/ui-kit", None).unwrap();
        assert_eq!(tail, "ui-kit");
        assert!(head.ends_with('/'));
    }

    #[test]
    fn automatic_tail_snaps_to_word_boundary() {
        let value = "a-very-long-machine-name-without-path";
        let (head, tail) = split_for_middle_truncate(value, None).unwrap();
        assert!(head.len() + tail.len() == value.chars().count());
        assert!(tail.len() <= 16);
        // Tail should start right after a word break or be the default 10.
        let boundary = value.chars().count() - tail.chars().count();
        let prev = value.chars().nth(boundary - 1).unwrap();
        assert!(matches!(prev, '-' | '_' | '.' | '/') || tail.chars().count() == 10);
    }

    #[test]
    fn unicode_values_do_not_panic() {
        let value = "プロジェクト/とても長いファイル名テスト用.rs";
        let result = split_for_middle_truncate(value, None);
        if let Some((head, tail)) = result {
            assert_eq!(
                head.chars().count() + tail.chars().count(),
                value.chars().count()
            );
        }
    }
}
