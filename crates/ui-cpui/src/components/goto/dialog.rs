//! CPUI port of `src/shell/overlays/GotoDialog.tsx` (issue #939) — empty-state slice.
//!
//! The story mount cannot seed bridge stores, so `buildGotoRows` yields
//! no rows and the dialog renders its empty chrome: the combobox
//! `CommandInput`, a `"No matches."` listbox body, and the footer kbd
//! hints (`↑`/`↓` Navigate, `Enter` Jump, `Esc` Close). Populated
//! workspace/tab/pane rows and the status-filter query path are a
//! recorded diff pending store fixtures (#940).
//!
//! Chrome mirrors `command.rs`'s `CommandDialogPopup`/`CommandFooter`
//! metrics; the interior is emitted directly because the `<p>` empty
//! hint carries its own `px-3 py-6 text-center text-xs` styling that
//! the generic node tree cannot express.

use cpui::accesskit::Role;
use cpui::{IconName, Place, Rect, Ui};
use serde_json::Value;

use crate::manifest::Node;
use crate::mount::MountCx;

use super::command;
use super::overlay::{hidden, surface, text};

const PLACEHOLDER: &str = "Go to workspace, tab or pane — status: blocked/working/idle/done";

/// `GotoDialog` — renders only when `open`; the empty-store body is the
/// `No matches.` hint. `onOpenChange` is interaction-only.
pub fn render(ui: &mut Ui<'_>, props: &Value, _children: &[Node], cx: &mut MountCx) {
    let open = props.get("open").and_then(Value::as_bool).unwrap_or(false);
    if !open {
        return;
    }
    let t = cx.tokens;
    ui.overlay(Place::Fill).children(|ui| {
        ui.stack().w_fill().h_fill().children(|ui| {
            let alpha = if cx.dark { 0.64 } else { 0.60 };
            ui.column().w_fill().h_fill().bg(t.background.alpha(alpha));
            ui.column()
                .w_fill()
                .h_fill()
                .items_center()
                .pt(90.0)
                .children(|ui| {
                    surface(ui, Role::Dialog, "Go to", false, false, |ui| {
                        ui.column()
                            .w(576.0)
                            .max_h(420.0)
                            .rounded(16.0)
                            .border(1.0, t.border)
                            .bg(t.popover)
                            .children(|ui| {
                                ui.stack().w_fill().children(|ui| {
                                    ui.column().w_fill().children(|ui| {
                                        let input_props =
                                            serde_json::json!({ "placeholder": PLACEHOLDER });
                                        command::render_input(ui, &input_props, &[], cx);
                                        list_body(ui, cx);
                                        footer(ui, cx);
                                    });
                                    hidden(ui, Role::TextInput, "");
                                });
                            });
                    });
                });
        });
    });
}

/// `CommandPanel > CommandList` empty state — `role="listbox"` column
/// (`p-2`) holding the `<p class="px-3 py-6 text-center text-xs
/// text-muted-foreground">No matches.</p>` hint. The Web listbox's
/// content-derived label is the hint text itself.
fn list_body(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let t = cx.tokens;
    surface(ui, Role::ListBox, "No matches.", true, false, |ui| {
        ui.column().w_fill().p(8.0).children(|ui| {
            ui.column()
                .w_fill()
                .px(12.0)
                .py(24.0)
                .items_center()
                .children(|ui| {
                    text(ui, "No matches.", 12.0, t.muted_foreground);
                });
        });
    });
}

/// `CommandFooter` — `border-t bg-foreground/[0.025] px-4 py-2.5`
/// row holding the three `KbdGroup` hints. No semantic nodes (kbd is
/// not in SEMANTIC_ROLES); emitted for geometry/pixel parity.
fn footer(ui: &mut Ui<'_>, cx: &mut MountCx) {
    let t = cx.tokens;
    ui.column().w_fill().children(|ui| {
        ui.column().w_fill().h(1.0).bg(t.border);
        ui.row()
            .w_fill()
            .bg(t.foreground.alpha(0.025))
            .px(16.0)
            .py(10.0)
            .gap(8.0)
            .items_center()
            .children(|ui| {
                kbd_group(ui, |ui| {
                    arrow_kbd(ui, cx, IconName::ArrowUp);
                    arrow_kbd(ui, cx, IconName::ArrowDown);
                    group_label(ui, cx, "Navigate");
                });
                kbd_group(ui, |ui| {
                    text_kbd(ui, cx, "Enter");
                    group_label(ui, cx, "Jump");
                });
                kbd_group(ui, |ui| {
                    text_kbd(ui, cx, "Esc");
                    group_label(ui, cx, "Close");
                });
            });
    });
}

/// `KbdGroup` — `inline-flex items-center gap-1`.
fn kbd_group(ui: &mut Ui<'_>, f: impl FnOnce(&mut Ui<'_>)) {
    ui.row().gap(4.0).items_center().children(f);
}

/// `<span>` hint label inside a `KbdGroup` — inherits `text-sm
/// text-muted-foreground` from the footer.
fn group_label(ui: &mut Ui<'_>, cx: &mut MountCx, s: &str) {
    text(ui, s, 14.0, cx.tokens.muted_foreground);
}

/// `<Kbd><ArrowUpIcon/></Kbd>` / `<Kbd>Enter</Kbd>` — `h-5 min-w-5
/// rounded bg-foreground/[0.07] px-1` chrome with 12px medium muted
/// content (lucide arrow at `size-3`, `currentColor`).
fn arrow_kbd(ui: &mut Ui<'_>, cx: &mut MountCx, icon: IconName) {
    let color = cx.tokens.muted_foreground;
    cx.assets_icon += 1;
    let index = cx.component_index;
    let suppressed = cx.drop_asset && cx.asset_drop_index == Some(index);
    ui.row()
        .h(20.0)
        .min_w(20.0)
        .px(4.0)
        .gap(4.0)
        .rounded(4.0)
        .items_center()
        .justify_center()
        .bg(cx.tokens.foreground.alpha(0.07))
        .children(|ui| {
            ui.canvas(12.0, 12.0).paint(move |p| {
                if suppressed {
                    return;
                }
                p.icon(icon, Rect::new(0.0, 0.0, 12.0, 12.0), color);
            });
        });
}

fn text_kbd(ui: &mut Ui<'_>, cx: &mut MountCx, s: &str) {
    let color = cx.tokens.muted_foreground;
    ui.row()
        .h(20.0)
        .min_w(20.0)
        .px(4.0)
        .gap(4.0)
        .rounded(4.0)
        .items_center()
        .justify_center()
        .bg(cx.tokens.foreground.alpha(0.07))
        .children(|ui| {
            drop(
                ui.text(s.to_string())
                    .text_size(12.0)
                    .text_color(color)
                    .font_medium(),
            );
        });
}
