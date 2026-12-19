//! Manifest node tree → CPUI element tree (issue #913).
//!
//! Mirrors `renderNode` in `src/story-runner_main.tsx`: `{"text"}` →
//! text leaf, `{"layout"}` → row/column container, `{"component"}` → the
//! ported CPUI component registered in [`crate::components`]. Product
//! components are never duplicated for stories — the registry maps the
//! same `path#Export` refs the Web runner resolves to real `src/`
//! components.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use cpui::{accesskit::Role, Ui};
use serde_json::Value;

use crate::components;
use crate::manifest::Node;
use crate::tokens::{gap_px, Tokens};

/// `TabStrip` drag state — see [`MountCx::tab_drag`].
#[derive(Debug, Clone)]
pub struct TabDragState {
    /// Dragged tab id (`tab.move` payload on commit).
    pub id: String,
    /// Pointer x at press — the 4px activation threshold anchor.
    pub start_x: f32,
    /// The drag passed its threshold; click-focus is suppressed.
    pub active: bool,
    /// Live canonical insert index (pre-removal, `tabs.len()` appends).
    pub drop: Option<usize>,
}

#[derive(Clone)]
pub(crate) struct TabMenu {
    pub machine: String,
    pub tab: String,
    pub place: cpui::Place,
    pub trigger: cpui::Response,
}

/// `⋯` pane-actions dropdown slot — see [`MountCx::pane_menu`].
/// `closing` marks a dismiss in flight (issue #1586): the menu keeps
/// rendering at `ui.fade(.., false)` until the eased value settles
/// at 0, then the slot clears — the Web leg's `data-ending-style`
/// exit transition.
#[derive(Clone, Copy)]
pub struct PaneMenuAnchor {
    pub rect: cpui::Rect,
    pub closing: bool,
}

