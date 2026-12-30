//! Presentation-agnostic focus, modal, and background-snapshot state types.

use std::path::PathBuf;

use crate::domain::{
    editor::normalized_selection_range,
    git::{HistoryEntry, WorktreeEntry},
    settings::TerminalCommand,
};

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum Focus {
    Files,
    History,
    Diff,
    Term,
    RemoteTerm,
    Agent,
    AgentQueue,
}

impl Focus {
    pub fn display_name(self) -> &'static str {
        match self {
            Focus::Files => "Files",
            Focus::History => "History",
            Focus::Diff => "Diff",
            Focus::Term => "Local Terminal",
            Focus::RemoteTerm => "Remote Terminal",
            Focus::Agent => "Agent",
            Focus::AgentQueue => "Agent Queue",
        }
    }
}

pub fn filtered_project_entries(modal: &ProjectModalState) -> Vec<&ProjectEntry> {
    let q = modal.query.trim().to_lowercase();
    if q.is_empty() {
        return modal.entries.iter().collect();
    }
    modal
        .entries
        .iter()
        .filter(|entry| {
            entry.name.to_lowercase().contains(&q)
                || entry.path.to_string_lossy().to_lowercase().contains(&q)
                || entry.raw_path.to_lowercase().contains(&q)
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TagModalField {
    Name,
    Message,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TagModalState {
    pub hash: String,
    pub summary: String,
    pub tag_name: String,
    pub name_cursor: usize,
    pub name_selection_anchor: Option<usize>,
    pub tag_message: String,
    pub message_cursor: usize,
    pub message_selection_anchor: Option<usize>,
    pub active_field: TagModalField,
    pub last_annotated_tag: Option<String>,
    pub push_tag: bool,
}

impl TagModalState {
    pub fn field_selection_range(&self, field: TagModalField) -> Option<(usize, usize)> {
        match field {
            TagModalField::Name => normalized_selection_range(
                &self.tag_name,
                self.name_selection_anchor,
                self.name_cursor,
            ),
            TagModalField::Message => normalized_selection_range(
                &self.tag_message,
                self.message_selection_anchor,
                self.message_cursor,
            ),
        }
    }

    pub fn active_selection_range(&self) -> Option<(usize, usize)> {
        self.field_selection_range(self.active_field)
    }

    pub fn active_parts_mut(&mut self) -> (&mut String, &mut usize, &mut Option<usize>) {
        match self.active_field {
            TagModalField::Name => (
                &mut self.tag_name,
                &mut self.name_cursor,
                &mut self.name_selection_anchor,
            ),
            TagModalField::Message => (
                &mut self.tag_message,
                &mut self.message_cursor,
                &mut self.message_selection_anchor,
            ),
        }
    }

    pub fn delete_active_selection(&mut self) -> bool {
        let Some((start, end)) = self.active_selection_range() else {
            let (_, _, anchor) = self.active_parts_mut();
            *anchor = None;
            return false;
        };
        let (buf, cursor, anchor) = self.active_parts_mut();
        buf.drain(start..end);
        *cursor = start;
        *anchor = None;
        true
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum WorktreeModalMode {
    List,
    ConfirmUnsavedSwitch {
        target_path: PathBuf,
    },
    ConfirmDelete {
        target: WorktreeEntry,
        force: bool,
        delete_branch: bool,
    },
}

pub struct HistoryLoadSnapshot {
    pub generation: u64,
    pub entries: Vec<HistoryEntry>,
    pub has_more: bool,
    pub branch_commit_count: usize,
    pub reset_selected: bool,
    pub branch_only_empty_hint: bool,
}

#[derive(Clone, Debug)]
pub struct WorktreeModalState {
    pub entries: Vec<WorktreeEntry>,
    pub selected: usize,
    pub query: String,
    pub mode: WorktreeModalMode,
    pub error: Option<String>,
}

impl WorktreeModalState {
    pub fn filtered_entries(&self) -> Vec<&WorktreeEntry> {
        let q = self.query.trim().to_lowercase();
        if q.is_empty() {
            return self.entries.iter().collect();
        }
        self.entries
            .iter()
            .filter(|e| {
                e.branch.to_lowercase().contains(&q)
                    || e.path.to_string_lossy().to_lowercase().contains(&q)
            })
            .collect()
    }

    pub fn selected_entry(&self) -> Option<&WorktreeEntry> {
        let filtered = self.filtered_entries();
        if filtered.is_empty() {
            None
        } else {
            filtered.get(self.selected.min(filtered.len() - 1)).copied()
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ProjectEntry {
    pub raw_path: String,
    pub path: PathBuf,
    pub name: String,
    pub modified: Option<std::time::SystemTime>,
    pub is_current: bool,
    pub is_last: bool,
    pub exists: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum AgentQueueDeleteTarget {
    Selected { index: usize, preview: String },
    All(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BranchDiffFocus {
    Files,
    Diff,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum BranchDiffModalMode {
    View,
    SelectTarget {
        query: String,
        branches: Vec<String>,
        selected: usize,
    },
}

#[derive(Clone, Debug)]
pub struct CommitDetailModalState {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub branch: String,
    pub message: String,
    pub wrap: bool,
    pub scroll_y: u16,
    pub scroll_x: u16,
    pub max_scroll_y: u16,
    pub max_scroll_x: u16,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MarkdownPreviewSource {
    WorkingTree,
    Commit { hash: String },
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MarkdownPreviewPrompt {
    None,
    Search,
    GotoLine,
    OpenLink {
        url: String,
        local_md_path: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownLinkSpan {
    pub start_col: usize,
    pub end_col: usize,
    pub url: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarkdownPreviewFocus {
    Files,
    Summary,
    Content,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownHeading {
    pub level: usize,
    pub title: String,
    pub line_index: usize,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ProjectModalMode {
    List,
    ConfirmUnsavedSwitch { target_path: PathBuf },
    ConfirmDelete { entry: ProjectEntry },
}

#[derive(Clone, Debug)]
pub struct ProjectModalState {
    pub entries: Vec<ProjectEntry>,
    pub query: String,
    pub selected: usize,
    pub mode: ProjectModalMode,
    pub error: Option<String>,
    pub status: Option<String>,
    pub is_recents: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TerminalCommandsModalMode {
    List,
    Form {
        editing_index: Option<usize>,
        command: String,
        command_cursor: usize,
        alias: String,
        alias_cursor: usize,
        focus_alias: bool,
    },
    ConfirmDelete {
        index: usize,
        name: String,
        command: String,
    },
}

#[derive(Clone, Debug)]
pub struct TerminalCommandsModalState {
    pub query: String,
    pub selected: usize,
    pub mode: TerminalCommandsModalMode,
    pub error: Option<String>,
    pub status: Option<String>,
}

pub fn filtered_terminal_commands<'a>(
    commands: &'a [TerminalCommand],
    query: &str,
) -> Vec<(usize, &'a TerminalCommand)> {
    let q = query.trim().to_lowercase();
    commands
        .iter()
        .enumerate()
        .filter(|(_, cmd)| {
            q.is_empty()
                || cmd.name.to_lowercase().contains(&q)
                || cmd.command.to_lowercase().contains(&q)
        })
        .collect()
}

pub struct PendingAgentQueueSend {
    pub text: String,
    pub submit: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StatusHintAction {
    SetAgentAutoLaunch,
    AddProject,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct UpdateModalState {
    pub current_version: String,
    pub latest_version: String,
    pub release_url: String,
    pub update_command: String,
    pub install_path: Option<String>,
}

pub type GitTagResult = Result<(String, Option<String>), String>;
