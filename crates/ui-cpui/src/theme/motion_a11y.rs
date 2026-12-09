//! CPUI port of the `ui.motion-a11y` capability (issue #939):
//! `src/lib/animate/visibleAnimation.ts`, `src/lib/animate/sidebarListMotion.ts`,
//! `src/lib/client/accessibility.ts`, `src/hooks/useMediaQuery.ts`, and the
//! OS `prefers-reduced-motion` query `crates/herdr-ui/src/chrome/motion.rs`
//! proved for the GPUI leg.
//!
//! What is portable and ported here:
//!
//! - [`parse_query`] / [`parse_input`] / [`evaluate`] — the
//!   `useMediaQuery` breakpoint grammar (`sm`…`4xl`, `max-*`,
//!   `bp:max-bp` ranges, `(...)` longhands incl. `and`-chains,
//!   `prefers-reduced-motion`, pointer qualifiers) resolved to a
//!   structured query the host evaluates against viewport width,
//!   pointer kind and the OS reduced-motion flag. The TS hook's
//!   `matchMedia` subscription is host scope; the parse + predicate
//!   are the shared contract.
//! - [`os_reduced_motion`] — the same macOS `NSWorkspace` /
//!   Windows `SPI_GETCLIENTAREAANIMATION` queries herdr-ui uses.
//! - [`animation_running`] — the `visibleAnimation.ts` gate:
//!   `intersecting && visibilityState === "visible" && !reducedMotion`.
//!   Intersection observation, the `--visible-animation-*` CSS vars and
//!   the #420 diagnostics snapshot are DOM scope (recorded diff).
//! - [`SidebarMotionTiming`] / [`row_travel`] /
//!   [`MAX_FADED_ROWS_PER_UPDATE`] — the `sidebarListMotion.ts`
//!   constants and `--motion-*` token resolution (150ms / `ease-out`
//!   fallback). The WAAPI FLIP engine (clone fades, `node.animate`)
//!   is DOM scope; CPUI animation scheduling is #940 application
//!   work.
//! - [`SidebarAnnouncer`] — the `accessibility.ts` alternating
//!   live-region state machine: latest-state coalescing plus the
//!   deferred first write (screen readers ignore text written in the
//!   same task that inserts the region). The accesskit live-region
//!   emission is host scope.

/* ------------------------------ media queries -------------------------- */

/// `BREAKPOINTS` in `useMediaQuery.ts`.
pub const BREAKPOINTS: &[(&str, u32)] = &[
    ("2xl", 1536),
    ("3xl", 1600),
    ("4xl", 2000),
    ("lg", 1024),
    ("md", 768),
    ("sm", 640),
    ("xl", 1280),
];

fn breakpoint_px(name: &str) -> Option<u32> {
    BREAKPOINTS
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| *v)
}

/// Pointer qualifier from `(pointer: coarse|fine)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointerKind {
    Coarse,
    Fine,
    /// Any other/unknown pointer — matches neither qualifier.
    Other,
}

/// Structured form of a parsed media query. Segments AND together,
/// matching `parseQuery`'s `parts.join(" and ")`.
#[derive(Debug, Clone, PartialEq)]
pub enum MediaQuery {
    /// `(min-width: Npx)` — from a bare breakpoint or `min` input.
    MinWidth(u32),
    /// `(max-width: Npx)` — stores the resolved CSS bound (`max-*`
    /// breakpoints resolve to `bp - 1` like the TS; literal
    /// `(max-width: Npx)` longhands keep `N`).
    MaxWidth(u32),
    /// `(pointer: coarse|fine)`.
    Pointer(PointerKind),
    /// `(prefers-reduced-motion: reduce|no-preference)` — read through
    /// `useMediaQuery` by `sidebar.tsx`.
    PrefersReducedMotion(bool),
    /// A raw `( ... )` query the parser does not understand — the host
    /// may still hand it to a real media-query engine.
    Raw(String),
    /// Empty input — TS emits `(min-width: 0px)`, always true.
    Any,
}

/// `min`/`max` bound of the object input — TS accepts
/// `Breakpoint | number`; named breakpoints resolve through
/// [`BREAKPOINTS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryBound {
    /// CSS px (`number` in TS).
    Px(u32),
    /// Named breakpoint (`Breakpoint` union member in TS).
    Named(&'static str),
}