/// Per-run mount state shared through the recursive render.
pub struct MountCx {
    pub tokens: Tokens,
    pub dark: bool,
    /// First declared `role` expectation used by `--inject-fault
    /// drop-first-role-node` (self-proof, mirrors the Web runner).
    pub drop: Option<crate::manifest::RoleExpect>,
    /// Component-node index dropped by the fault, and the running
    /// counter reset at each `render_case` (one App::ui pass).
    pub drop_index: Option<usize>,
    pub node_counter: usize,
    /// Interaction events recorded by components (e.g. `click:Default`).
    pub events: Vec<String>,
    /// `--inject-fault drop-first-asset`: suppress the glyph of the
    /// first icon-bearing component (Asset axis self-proof).
    pub drop_asset: bool,
    /// Component-node index whose glyph is suppressed (stable across
    /// frame passes, like `drop_index`).
    pub asset_drop_index: Option<usize>,
    /// Index of the component node currently rendering (set by the
    /// mount before each `def.render` call).
    pub component_index: usize,
    /// Icon/glyph elements painted this pass (Asset axis observation).
    pub assets_icon: usize,
    pub assets_svg: usize,
    /// `<img>`-bucket assets (bundled raster/SVG `<img>` elements).
    pub assets_img: usize,
    /// `ToggleGroup` context: (variant, size) inherited by
    /// `ToggleGroupItem` children — the static mount's stand-in for
    /// React context.
    pub toggle_group: Option<(String, String)>,
    /// `Empty` size context inherited by `EmptyTitle`/
    /// `EmptyDescription` — same React-context stand-in.
    pub empty_size: Option<String>,
    /// `SidebarProvider` open state (`defaultOpen` prop) read by
    /// `Sidebar`/`SidebarMenuButton` — React-context stand-in.
    pub sidebar_open: Option<bool>,
    /// `WorkspaceBreadcrumbItem` `current` flag inherited by descendant
    /// text — React-context/CSS-inheritance stand-in.
    pub breadcrumb_current: Option<bool>,
    /// Story content width (`viewport.width - 2 * 24px` root padding).
    /// Anchored popups approximate `--anchor-width` with it — the
    /// static mount has no trigger element to measure.
    pub content_width: f32,
    /// `--inject-fault inflate-first-node`: pad the first component
    /// node by 40px (Geometry/Pixel axis self-proof).
    pub inflate: bool,
    pub inflated: bool,
    /// Editable text state per `(component_index, input ordinal)` —
    /// the static mount's stand-in for React state on `ui.text_input`
    /// widgets (issue #952). Keyed by component node plus the input's
    /// ordinal within that component so surfaces rendering several
    /// inputs (TextGenSurface's form) keep independent editing state;
    /// seeded from the `value` prop on first mount.
    pub inputs: HashMap<(usize, usize), Rc<RefCell<String>>>,
    /// Ordinal of the next `ui.text_input`/`ui.textarea` inside the
    /// current component; resets when `component_index` changes.
    pub input_ordinal: usize,
    /// `:first-child` approximation for the component node currently
    /// rendering — set by the parent loop before each child render.
    /// Manifest text leaves are text nodes, not elements, so only
    /// Layout/Component siblings count.
    pub first_element_child: bool,
    /// Web `dialog.tsx` `:has()` approximations, computed by
    /// `DialogPopup`/`DialogContent` from its descendant tree:
    /// header `pb-3` applies only when a `DialogPanel` sibling exists,
    /// panel `pt-1`/`pb-1` when header/footer siblings exist.
    pub dialog_has_panel: bool,
    pub dialog_has_header: bool,
    /// `DialogFooter variant="bare"` has no `border-t`, which flips the
    /// panel's `pb-1` rule on.
    pub dialog_footer_bare: bool,
    /// Inside `DialogPopup`/`DialogContent` rendering — hidden form
    /// controls (e.g. the Switch sr-only input) are anchored at the
    /// popup's content origin like the Web `position:absolute` node,
    /// not the window origin.
    pub in_dialog_popup: bool,
    /// Count of hidden textboxes requested while `in_dialog_popup`;
    /// `render_popup` emits them as stack children at its content
    /// origin after the main column renders.
    pub popup_hidden_count: usize,
    /// `component_index` the ordinal belongs to (`usize::MAX` before
    /// the first component renders).
    pub input_component: usize,
    /// Inside `ui.button` children — the Web `buttonVariants`
    /// `[&_svg]:-mx-0.5` rule shrinks every descendant icon's layout
    /// footprint by 4px while the glyph still paints `size`.
    pub in_button_icon: bool,
    /// Toast ids in their exit transition — persists across frames
    /// like React state; the static mount has no transition clock so
    /// "ending" toasts keep rendering (issue #956).
    pub ending_toasts: std::collections::HashSet<String>,
    /// Exit-transition start per toast id — the live mount records
    /// when a toast entered its `ending` state so the shared renderer
    /// can fade it over `TOAST_EXIT_MS` (issue #954). Fixture-marked
    /// `ending_toasts` carry no timestamp and render un-faded.
    pub ending_started: HashMap<String, std::time::Instant>,
    /// Toast ids the pointer is currently over — the live mount's
    /// `hoveredToasts` set (toast.tsx); `ToastAutoDismiss` reads it to
    /// pause `dismissAfterVisibleMs` budgets (issue #954). Persisted
    /// across frames like `ending_toasts`.
    pub hovered_toasts: std::collections::HashSet<String>,
    /// In-flight and resolved toast swipe gestures per toast id — the
    /// live mount's Base UI `ToastRoot` pointer-drag state (issue
    /// #1580), persisted across frames like `ending_toasts`.
    /// `toast_card_rects` holds last frame's transformed card bounds
    /// (front-to-back) so a press edge can hit-test the topmost card.
    pub toast_swipes: HashMap<String, crate::components::toast::ToastSwipe>,
    pub toast_card_rects: Vec<(String, cpui::Rect)>,
    /// `GitSurfaceFixture` interactive state per component-node index —
    /// the static mount's stand-in for the fixture's `useState` slots
    /// (section, selections, form fields, mutation outcomes). Unlike
    /// sibling fixtures whose clicks are evidence-only noops, the git
    /// story asserts post-click notices/detail (`then.text`), so the
    /// state is real (issue #939).
    pub git: HashMap<usize, std::rc::Rc<std::cell::RefCell<crate::components::git_surface::GitFixtureState>>>,
    /// `CheckpointsSurfaceFixture` state per component-node index —
    /// the fixture's `useState` slots (issue #939 checkpoints port).
    pub checkpoints:
        HashMap<usize, Rc<RefCell<crate::components::checkpoints_surface::CheckpointsFixtureState>>>,
    /// `⋯` pane-actions dropdown anchor while open — the
    /// `WorkspaceHeader` `DropdownMenu` port (issue #1015). Set by the
    /// trigger's click to its bounds; `closing` keeps the slot mounted
    /// through the exit fade before it clears (issue #1586).
    /// `Rc<RefCell>` so the trigger, item closures and
    /// dismiss overlay share open-state without `&mut` borrow chains.
    pub pane_menu: Rc<RefCell<Option<PaneMenuAnchor>>>,
    /// Tab context-menu anchor + `tab_id` while open — the `TabStrip`
    /// `ContextMenu` port (issue #152 parity, #1015). Set by a pill's
    /// secondary click; cleared on item activation or outside press.
    pub(crate) tab_menu: Option<TabMenu>,
    /// `tab_id` of the pill under the pointer last frame — drives the
    /// canonical hover-reveal × close on inactive tabs (issue #1015).
    /// Plain field (not `Rc`): `tab_strip` holds `&mut MountCx`.
    pub tab_hover: Option<String>,
    /// Control keys (`"<pane_id>:<control>"`) hovered last frame —
    /// drives the eased hover background on pane title-bar buttons
    /// (issue #1594). `pane_grid` rotates `control_hover` into this set
    /// once per frame before any pane renders, so every pane reads the
    /// same frozen previous-frame state regardless of pane count.
    pub control_hover_prev: RefCell<HashSet<String>>,
    /// Control keys hovered during the current frame's pane renders —
    /// `pane_title_bar` publishes into it; `pane_grid` drains it into
    /// `control_hover_prev` at the next frame's start.
    pub control_hover: RefCell<HashSet<String>>,
    /// In-flight workspace-tab drag-reorder (canonical `TabStrip`
    /// HTML5 drag, issues #111/#1015): press origin + tab id, active
    /// past a 4px movement threshold; `drop` is the live canonical
    /// insert index (`target + (after ? 1 : 0)` — herdr `insert_index`
    /// is pre-removal). Plain field like `tab_hover`.
    pub tab_drag: Option<TabDragState>,
    /// Right-panel "+" add-surface `Menu` trigger while open — the
    /// `RightPanel` `MenuPopup` port (issue #1015). Set by the "+"
    /// trigger's click; cleared on item activation or outside press.
    pub panel_add_menu: Rc<RefCell<Option<cpui::Response>>>,
    /// Pending capture-scenario action (#1015 §2.6 interaction legs) —
    /// seeded once from the `hoxay-cpui:capture-action` ui-state key.
    /// Trigger sites compare against it and fire the same open-state a
    /// click would (real anchor rect); cleared on fire. `None` in
    /// stories/tests — product behavior is unchanged without the key.
    pub capture_action: Rc<RefCell<Option<String>>>,
}

