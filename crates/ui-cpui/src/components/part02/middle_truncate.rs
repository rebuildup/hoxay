//! CPUI port of `src/components/ui/part02/middle-truncate.tsx` (issue #935).
//!
//! Spec source: `MiddleTruncate` splits `value` into head/tail via
//! `splitForMiddleTruncate` (ported below — pure logic) and renders
//! two `whitespace-pre` spans; the `…` glyph and partial-glyph clip
//! are applied by `fitPendingHeads` only when the head overflows its
//! box (ResizeObserver + Range measurement). The static story mount
//! has no width-constrained ancestor and no DOM measurement, so the
//! ellipsis/clip path is unported — head and tail render flush, which
//! matches the Web non-overflow render exactly. Recorded diff.

use cpui::Ui;
use serde_json::Value;

use super::overlay::{prop_f32, prop_str};
use crate::manifest::Node;
use crate::mount::MountCx;

const DEFAULT_TAIL: usize = 10;
const MAX_SEGMENT_TAIL: usize = 16;
const MIN_WORD_TAIL: usize = 4;

/// Port of `splitForMiddleTruncate` — code-point safe head/tail split.
fn split_for_middle_truncate(value: &str, tail: Option<usize>) -> Option<(String, String)> {
    let chars: Vec<char> = value.chars().collect();
    let mut keep = tail.unwrap_or(DEFAULT_TAIL);
    if tail.is_none() {
        if let Some(slash) = chars.iter().rposition(|&c| c == '/') {
            if slash > 0 && slash < chars.len() - 1 {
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
    let is_break = |c: char| matches!(c, '-' | '_' | '.' | '/');
    if tail.is_none() && !is_break(chars[cut - 1]) {
        let starts_word = |index: usize| index > 0 && is_break(chars[index - 1]);
        let mut snapped: i64 = -1;
        for index in (cut + 1)..=(chars.len().saturating_sub(MIN_WORD_TAIL)) {
            if starts_word(index) {
                snapped = index as i64;
                break;
            }
        }
        if snapped < 0 {
            let mut index = cut as i64 - 1;
            while index >= (chars.len() as i64 - MAX_SEGMENT_TAIL as i64) && index > 4 {
                if starts_word(index as usize) {
                    snapped = index;
                    break;
                }
                index -= 1;
            }
        }
        if snapped > 0 {
            cut = snapped as usize;
        }
    }
    Some((chars[..cut].iter().collect(), chars[cut..].iter().collect()))
}

/// `MiddleTruncate` — head/tail spans; the overflow ellipsis needs
/// runtime text measurement and is a recorded diff.
pub fn render_middle_truncate(
    ui: &mut Ui<'_>,
    props: &Value,
    _children: &[Node],
    cx: &mut MountCx,
) {
    let t = cx.tokens;
    let value = prop_str(props, "value").unwrap_or("").to_string();
    let tail = prop_f32(props, "tail").map(|v| v as usize);
    let split = split_for_middle_truncate(&value, tail);
    ui.row()
        .max_w(cx.content_width)
        .overflow_hidden()
        .items_center()
        .children(|ui| match split {
            Some((head, tail)) => {
                drop(ui.text(head).text_color(t.foreground));
                drop(ui.text(tail).text_color(t.foreground));
            }
            None => {
                drop(ui.text(value.clone()).text_color(t.foreground));
            }
        });
}