impl From<u32> for QueryBound {
    fn from(px: u32) -> Self {
        QueryBound::Px(px)
    }
}

impl From<&'static str> for QueryBound {
    fn from(name: &'static str) -> Self {
        QueryBound::Named(name)
    }
}

/// Object form of `MediaQueryInput` (`{min, max, pointer}`).
#[derive(Debug, Clone, Default)]
pub struct MediaQueryInput {
    pub min: Option<QueryBound>,
    pub max: Option<QueryBound>,
    pub pointer: Option<PointerKind>,
}

fn bound_px(bound: QueryBound) -> Option<u32> {
    match bound {
        QueryBound::Px(px) => Some(px),
        QueryBound::Named(name) => breakpoint_px(name),
    }
}

/// `resolveMin` — a bound the TS cannot resolve emits
/// `(min-width: undefinedpx)`, an invalid query that never matches;
/// modelled as a `Raw` part so the AND stays false.
fn min_width_part(bound: QueryBound) -> MediaQuery {
    match bound_px(bound) {
        Some(px) => MediaQuery::MinWidth(px),
        None => MediaQuery::Raw("(min-width: undefinedpx)".to_string()),
    }
}

/// `resolveMax` — `px - 1`; `0` yields `(max-width: -1px)`, likewise
/// never matching.
fn max_width_part(bound: QueryBound) -> MediaQuery {
    match bound_px(bound) {
        Some(px) if px > 0 => MediaQuery::MaxWidth(px - 1),
        Some(_) => MediaQuery::Raw("(max-width: -1px)".to_string()),
        None => MediaQuery::Raw("(max-width: undefinedpx)".to_string()),
    }
}

/// `parseQuery` for the object input: ANDs whichever parts are set.
pub fn parse_input(input: &MediaQueryInput) -> Vec<MediaQuery> {
    let mut parts = Vec::new();
    if let Some(min) = input.min {
        parts.push(min_width_part(min));
    }
    if let Some(max) = input.max {
        parts.push(max_width_part(max));
    }
    // TS only emits pointer parts for "coarse"/"fine"; any other value
    // contributes nothing.
    match input.pointer {
        Some(PointerKind::Coarse) => parts.push(MediaQuery::Pointer(PointerKind::Coarse)),
        Some(PointerKind::Fine) => parts.push(MediaQuery::Pointer(PointerKind::Fine)),
        _ => {}
    }
    if parts.is_empty() {
        parts.push(MediaQuery::Any);
    }
    parts
}

/// `parseQuery` for the string grammar: `"("`-prefixed strings pass
/// through (parsed when they are the known longhands), otherwise the
/// `:`-separated breakpoint segments AND together. Unknown segments
/// are skipped — only a query with no recognised segment at all falls
/// back to the raw string.
pub fn parse_query(query: &str) -> Vec<MediaQuery> {
    if query.starts_with('(') {
        return parse_paren_query(query);
    }
    let mut parts = Vec::new();
    for segment in query.split(':') {
        if let Some(name) = segment.strip_prefix("max-") {
            if let Some(px) = breakpoint_px(name) {
                parts.push(MediaQuery::MaxWidth(px - 1));
            }
        } else if let Some(px) = breakpoint_px(segment) {
            parts.push(MediaQuery::MinWidth(px));
        }
    }
    if parts.is_empty() {
        vec![MediaQuery::Raw(query.to_string())]
    } else {
        parts
    }
}