impl MountCx {
    pub fn new(tokens: Tokens, dark: bool) -> Self {
        MountCx {
            tokens,
            dark,
            drop: None,
            drop_index: None,
            node_counter: 0,
            events: Vec::new(),
            drop_asset: false,
            asset_drop_index: None,
            content_width: 0.0,
            toggle_group: None,
            empty_size: None,
            sidebar_open: None,
            breadcrumb_current: None,
            component_index: 0,
            first_element_child: false,
            dialog_has_panel: false,
            dialog_has_header: false,
            dialog_footer_bare: false,
            in_dialog_popup: false,
            popup_hidden_count: 0,
            assets_icon: 0,
            assets_svg: 0,
            assets_img: 0,
            inflate: false,
            inflated: false,
            inputs: HashMap::new(),
            input_ordinal: 0,
            input_component: usize::MAX,
            in_button_icon: false,
            ending_toasts: std::collections::HashSet::new(),
            ending_started: HashMap::new(),
            hovered_toasts: std::collections::HashSet::new(),
            toast_swipes: HashMap::new(),
            toast_card_rects: Vec::new(),
            git: HashMap::new(),
            checkpoints: HashMap::new(),
            pane_menu: Rc::new(RefCell::new(None)),
            tab_menu: None,
            tab_hover: None,
            control_hover_prev: RefCell::new(HashSet::new()),
            control_hover: RefCell::new(HashSet::new()),
            tab_drag: None,
            panel_add_menu: Rc::new(RefCell::new(None)),
            capture_action: Rc::new(RefCell::new(None)),
        }
    }
}

