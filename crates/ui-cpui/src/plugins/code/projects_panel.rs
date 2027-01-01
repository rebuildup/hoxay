//! Read-only registry for the mounted Projects panel. Unlike the context
//! card, this uses the full registry documents, never the scripts summary.

use std::collections::HashSet;

use serde_json::{json, Value};

use super::{
    plugin_entries_from_doc, plugin_herdr_skew, rpc_error_parts, PendingCall, SurfaceDataHost,
};
use crate::bridge_host::{BridgeHost, PluginCallSpec, RpcResultFrame};
use crate::project_scripts::{
    projects_capability_from_doc, ProjectsCapability, ProjectsUnavailableReason,
};
use crate::projects::*;

#[derive(Debug, Clone, Copy)]
enum Read {
    Plugins,
    Capability,
    List,
    Show,
    Repos,
    Settings,
}

#[derive(Debug)]
pub(super) struct Request {
    pub(super) machine: String,
    revision: u64,
    project: Option<String>,
    read: Read,
}

#[derive(Default)]
pub(crate) struct Detail {
    pub show: Option<Result<Project, String>>,
    pub repos: Option<Result<ProjectRepos, String>>,
    pub settings: Option<Result<ProjectSettings, String>>,
}

#[derive(Default)]
pub(crate) struct Registry {
    pub machine: String,
    pub archived: bool,
    pub capability: Option<ProjectsCapability>,
    pub list: Option<ProjectsList>,
    pub error: Option<String>,
    pub selected_id: Option<String>,
    pub detail: Detail,
    revision: u64,
    pub offline: bool,
}

impl Registry {
    pub fn supports(&self, command: &str) -> bool {
        self.capability.as_ref().is_some_and(|cap| {
            projects_supports(&ProjectsCapState::Ready(cap), command) == Some(true)
        })
    }

    pub fn selected(&self) -> Option<&Project> {
        let id = self.selected_id.as_deref()?;
        self.list.as_ref()?.projects.iter().find(|p| p.id == id)
    }

    fn issue(&self, bridge: &BridgeHost, read: Read, id: &str) -> Result<(), String> {
        let selected = || {
            self.selected()
                .map(|p| p.id.as_str())
                .ok_or("Project no longer listed")
        };
        let (command, args) = match read {
            Read::Plugins => {
                return bridge.send_client_frame(json!({
                    "type": "plugin_list", "machine": self.machine, "id": id
                }))
            }
            Read::Capability => ("capability", vec![]),
            Read::List => ("list", projects_list_args(self.archived)),
            Read::Show => ("show", projects_show_args(selected()?)),
            Read::Repos => ("repos", projects_repos_list_args(selected()?)),
            Read::Settings => ("settings", projects_settings_get_args(selected()?, None)),
        };
        bridge.plugin_call(
            &self.machine,
            PluginCallSpec {
                plugin: PROJECTS_PLUGIN_ID.into(),
                command: command.into(),
                args,
                stdin: None,
                timeout_ms: None,
            },
            id,
        )
    }

    fn fail(&mut self, read: Read, message: String) {
        match read {
            Read::Show => self.detail.show = Some(Err(message)),
            Read::Repos => self.detail.repos = Some(Err(message)),
            Read::Settings => self.detail.settings = Some(Err(message)),
            _ => self.error = Some(message),
        }
    }
}

fn offline(bridge: &BridgeHost, machine: &str) -> bool {
    !bridge.machines.iter().any(|m| {
        m.id.as_deref() == Some(machine)
            && m.enabled != Some(false)
            && !matches!(m.status.as_deref(), Some("offline" | "disabled"))
    })
}

impl SurfaceDataHost {
    /// Keep only the mounted machine. Even A → B (no tab) → A must
    /// remount, not resurrect A's last selection or in-flight reads.
    pub(crate) fn sync_projects(&mut self, bridge: &BridgeHost, machine: &str, mounted: bool) {
        if self.projects.as_ref().is_some_and(|state| {
            !mounted || state.machine != machine || state.offline != offline(bridge, machine)
        }) {
            self.projects = None;
            self.cancel_project_reads();
        }
    }

    fn cancel_project_reads(&mut self) {
        self.pending
            .retain(|_, p| !matches!(p, PendingCall::Projects(_)));
    }

    pub(crate) fn ensure_projects(&mut self, bridge: &BridgeHost, machine: &str) {
        self.sync_projects(bridge, machine, true);
        if self.projects.is_none() {
            self.refresh_projects(bridge, machine, false, None);
        }
    }

    pub(crate) fn projects(&self, machine: &str) -> Option<&Registry> {
        self.projects.as_ref().filter(|s| s.machine == machine)
    }

    fn refresh_projects(
        &mut self,
        bridge: &BridgeHost,
        machine: &str,
        archived: bool,
        selected_id: Option<String>,
    ) {
        self.cancel_project_reads();
        let offline = offline(bridge, machine);
        self.projects = Some(Registry {
            machine: machine.into(),
            // The next call ID is unique across remounts and ABA selections.
            revision: self.next_id + 1,
            archived,
            selected_id,
            offline,
            error: offline
                .then(|| unavailable_label(ProjectsUnavailableReason::Unreachable).into()),
            ..Default::default()
        });
        if !offline {
            self.project_read(bridge, Read::Plugins);
        }
    }