/// Longhand parsing for `(min-width: Npx)` / `(max-width: Npx)` /
/// `(pointer: coarse|fine)` / `(prefers-reduced-motion: …)`, including
/// `(...) and (...)` chains — the shape `parseQuery` itself emits.
/// Anything unrecognised stays `Raw` for the whole query, matching
/// `matchMedia` treating an invalid query as never matching.
fn parse_paren_query(query: &str) -> Vec<MediaQuery> {
    let mut parts = Vec::new();
    for group in split_and_groups(query) {
        let Some(inner) = group
            .trim()
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
        else {
            return vec![MediaQuery::Raw(query.to_string())];
        };
        let lower = inner.trim().to_ascii_lowercase();
        let part = if let Some(value) = lower.strip_prefix("min-width:") {
            parse_px_length(value).map(MediaQuery::MinWidth)
        } else if let Some(value) = lower.strip_prefix("max-width:") {
            parse_px_length(value).map(MediaQuery::MaxWidth)
        } else if let Some(value) = lower.strip_prefix("pointer:") {
            match value.trim() {
                "coarse" => Some(MediaQuery::Pointer(PointerKind::Coarse)),
                "fine" => Some(MediaQuery::Pointer(PointerKind::Fine)),
                _ => None,
            }
        } else if let Some(value) = lower.strip_prefix("prefers-reduced-motion:") {
            match value.trim() {
                "reduce" => Some(MediaQuery::PrefersReducedMotion(true)),
                "no-preference" => Some(MediaQuery::PrefersReducedMotion(false)),
                _ => None,
            }
        } else {
            None
        };
        match part {
            Some(part) => parts.push(part),
            None => return vec![MediaQuery::Raw(query.to_string())],
        }
    }
    if parts.is_empty() {
        vec![MediaQuery::Raw(query.to_string())]
    } else {
        parts
    }
}

/// Split a media query on top-level ` and ` (paren depth 0).
fn split_and_groups(query: &str) -> Vec<&str> {
    let mut groups = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    let bytes = query.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b' ' if depth == 0 && query[i..].starts_with(" and ") => {
                groups.push(&query[start..i]);
                i += " and ".len() - 1;
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    groups.push(&query[start..]);
    groups
}

/// `<length>` in px — `NNNpx`, or unitless `0` (valid CSS).
fn parse_px_length(value: &str) -> Option<u32> {
    let value = value.trim();
    if let Some(px) = value.strip_suffix("px") {
        return px.trim().parse::<u32>().ok();
    }
    if value == "0" {
        return Some(0);
    }
    None
}

/// `mql.matches` for the structured parts. `viewport_width` is CSS px;
/// `pointer` is the host's primary pointer kind; `reduced_motion` is
/// the OS `prefers-reduced-motion: reduce` state. `Raw` parts cannot be
/// evaluated without a media engine — they report `false` (conservative,
/// matching SSR `getServerSnapshot`).
pub fn evaluate(
    parts: &[MediaQuery],
    viewport_width: u32,
    pointer: PointerKind,
    reduced_motion: bool,
) -> bool {
    parts.iter().all(|part| match *part {
        MediaQuery::Any => true,
        MediaQuery::MinWidth(px) => viewport_width >= px,
        MediaQuery::MaxWidth(px) => viewport_width <= px,
        MediaQuery::Pointer(p) => p == pointer,
        MediaQuery::PrefersReducedMotion(reduce) => reduce == reduced_motion,
        MediaQuery::Raw(_) => false,
    })
}

/* --------------------------- reduced motion ---------------------------- */

/// The OS "reduce motion" accessibility flag — port of
/// `crates/herdr-ui/src/chrome/motion.rs::os_reduced_motion`. `false` on
/// platforms without a queryable setting.
#[cfg(target_os = "macos")]
// `sel_impl!` (pulled in by `msg_send!`) emits a `cargo-clippy` cfg the
// workspace does not declare — the warning is macro-internal.
#[allow(unexpected_cfgs)]
pub fn os_reduced_motion() -> bool {
    use objc::msg_send;
    use objc::runtime::{Class, Object};
    use objc::sel;
    use objc::sel_impl;
    let Some(cls) = Class::get("NSWorkspace") else {
        return false;
    };
    let ws: *mut Object = unsafe { msg_send![cls, sharedWorkspace] };
    if ws.is_null() {
        return false;
    }
    // `-[NSWorkspace accessibilityDisplayShouldReduceMotion]` — the
    // AppKit-side source of `prefers-reduced-motion: reduce`.
    unsafe { msg_send![ws, accessibilityDisplayShouldReduceMotion] }
}

/// `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)` — nonzero means
/// window animation is enabled, so reduced motion is its absence.
#[cfg(target_os = "windows")]
pub fn os_reduced_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
    };
    let mut animation_enabled = 0i32;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            &mut animation_enabled as *mut i32 as *mut core::ffi::c_void,
            0,
        )
    };
    ok != 0 && animation_enabled == 0
}