/// Whether `children[index]` is the first *element* sibling — the CSS
/// `:first-child` approximation. `Node::Text` leaves render text nodes,
/// which do not count.
pub fn first_element_child(children: &[Node], index: usize) -> bool {
    !children[..index]
        .iter()
        .any(|c| !matches!(c, Node::Text { .. }))
}

/// Render one manifest node. `fill_width` is set only for the case root:
/// the Web mount renders the root as a block-level child of
/// `#story-root`, while nested nodes are flex items sized to content.
pub fn render_node(ui: &mut Ui<'_>, node: &Node, cx: &mut MountCx, fill_width: bool) {
    match node {
        Node::Text { text } => {
            // Web bare text is anonymous inline content: it wraps at the
            // container width (`white-space: normal`), it does not
            // truncate. `truncate()` would ellipsize overflowing text the
            // Web leg wraps onto a second line.
            ui.text(text.clone());
        }
        Node::Layout {
            layout,
            gap,
            align,
            children,
        } => {
            let container = if layout == "row" {
                ui.row()
            } else {
                ui.column()
            };
            let container = container.gap(gap_px(gap.as_deref()));
            // The Web runner applies `ALIGN[node.align ?? "start"]` —
            // an omitted align means items-start, not the CSS
            // align-items default (stretch). Keep the legs identical.
            let container = match align.as_deref() {
                Some("center") => container.items_center(),
                Some("end") => container.items_end(),
                Some("baseline") => container.items_baseline(),
                _ => container.items_start(),
            };
            let container = if fill_width {
                container.w_fill()
            } else {
                container
            };
            container.children(|ui| {
                for (i, child) in children.iter().enumerate() {
                    cx.first_element_child = first_element_child(children, i);
                    render_node(ui, child, cx, false);
                    cx.first_element_child = false;
                }
            });
        }
        Node::Component {
            component,
            props,
            children,
        } => {
            if let Some(def) = components::lookup(component) {
                let index = cx.node_counter;
                cx.node_counter += 1;
                if cx.drop_index.is_none() && drop_matches(cx, def.a11y_role, children) {
                    cx.drop_index = Some(index);
                }
                if cx.drop_index == Some(index) {
                    return;
                }
                if cx.drop_asset && def.has_icon && cx.asset_drop_index.is_none() {
                    cx.asset_drop_index = Some(index);
                }
                cx.component_index = index;
                let padded = cx.inflate && !cx.inflated;
                if padded {
                    cx.inflated = true;
                    // 40px padding on every side — the Web leg's
                    // `inflate-first-node` fault applies the same
                    // padding to its first matched element.
                    ui.column().p(40.0).children(|ui| {
                        (def.render)(ui, props.as_ref().unwrap_or(&Value::Null), children, cx);
                    });
                } else {
                    (def.render)(ui, props.as_ref().unwrap_or(&Value::Null), children, cx);
                }
            } else {
                ui.text(format_args!("⚠ unmapped component {component}"))
                    .text_color(cx.tokens.destructive);
            }
        }
    }
}