    pub(crate) fn projects_action(&mut self, bridge: &BridgeHost, machine: &str, event: &str) {
        let Some(state) = self.projects(machine) else {
            return;
        };
        match event {
            "click:Refresh projects" | "click:Retry projects" => {
                if !state.offline {
                    bridge.hub().plugins().invalidate(machine);
                }
                self.refresh_projects(bridge, machine, state.archived, state.selected_id.clone());
            }
            "click:Show archived" => {
                self.refresh_projects(bridge, machine, !state.archived, state.selected_id.clone());
            }
            _ => {
                let Some(id) = event.strip_prefix("click:Project:") else {
                    return;
                };
                if state
                    .list
                    .as_ref()
                    .is_some_and(|l| l.projects.iter().any(|p| p.id == id))
                {
                    self.select_project(bridge, id.to_owned());
                }
            }
        }
    }

    fn select_project(&mut self, bridge: &BridgeHost, id: String) {
        self.cancel_project_reads();
        let Some(state) = self.projects.as_mut() else {
            return;
        };
        state.revision = self.next_id + 1;
        state.selected_id = Some(id);
        state.detail = Detail::default();
        for (command, read) in [
            ("show", Read::Show),
            ("repos", Read::Repos),
            ("settings", Read::Settings),
        ] {
            if self.projects.as_ref().is_some_and(|s| s.supports(command)) {
                self.project_read(bridge, read);
            }
        }
    }

    fn project_read(&mut self, bridge: &BridgeHost, read: Read) {
        let id = self.call_id("projects");
        let Some(state) = self.projects.as_mut() else {
            return;
        };
        match state.issue(bridge, read, &id) {
            Ok(()) => {
                self.pending.insert(
                    id,
                    PendingCall::Projects(Request {
                        machine: state.machine.clone(),
                        revision: state.revision,
                        project: state.selected_id.clone(),
                        read,
                    }),
                );
            }
            Err(message) => state.fail(read, message),
        }
    }

    pub(super) fn projects_result(
        &mut self,
        bridge: &BridgeHost,
        request: Request,
        frame: &RpcResultFrame,
    ) {
        let Some(state) = self.projects.as_mut() else {
            return;
        };
        if state.machine != request.machine
            || state.revision != request.revision
            || state.selected_id != request.project
        {
            return;
        }
        if !frame.ok {
            let (code, detail) = rpc_error_parts(frame);
            if code == "project_not_found" && state.selected().is_some() {
                // Deletion between list and detail. Reconcile the list once,
                // without automatically selecting that ID again.
                let archived = state.archived;
                self.refresh_projects(bridge, &request.machine, archived, None);
                return;
            }
            state.fail(
                request.read,
                projects_error_text(&classify_projects_error(&code, &detail, None)),
            );
            return;
        }
        let doc = frame.result.as_ref().unwrap_or(&Value::Null);
        let id = request.project.as_deref().unwrap_or_default();
        match request.read {
            Read::Plugins => {
                let entries = plugin_entries_from_doc(Some(doc));
                let Some(entry) = entries.iter().find(|e| e.plugin_id == PROJECTS_PLUGIN_ID) else {
                    state.error =
                        Some(unavailable_label(ProjectsUnavailableReason::NotInstalled).into());
                    return;
                };
                if !entry.enabled {
                    state.error =
                        Some(unavailable_label(ProjectsUnavailableReason::Disabled).into());
                    return;
                }
                let version = bridge
                    .machines
                    .iter()
                    .find(|m| m.id.as_deref() == Some(state.machine.as_str()))
                    .and_then(|m| m.version.as_deref());
                if let Some(reason) = plugin_herdr_skew(entry.min_herdr_version.as_deref(), version)
                {
                    state.error = Some(reason);
                    return;
                }
                self.project_read(bridge, Read::Capability);
            }
            Read::Capability => {
                state.capability = projects_capability_from_doc(doc);
                if !state.supports("list") {
                    state.error =
                        Some(unavailable_label(ProjectsUnavailableReason::Incompatible).into());
                    return;
                }
                self.project_read(bridge, Read::List);
            }
            Read::List => {
                state.list = projects_list_from_doc(doc).filter(|list| {
                    let mut ids = HashSet::new();
                    list.projects.len() == doc["projects"].as_array().map_or(0, Vec::len)
                        && list
                            .projects
                            .iter()
                            .all(|p| !p.id.trim().is_empty() && ids.insert(&p.id))
                });
                if state.list.is_none() {
                    state.error = Some("Invalid projects list".into());
                } else if state.selected().is_some() {
                    self.select_project(bridge, id.to_owned());
                } else {
                    state.selected_id = None;
                }
            }
            Read::Show => {
                state.detail.show = Some(
                    project_show_from_doc(doc)
                        .map(|r| r.project)
                        .filter(|p| p.id == id)
                        .ok_or_else(|| "Invalid project details".into()),
                )
            }
            Read::Repos => {
                state.detail.repos = Some(
                    project_repos_from_doc(doc)
                        .filter(|r| r.project_id == id)
                        .ok_or_else(|| "Invalid project repositories".into()),
                )
            }
            Read::Settings => {
                state.detail.settings = Some(
                    project_settings_from_doc(doc, "get")
                        .filter(|r| r.project == id && r.settings.is_some())
                        .ok_or_else(|| "Invalid project settings".into()),
                )
            }
        }
    }
}

#[cfg(test)]
#[path = "projects_panel_tests.rs"]
mod tests;