/// Platforms without a queryable setting report no reduced motion.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn os_reduced_motion() -> bool {
    false
}

/* ------------------------ visible animation gate ---------------------- */

/// `updateAnimation`'s `running` computation in visibleAnimation.ts:
/// the animation runs only while the element intersects, the document
/// is visible and the OS does not request reduced motion.
pub fn animation_running(intersecting: bool, document_visible: bool, reduced_motion: bool) -> bool {
    intersecting && document_visible && !reduced_motion
}

/* ------------------------- sidebar list motion ------------------------ */

/// `FALLBACK_TIMING` — used when the `--motion-*` tokens do not resolve.
pub const FALLBACK_MOTION_DURATION_MS: f64 = 150.0;
pub const FALLBACK_MOTION_EASING: &str = "ease-out";

/// `rowTravel` — entering/exiting rows travel at most 40px.
pub fn row_travel(height: f32) -> f32 {
    height.min(40.0)
}

/// `MAX_FADED_ROWS_PER_UPDATE` — larger deltas skip fade clones.
pub const MAX_FADED_ROWS_PER_UPDATE: usize = 40;

/// Resolved `--motion-duration-fast` / `--motion-ease-standard` —
/// `motionTiming` in sidebarListMotion.ts. `token_duration_ms` /
/// `token_easing` are the host's resolved custom-property values
/// (`None`/empty reproduces the fallback arm).
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarMotionTiming {
    pub duration_ms: f64,
    pub easing: String,
}

pub fn motion_timing(
    token_duration_ms: Option<f64>,
    token_easing: Option<&str>,
) -> SidebarMotionTiming {
    SidebarMotionTiming {
        duration_ms: token_duration_ms
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or(FALLBACK_MOTION_DURATION_MS),
        easing: token_easing
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .unwrap_or(FALLBACK_MOTION_EASING)
            .to_string(),
    }
}

/* --------------------------- live announcements ----------------------- */

/// `accessibility.ts` — alternating atomic live regions let repeated
/// toggles announce. The TS module keeps two DOM regions and clears +
/// rewrites the inactive one; the CPUI host owns the accesskit nodes,
/// so this type models only the message selection + deferred-first-
/// write state machine.
#[derive(Debug, Default)]
pub struct SidebarAnnouncer {
    latest_open: Option<bool>,
    /// `firstWritePending` — the 100ms delay before the first write so
    /// the freshly-inserted live region is observed by screen readers.
    first_write_pending: bool,
}

impl SidebarAnnouncer {
    pub fn new() -> Self {
        Self::default()
    }