/// Whether this component node is the first node matching the injected
/// drop spec. Role comes from the registry (the a11y role the component
/// emits); label/text match against the node's text content, mirroring
/// the Web runner's `findMatches` on rendered output.
fn drop_matches(cx: &MountCx, a11y_role: Option<&'static str>, children: &[Node]) -> bool {
    let Some(spec) = &cx.drop else { return false };
    let Some(role) = a11y_role else { return false };
    if spec.role != role {
        return false;
    }
    let content = children.iter().map(Node::text_content).collect::<String>();
    if let Some(label) = &spec.label {
        let l = label.trim();
        if !(content.trim() == l || content.contains(l) || l.contains(content.trim())) {
            return false;
        }
    }
    if let Some(text) = &spec.text {
        if !content.contains(text.as_str()) {
            return false;
        }
    }
    true
}

/// Components whose Web source is `position: fixed`/`absolute` against
/// the viewport (e.g. `ui/sidebar.tsx`'s `fixed inset-y-0` aside). They
/// escape the `#story-root` `p-6` padding on the Web leg, so the CPUI
/// mount must skip its equivalent 24px inset for parity.
const VIEWPORT_FIXED_COMPONENTS: &[&str] = &["src/shell/chrome/WorkspaceSidebar.tsx#SidebarFixture"];

/// Render the whole case root inside the story canvas: T3
/// `#story-root` equivalent — `min-h-screen bg-background p-6
/// text-foreground`.
pub fn render_case(ui: &mut Ui<'_>, root: Option<&Node>, cx: &mut MountCx) {
    cx.node_counter = 0;
    cx.assets_icon = 0;
    cx.assets_svg = 0;
    cx.inflated = false;
    cx.assets_img = 0;
    let viewport_fixed = matches!(
        root,
        Some(Node::Component { component, .. })
            if VIEWPORT_FIXED_COMPONENTS.contains(&component.as_str())
    );
    ui.column()
        .w_fill()
        .h_fill()
        .p(if viewport_fixed { 0.0 } else { 24.0 })
        .gap(0.0)
        .bg(cx.tokens.background)
        .text_color(cx.tokens.foreground)
        .children(|ui| {
            if let Some(root) = root {
                // `#story-root`'s only child is always `:first-child`.
                cx.first_element_child = true;
                render_node(ui, root, cx, true);
                cx.first_element_child = false;
            }
        });
}

/// AccessKit role → the ARIA-style role string manifests assert.
/// Mirrors the Web runner's `roleOf` vocabulary; unmapped roles fall
/// back to their lowercased variant name so diffs stay visible.
pub fn role_name(role: Role) -> String {
    use Role as R;
    let name = match role {
        R::Button => "button",
        R::Link => "link",
        R::TextInput | R::MultilineTextInput | R::PasswordInput => "textbox",
        R::ComboBox => "combobox",
        R::Heading => "heading",
        R::Image => "img",
        R::Navigation => "navigation",
        R::List => "list",
        R::ListItem => "listitem",
        R::Dialog => "dialog",
        R::Alert => "alert",
        R::Status => "status",
        R::ProgressIndicator => "progressbar",
        R::Label => "label",
        R::CheckBox => "checkbox",
        R::RadioButton => "radio",
        R::Switch => "switch",
        R::Slider => "slider",
        R::Tab => "tab",
        R::TabList => "tablist",
        R::Menu => "menu",
        R::MenuItem => "menuitem",
        R::MenuBar => "menubar",
        R::Tooltip => "tooltip",
        R::Group => "group",
        R::Form => "form",
        R::Table => "table",
        R::Row => "row",
        R::Cell => "cell",
        R::ColumnHeader => "columnheader",
        R::RowHeader => "rowheader",
        R::ListBox => "listbox",
        R::ListBoxOption => "option",
        R::Tree => "tree",
        R::TreeItem => "treeitem",
        R::Toolbar => "toolbar",
        R::ScrollBar => "scrollbar",
        R::Meter => "meter",
        // AccessKit has no separator role; `Separator` components emit
        // `Role::Splitter` as the carrier and observe as ARIA
        // "separator" (issue #935).
        R::Splitter => "separator",
        R::Timer => "timer",
        R::Log => "log",
        R::Marquee => "marquee",
        R::Note => "note",
        R::Term => "term",
        _ => return format!("{role:?}").to_lowercase(),
    };
    name.to_string()
}
