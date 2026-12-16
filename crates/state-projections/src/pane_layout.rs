//! `equalize_splits` synthesis (issue #1264) — herdr exposes no
//! dedicated equalize RPC, so the client walks the `layout.export`
//! tree and rewrites every unbalanced split via
//! `layout.set_split_ratio`. A split's equal ratio is the leaf-pane
//! share of its `first` side (`ratio` is the fraction of the split
//! area handed to `first`); weighting by leaf count keeps nested
//! splits balanced so every leaf pane ends up the same size.
//!
//! Mirrors `src/lib/model/paneLayout.ts` on the Electron leg.

use serde_json::Value;

/// One `layout.set_split_ratio` call: `path` descends the layout tree
/// from the root — `false` enters `first`, `true` enters `second`;
/// an empty path addresses the root split itself.
#[derive(Debug, Clone, PartialEq)]
pub struct EqualizeTarget {
    pub path: Vec<bool>,
    pub ratio: f64,
}

fn leaf_count(node: &Value) -> usize {
    match node.get("type").and_then(Value::as_str) {
        Some("split") => leaf_count(&node["first"]) + leaf_count(&node["second"]),
        _ => 1,
    }
}

fn walk(node: &Value, path: &mut Vec<bool>, out: &mut Vec<EqualizeTarget>) {
    if node.get("type").and_then(Value::as_str) != Some("split") {
        return;
    }
    let first = leaf_count(&node["first"]);
    let second = leaf_count(&node["second"]);
    if first + second > 0 {
        let ratio = first as f64 / (first + second) as f64;
        let current = node
            .get("ratio")
            .and_then(Value::as_f64)
            .unwrap_or(f64::NAN);
        // herdr clamps stored ratios to [0.1, 0.9]; skip targets the
        // clamp would rewrite to the same value anyway.
        let clamped = ratio.clamp(0.1, 0.9);
        if (current - clamped).abs() > 1e-4 {
            out.push(EqualizeTarget {
                path: path.clone(),
                ratio: clamped,
            });
        }
    }
    path.push(false);
    walk(&node["first"], path, out);
    path.pop();
    path.push(true);
    walk(&node["second"], path, out);
    path.pop();
}

