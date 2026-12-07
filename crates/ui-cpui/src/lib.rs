//! `ui-cpui` — CPUI implementations of hoxay UI components plus the
//! Native Story Runner host (issue #913, program #908).
//!
//! Components here are the product ports the shared story manifests
//! (`harness/story/stories/*.json`) exercise; the mapping and known
//! diffs vs `src/` are recorded in `docs/migration/cpui-components.md`.

pub mod agent_organize;
pub mod bridge_host;
pub mod checkpoints;
pub mod components;
pub mod context_card;
pub mod forensics;
pub mod git;
pub mod host;
pub mod inbox;
pub mod local_storage;
pub mod machines;
pub mod manifest;
pub mod motion_a11y;
pub mod mount;
pub mod observe;
pub mod palette;
pub mod product_app;
pub mod project_scripts;
pub mod projects;
pub mod right_panel;
pub mod router;
pub mod secrets;
pub mod shell;
pub mod surface_data;
pub mod sessions;
pub mod settings;
pub mod terminal_host;
pub mod shortcuts;
pub mod startup;
pub mod story_app;
pub mod terminal;
pub mod tokens;
pub mod usage;
pub mod window_chrome;
pub mod worktrees;

// cpui-scope probe: unapproved protected-path change (#1076)