    /// `announceSidebarVisibility(open)` — records the latest state and
    /// either returns the announcement to emit now or marks the write
    /// pending (first call only, when the live-region container is
    /// created; the host flushes after ~100ms). Returns `Some(message)`
    /// when a write should happen this call.
    pub fn announce(&mut self, open: bool) -> Option<&'static str> {
        let created = self.latest_open.is_none();
        self.latest_open = Some(open);
        if created {
            // `created` arm: defer the write so the region exists before
            // text lands; toggles meanwhile only update `latestOpen`.
            self.first_write_pending = true;
            return None;
        }
        if self.first_write_pending {
            return None;
        }
        self.next_write()
    }

    /// Host timer fired (~100ms after region creation): flush the
    /// pending state as one announcement.
    pub fn flush_pending(&mut self) -> Option<&'static str> {
        if !self.first_write_pending {
            return None;
        }
        self.first_write_pending = false;
        // The TS `write` announces `latestOpen`, coalescing every
        // toggle that arrived during the delay.
        self.next_write()
    }

    fn next_write(&mut self) -> Option<&'static str> {
        let open = self.latest_open?;
        Some(if open {
            "Sidebar shown"
        } else {
            "Sidebar hidden"
        })
    }

    /// Test/diagnostic: whether the first write is still deferred.
    pub fn first_write_pending(&self) -> bool {
        self.first_write_pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breakpoints_match_ts_table() {
        assert_eq!(breakpoint_px("sm"), Some(640));
        assert_eq!(breakpoint_px("md"), Some(768));
        assert_eq!(breakpoint_px("lg"), Some(1024));
        assert_eq!(breakpoint_px("xl"), Some(1280));
        assert_eq!(breakpoint_px("2xl"), Some(1536));
        assert_eq!(breakpoint_px("nope"), None);
    }

    #[test]
    fn named_queries_parse_and_evaluate() {
        // "md" -> min-width 768
        let q = parse_query("md");
        assert_eq!(q, vec![MediaQuery::MinWidth(768)]);
        assert!(evaluate(&q, 1024, PointerKind::Fine, false));
        assert!(!evaluate(&q, 767, PointerKind::Fine, false));

        // "max-md" -> max-width 767
        let q = parse_query("max-md");
        assert_eq!(q, vec![MediaQuery::MaxWidth(767)]);
        assert!(evaluate(&q, 767, PointerKind::Fine, false));
        assert!(!evaluate(&q, 768, PointerKind::Fine, false));

        // "md:max-lg" -> 768..1023
        let q = parse_query("md:max-lg");
        assert_eq!(
            q,
            vec![MediaQuery::MinWidth(768), MediaQuery::MaxWidth(1023)]
        );
        assert!(evaluate(&q, 800, PointerKind::Fine, false));
        assert!(!evaluate(&q, 1024, PointerKind::Fine, false));
        assert!(!evaluate(&q, 767, PointerKind::Fine, false));

        // Unknown segments are skipped, not fatal — "md:bogus" still
        // yields the md part like the TS `parts.join`.
        assert_eq!(parse_query("md:bogus"), vec![MediaQuery::MinWidth(768)]);
        assert_eq!(parse_query("bogus:max-md"), vec![MediaQuery::MaxWidth(767)]);
    }

    #[test]
    fn paren_longhands_parse() {
        assert_eq!(
            parse_query("(min-width: 640px)"),
            vec![MediaQuery::MinWidth(640)]
        );
        // Literal longhands keep their bound — no `bp - 1` resolution.
        assert_eq!(
            parse_query("(max-width: 1023px)"),
            vec![MediaQuery::MaxWidth(1023)]
        );
        assert_eq!(
            parse_query("(pointer: coarse)"),
            vec![MediaQuery::Pointer(PointerKind::Coarse)]
        );
        // The real `sidebar.tsx` reduced-motion query.
        assert_eq!(
            parse_query("(prefers-reduced-motion: reduce)"),
            vec![MediaQuery::PrefersReducedMotion(true)]
        );
        assert_eq!(
            parse_query("(prefers-reduced-motion: no-preference)"),
            vec![MediaQuery::PrefersReducedMotion(false)]
        );
        assert_eq!(
            parse_query("(hover: hover)"),
            vec![MediaQuery::Raw("(hover: hover)".to_string())]
        );
        // `(pointer: bogus)` is not a pointer query — the whole string
        // stays raw like an invalid `matchMedia` argument.
        assert_eq!(
            parse_query("(pointer: bogus)"),
            vec![MediaQuery::Raw("(pointer: bogus)".to_string())]
        );
    }

    #[test]
    fn compound_paren_query_ands_groups() {
        // The shape `parseQuery` emits for `{min, max}` inputs.
        let q = parse_query("(min-width: 768px) and (max-width: 1023px)");
        assert_eq!(
            q,
            vec![MediaQuery::MinWidth(768), MediaQuery::MaxWidth(1023)]
        );
        assert!(evaluate(&q, 800, PointerKind::Fine, false));
        assert!(!evaluate(&q, 1024, PointerKind::Fine, false));
        // One unrecognised group invalidates the whole query.
        assert_eq!(
            parse_query("(min-width: 768px) and (hover: hover)"),
            vec![MediaQuery::Raw(
                "(min-width: 768px) and (hover: hover)".to_string()
            )]
        );
    }

    #[test]
    fn pointer_raw_and_reduced_motion_evaluate() {
        let q = parse_query("(pointer: coarse)");
        assert!(evaluate(&q, 500, PointerKind::Coarse, false));
        assert!(!evaluate(&q, 500, PointerKind::Fine, false));
        // Raw parts are unevaluable -> false (SSR parity).
        assert!(!evaluate(
            &parse_query("(hover: hover)"),
            500,
            PointerKind::Fine,
            false
        ));
        // prefers-reduced-motion tracks the OS state.
        let q = parse_query("(prefers-reduced-motion: reduce)");
        assert!(evaluate(&q, 500, PointerKind::Fine, true));
        assert!(!evaluate(&q, 500, PointerKind::Fine, false));
        let q = parse_query("(prefers-reduced-motion: no-preference)");
        assert!(evaluate(&q, 500, PointerKind::Fine, false));
        assert!(!evaluate(&q, 500, PointerKind::Fine, true));
    }

    #[test]
    fn object_input_ands_parts() {
        let q = parse_input(&MediaQueryInput {
            min: Some(QueryBound::Px(768)),
            max: Some(QueryBound::Px(1024)),
            pointer: Some(PointerKind::Fine),
        });
        assert_eq!(
            q,
            vec![
                MediaQuery::MinWidth(768),
                MediaQuery::MaxWidth(1023),
                MediaQuery::Pointer(PointerKind::Fine)
            ]
        );
        assert!(evaluate(&q, 800, PointerKind::Fine, false));
        assert!(!evaluate(&q, 800, PointerKind::Coarse, false));
        assert!(!evaluate(&q, 1024, PointerKind::Fine, false));

        // Named breakpoint bounds resolve like the TS `Breakpoint` arm.
        let q = parse_input(&MediaQueryInput {
            min: Some(QueryBound::Named("md")),
            max: Some(QueryBound::Named("lg")),
            ..Default::default()
        });
        assert_eq!(
            q,
            vec![MediaQuery::MinWidth(768), MediaQuery::MaxWidth(1023)]
        );

        // `max: 0` -> `(max-width: -1px)` never matches.
        let q = parse_input(&MediaQueryInput {
            max: Some(QueryBound::Px(0)),
            ..Default::default()
        });
        assert!(!evaluate(&q, 0, PointerKind::Fine, false));

        assert_eq!(
            parse_input(&MediaQueryInput::default()),
            vec![MediaQuery::Any]
        );
    }

    #[test]
    fn unknown_segment_falls_back_to_raw() {
        assert_eq!(
            parse_query("bogus"),
            vec![MediaQuery::Raw("bogus".to_string())]
        );
    }

    #[test]
    fn animation_gate_matches_ts() {
        assert!(animation_running(true, true, false));
        assert!(!animation_running(false, true, false));
        assert!(!animation_running(true, false, false));
        assert!(!animation_running(true, true, true));
    }

    #[test]
    fn motion_timing_fallbacks() {
        assert_eq!(
            motion_timing(None, None),
            SidebarMotionTiming {
                duration_ms: 150.0,
                easing: "ease-out".to_string()
            }
        );
        assert_eq!(
            motion_timing(Some(0.0), Some("  ")),
            SidebarMotionTiming {
                duration_ms: 150.0,
                easing: "ease-out".to_string()
            }
        );
        assert_eq!(
            motion_timing(Some(200.0), Some("cubic-bezier(0.4,0,0.2,1)")),
            SidebarMotionTiming {
                duration_ms: 200.0,
                easing: "cubic-bezier(0.4,0,0.2,1)".to_string()
            }
        );
        assert_eq!(row_travel(60.0), 40.0);
        assert_eq!(row_travel(24.0), 24.0);
        assert_eq!(MAX_FADED_ROWS_PER_UPDATE, 40);
    }

    #[test]
    fn announcer_coalesces_and_defers_first_write() {
        let mut a = SidebarAnnouncer::new();
        // First call defers (live region just inserted); state is kept.
        assert_eq!(a.announce(true), None);
        assert!(a.first_write_pending());
        // Toggles during the delay only update the announced state.
        assert_eq!(a.announce(false), None);
        assert_eq!(a.flush_pending(), Some("Sidebar hidden"));
        // Subsequent toggles write immediately, alternating regions.
        assert_eq!(a.announce(true), Some("Sidebar shown"));
        assert_eq!(a.announce(false), Some("Sidebar hidden"));
        assert_eq!(a.flush_pending(), None);
    }
}
