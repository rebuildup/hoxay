//! `herdr-t3/story-manifest` v1 types (docs/migration/story/contract.md).
//! Only the fields the CPUI runner consumes are modeled; unknown fields
//! are ignored so the schema can grow without breaking this adapter.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub id: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub level: Option<String>,
    #[serde(default)]
    pub component: Option<String>,
    #[serde(default)]
    pub theme: Option<Vec<String>>,
    #[serde(default)]
    pub viewport: Option<Viewport>,
    pub cases: Vec<Case>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Viewport {
    pub width: f32,
    pub height: f32,
    #[serde(default = "default_scale")]
    pub scale: f32,
}

fn default_scale() -> f32 {
    2.0
}

impl Default for Viewport {
    fn default() -> Self {
        Viewport {
            width: 1440.0,
            height: 900.0,
            scale: 2.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Case {
    pub id: String,
    #[serde(default)]
    pub root: Option<Node>,
    #[serde(default)]
    pub expect: Option<Expect>,
    #[serde(default)]
    pub actions: Option<Vec<Action>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Node {
    Text {
        text: String,
    },
    Layout {
        layout: String,
        #[serde(default)]
        gap: Option<String>,
        #[serde(default)]
        align: Option<String>,
        #[serde(default)]
        children: Vec<Node>,
    },
    Component {
        component: String,
        #[serde(default)]
        props: Option<Value>,
        #[serde(default)]
        children: Vec<Node>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Expect {
    #[serde(default)]
    pub text: Option<Vec<String>>,
    #[serde(default)]
    pub absent_text: Option<Vec<String>>,
    #[serde(default)]
    pub role: Option<Vec<RoleExpect>>,
    #[serde(default)]
    pub geometry: Option<Vec<GeometryExpect>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleExpect {
    pub role: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub count: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeometryExpect {
    pub r#match: RoleExpect,
    #[serde(default)]
    pub width: Option<Bound>,
    #[serde(default)]
    pub height: Option<Bound>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bound {
    #[serde(default)]
    pub eq: Option<f32>,
    #[serde(default)]
    pub min: Option<f32>,
    #[serde(default)]
    pub max: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Action {
    pub action: String,
    #[serde(default)]
    pub target: Option<RoleExpect>,
    #[serde(default)]
    pub params: Option<Value>,
    #[serde(default)]
    pub r#then: Option<Expect>,
}

impl Node {
    /// Concatenated text of every `{"text": ...}` descendant — the CPUI
    /// analogue of DOM `textContent` used for label matching.
    pub fn text_content(&self) -> String {
        match self {
            Node::Text { text } => text.clone(),
            Node::Layout { children, .. } | Node::Component { children, .. } => {
                children.iter().map(Node::text_content).collect()
            }
        }
    }

    /// The component ref (`path#Export`) for component nodes.
    pub fn component_ref(&self) -> Option<&str> {
        match self {
            Node::Component { component, .. } => Some(component),
            _ => None,
        }
    }
}
