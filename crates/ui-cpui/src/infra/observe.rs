//! Semantic observation + expectation evaluation for the CPUI story
//! runner (issue #913). Ports `evaluateExpect`/`matchNode`/`verdict`
//! from `harness/story/run-web.ts` so both legs judge the same
//! `expect`/`then` blocks identically.

use cpui::accesskit::{Node as AccessNode, NodeId};
use serde::Serialize;

use crate::manifest::{Bound, Expect, GeometryExpect, RoleExpect};
use crate::mount::role_name;

#[derive(Debug, Clone, Serialize)]
pub struct ObservedNode {
    pub role: String,
    pub label: String,
    pub bounds: Bounds,
}

#[derive(Debug, Clone, Serialize)]
pub struct Bounds {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Serialize)]
pub struct Observed {
    /// Rendered text content — concatenation of every node's
    /// label/value, the AccessKit analogue of DOM `innerText`.
    pub text: String,
    pub nodes: Vec<ObservedNode>,
}

/// Build the observed state from a frame's AccessKit tree. Nodes with
/// empty bounds are dropped, matching the Web runner's
/// `getBoundingClientRect` filter.
pub fn observe(nodes: &[(NodeId, AccessNode)]) -> Observed {
    let mut out_nodes = Vec::new();
    let mut texts = Vec::new();
    for (_, n) in nodes {
        let b = n.bounds().unwrap_or_default();
        let (x, y, x1, y1) = (b.x0 as f32, b.y0 as f32, b.x1 as f32, b.y1 as f32);
        if x1 - x <= 0.0 && y1 - y <= 0.0 {
            continue;
        }
        let label = n.label().unwrap_or("").to_string();
        let value = n.value().unwrap_or("").to_string();
        let mut text = label.clone();
        if !value.is_empty() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&value);
        }
        if !text.is_empty() {
            texts.push(text);
        }
        // Text-entry widgets expose their contents as `value`, but the
        // Web leg's accessible name for an input is its label/
        // placeholder — never the value — so the fallback must not
        // promote `value` to `label` for textbox roles (issue #952).
        let text_entry = matches!(
            n.role(),
            cpui::accesskit::Role::TextInput
                | cpui::accesskit::Role::MultilineTextInput
                | cpui::accesskit::Role::PasswordInput
        );
        out_nodes.push(ObservedNode {
            role: role_name(n.role()),
            label: if label.is_empty() && !text_entry {
                value
            } else {
                label
            },
            bounds: Bounds {
                x,
                y,
                w: x1 - x,
                h: y1 - y,
            },
        });
    }
    Observed {
        text: texts.join("\n"),
        nodes: out_nodes,
    }
}

pub fn match_node(n: &ObservedNode, m: &RoleExpect) -> bool {
    if n.role != m.role {
        return false;
    }
    if let Some(label) = &m.label {
        // Mirror the Web runner's `findMatches`: a non-empty target
        // label must match a non-empty node label — otherwise every
        // unlabeled surrogate ("" is a substring of everything)
        // shadows the real control and inflates `matched`.
        if !label.is_empty() {
            let l = n.label.as_str();
            if l.is_empty() || !(l == label || l.contains(label) || label.contains(l)) {
                return false;
            }
        }
    }
    if let Some(text) = &m.text {
        if !n.label.contains(text) {
            return false;
        }
    }
    true
}

fn eval_bound(b: &Bound, v: f32) -> bool {
    if let Some(eq) = b.eq {
        if v != eq {
            return false;
        }
    }
    if let Some(min) = b.min {
        if v < min {
            return false;
        }
    }
    if let Some(max) = b.max {
        if v > max {
            return false;
        }
    }
    true
}

/// Evaluate one `expect` block; returns the same per-key `*_ok`
/// structure `run-web.ts` emits.
pub fn evaluate(exp: &Expect, obs: &Observed) -> serde_json::Value {
    let mut result = serde_json::Map::new();
    if let Some(texts) = &exp.text {
        let checks: Vec<_> = texts
            .iter()
            .map(|t| serde_json::json!({ "want": t, "ok": obs.text.contains(t.as_str()) }))
            .collect();
        let ok = checks
            .iter()
            .all(|c| c.get("ok").and_then(|v| v.as_bool()).unwrap_or(false));
        result.insert("text".into(), checks.into());
        result.insert("text_ok".into(), ok.into());
    }
    if let Some(absent) = &exp.absent_text {
        let checks: Vec<_> = absent
            .iter()
            .map(|t| serde_json::json!({ "want": t, "ok": !obs.text.contains(t.as_str()) }))
            .collect();
        let ok = checks
            .iter()
            .all(|c| c.get("ok").and_then(|v| v.as_bool()).unwrap_or(false));
        result.insert("absent_text".into(), checks.into());
        result.insert("absent_text_ok".into(), ok.into());
    }
    if let Some(roles) = &exp.role {
        let checks: Vec<serde_json::Value> = roles
            .iter()
            .map(|r| {
                let matched = obs.nodes.iter().filter(|n| match_node(n, r)).count();
                let ok = match r.count {
                    Some(count) => matched == count,
                    None => matched >= 1,
                };
                let mut v = serde_json::to_value(r).unwrap_or_default();
                if let Some(obj) = v.as_object_mut() {
                    obj.insert("matched".into(), matched.into());
                    obj.insert("ok".into(), ok.into());
                }
                v
            })
            .collect();
        let ok = checks
            .iter()
            .all(|c| c.get("ok").and_then(|v| v.as_bool()).unwrap_or(false));
        result.insert("role".into(), checks.into());
        result.insert("role_ok".into(), ok.into());
    }
    if let Some(geoms) = &exp.geometry {
        let checks: Vec<serde_json::Value> =
            geoms.iter().map(|g| evaluate_geometry(g, obs)).collect();
        let ok = checks
            .iter()
            .all(|c| c.get("ok").and_then(|v| v.as_bool()).unwrap_or(false));
        result.insert("geometry".into(), checks.into());
        result.insert("geometry_ok".into(), ok.into());
    }
    serde_json::Value::Object(result)
}

fn evaluate_geometry(g: &GeometryExpect, obs: &Observed) -> serde_json::Value {
    let hits: Vec<&ObservedNode> = obs
        .nodes
        .iter()
        .filter(|n| match_node(n, &g.r#match))
        .collect();
    let ok = !hits.is_empty()
        && hits.iter().all(|n| {
            g.width.as_ref().is_none_or(|b| eval_bound(b, n.bounds.w))
                && g.height.as_ref().is_none_or(|b| eval_bound(b, n.bounds.h))
        });
    serde_json::json!({
        "match": g.r#match,
        "matched": hits.len(),
        "ok": ok,
    })
}

/// `verdict()` parity: PASS iff every `*_ok` key is true; no keys → PASS.
pub fn verdict(expect_result: &serde_json::Value) -> &'static str {
    let Some(obj) = expect_result.as_object() else {
        return "PASS";
    };
    let oks: Vec<bool> = obj
        .iter()
        .filter(|(k, _)| k.ends_with("_ok"))
        .filter_map(|(_, v)| v.as_bool())
        .collect();
    if oks.is_empty() || oks.iter().all(|v| *v) {
        "PASS"
    } else {
        "FAIL"
    }
}