/// Parse a `layout.export` RPC result payload (`{layout: {root: …}}`)
/// and return the `layout.set_split_ratio` targets for every split
/// whose ratio differs from its equal leaf share.
pub fn equalize_targets(export_result: &Value) -> Vec<EqualizeTarget> {
    let Some(root) = export_result.get("layout").and_then(|l| l.get("root")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    walk(root, &mut Vec::new(), &mut out);
    out
}

/* ------------------------------------------------------------------ */
/* Split-boundary drag (issue #1264)                                   */
/* ------------------------------------------------------------------ */

/// Decode a `PaneLayoutSplit.id` (`split_{idx}_{bits}`,
/// `split_{idx}_root` for the root split; bit `1` = `second`/`true`)
/// into the `layout.set_split_ratio` path. `None` when the id does
/// not match herdr's encoding — the boundary is then not draggable.
pub fn split_path_from_id(id: &str) -> Option<Vec<bool>> {
    let rest = id.strip_prefix("split_")?;
    let (idx, bits) = rest.split_once('_')?;
    if idx.is_empty() || !idx.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if bits == "root" {
        return Some(Vec::new());
    }
    if bits.is_empty() || !bits.bytes().all(|b| b == b'0' || b == b'1') {
        return None;
    }
    Some(bits.bytes().map(|b| b == b'1').collect())
}

/// herdr `pane_split_ratio` (src/client/shell/mouse.rs): the pointer's
/// position along the split axis as a fraction of the split node's
/// total area, clamped to herdr's [0.1, 0.9] stored-ratio range.
/// `grab_offset` is `divider_pos - pointer_at_grab` in the same
/// normalized axis units so the divider does not jump on press.
pub fn split_drag_ratio(origin: f64, length: f64, pointer: f64, grab_offset: f64) -> f64 {
    if length.partial_cmp(&0.0) != Some(std::cmp::Ordering::Greater) {
        return 0.5;
    }
    ((pointer + grab_offset - origin) / length).clamp(0.1, 0.9)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pane() -> Value {
        json!({ "type": "pane" })
    }
    fn split(ratio: f64, first: Value, second: Value) -> Value {
        json!({ "type": "split", "direction": "horizontal", "ratio": ratio, "first": first, "second": second })
    }

    #[test]
    fn single_split_gets_half() {
        let result = json!({ "layout": { "root": split(0.3, pane(), pane()) } });
        assert_eq!(
            equalize_targets(&result),
            vec![EqualizeTarget {
                path: vec![],
                ratio: 0.5
            }]
        );
    }

    #[test]
    fn balanced_tree_is_a_no_op() {
        // 1 leaf vs 2 leaves -> equal ratio 1/3; inner split balanced.
        let result = json!({
            "layout": { "root": split(1.0 / 3.0, pane(), split(0.5, pane(), pane())) }
        });
        assert!(equalize_targets(&result).is_empty());
    }

    #[test]
    fn nested_splits_weight_by_leaf_count() {
        // first side 2 leaves, second 1 -> root equal ratio 2/3;
        // inner split already balanced.
        let result = json!({
            "layout": { "root": split(0.5, split(0.5, pane(), pane()), pane()) }
        });
        assert_eq!(
            equalize_targets(&result),
            vec![EqualizeTarget {
                path: vec![],
                ratio: 2.0 / 3.0
            }]
        );
    }

    #[test]
    fn unbalanced_inner_split_is_also_targeted() {
        let result = json!({
            "layout": { "root": split(0.5, split(0.9, pane(), pane()), pane()) }
        });
        let targets = equalize_targets(&result);
        assert_eq!(targets.len(), 2);
        assert!(targets.contains(&EqualizeTarget {
            path: vec![],
            ratio: 2.0 / 3.0
        }));
        assert!(targets.contains(&EqualizeTarget {
            path: vec![false],
            ratio: 0.5
        }));
    }

    #[test]
    fn missing_layout_is_a_no_op() {
        assert!(equalize_targets(&json!({})).is_empty());
        assert!(equalize_targets(&Value::Null).is_empty());
    }

    #[test]
    fn split_path_decodes_herdr_ids() {
        assert_eq!(split_path_from_id("split_0_root"), Some(vec![]));
        assert_eq!(split_path_from_id("split_3_010"), Some(vec![false, true, false]));
        assert_eq!(split_path_from_id("split_1_1"), Some(vec![true]));
        assert_eq!(split_path_from_id("split_2"), None);
        assert_eq!(split_path_from_id("split_2_"), None);
        assert_eq!(split_path_from_id("split_2_01x"), None);
        assert_eq!(split_path_from_id("other"), None);
        assert_eq!(split_path_from_id(""), None);
    }

    #[test]
    fn drag_ratio_matches_pointer_along_axis() {
        // origin 0.2, length 0.6, divider grabbed exactly at ratio 0.5
        // (pos fraction 0.5) with pointer also at 0.5 -> grab_offset 0.
        assert_eq!(split_drag_ratio(0.2, 0.6, 0.5, 0.0), 0.5);
        // pointer 0.1 past the grab point -> ratio grows by 0.1/0.6.
        let r = split_drag_ratio(0.2, 0.6, 0.6, 0.0);
        assert!((r - (0.6 - 0.2) / 0.6).abs() < 1e-9);
        // clamps to herdr's stored range.
        assert_eq!(split_drag_ratio(0.0, 1.0, 2.0, 0.0), 0.9);
        assert_eq!(split_drag_ratio(0.0, 1.0, -1.0, 0.0), 0.1);
        // degenerate length falls back to balanced.
        assert_eq!(split_drag_ratio(0.2, 0.0, 0.5, 0.0), 0.5);
    }
}
