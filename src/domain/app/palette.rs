//! Contextual command palette resolution and execution on `App`.

#[allow(unused_imports)]
use super::*;

impl App {
    pub fn contextual_palette_shortcut(&self, action: PaletteAction, fallback: &str) -> String {
        let local_shortcut_active = match action {
            PaletteAction::RevertSelectedFile | PaletteAction::RevertAllChanges => {
                self.focus == Focus::Files
            }
            PaletteAction::EditSelected
            | PaletteAction::PreviewMarkdown
            | PaletteAction::OpenSelectedInApp
            | PaletteAction::OpenFolder => {
                matches!(self.focus, Focus::Files | Focus::Diff)
            }
            PaletteAction::ToggleDiffWrap => self.focus == Focus::Diff,
            PaletteAction::CopyCommitHash
            | PaletteAction::OpenCommitInBrowser
            | PaletteAction::OpenRepoInBrowser
            | PaletteAction::ToggleHistoryBranchOnly
            | PaletteAction::CommitDiffPreview
            | PaletteAction::CommitCompareWorkingTree
            | PaletteAction::ViewCommitMessage
            | PaletteAction::SoftResetCommit
            | PaletteAction::HardResetCommit
            | PaletteAction::TagCommit => self.focus == Focus::History,
            PaletteAction::ReloadSshHosts => {
                self.focus == Focus::RemoteTerm
                    && self.remote_term_state == RemoteTermState::Selecting
            }
            PaletteAction::ToggleTermMaximize => {
                matches!(self.focus, Focus::Term | Focus::RemoteTerm)
            }
            PaletteAction::ToggleAgentPassthrough => self.focus == Focus::Agent,
            PaletteAction::SetAgentAutoLaunch => {
                self.agent_active_launcher.is_some()
                    && self.active_status_hint() == Some(StatusHintAction::SetAgentAutoLaunch)
            }
            PaletteAction::ProjectAddCurrent => {
                self.active_status_hint() == Some(StatusHintAction::AddProject)
            }
            PaletteAction::LaunchSelectedAgent
            | PaletteAction::LaunchSelectedAgentNew
            | PaletteAction::LaunchSelectedAgentResume => {
                self.focus == Focus::Agent
                    && self.agent_active_launcher.is_none()
                    && !self.settings.agent_launchers.is_empty()
            }
            PaletteAction::AgentQueueAdd
            | PaletteAction::AgentQueueEdit
            | PaletteAction::AgentQueueInsert
            | PaletteAction::AgentQueueSend
            | PaletteAction::AgentQueueCopy
            | PaletteAction::AgentQueueRemove
            | PaletteAction::AgentQueueClear
            | PaletteAction::AgentQueueMoveUp
            | PaletteAction::AgentQueueMoveDown => self.focus == Focus::AgentQueue,
            _ => true,
        };
        if local_shortcut_active {
            self.settings.shortcuts.palette_shortcut(action, fallback)
        } else {
            String::new()
        }
    }

    pub fn current_palette_context(&self) -> PaletteContext {
        if let Some(ref modal) = self.worktree_modal {
            return match &modal.mode {
                WorktreeModalMode::List => PaletteContext::WorktreeList,
                WorktreeModalMode::ConfirmDelete { .. } => PaletteContext::WorktreeConfirmDelete,
                WorktreeModalMode::ConfirmUnsavedSwitch { .. } => {
                    PaletteContext::WorktreeConfirmUnsavedSwitch
                }
            };
        }
        if let Some(ref modal) = self.terminal_commands_modal {
            return match &modal.mode {
                TerminalCommandsModalMode::List => PaletteContext::TerminalCommandsList,
                TerminalCommandsModalMode::Form { .. } => PaletteContext::TerminalCommandsForm,
                TerminalCommandsModalMode::ConfirmDelete { .. } => {
                    PaletteContext::TerminalCommandsConfirmDelete
                }
            };
        }
        if self.markdown_preview_modal.is_some() {
            return PaletteContext::MarkdownPreview;
        }
        if let Some(ref modal) = self.branch_diff_modal {
            return match &modal.mode {
                BranchDiffModalMode::View => PaletteContext::BranchDiffView,
                BranchDiffModalMode::SelectTarget { .. } => PaletteContext::BranchDiffSelectTarget,
            };
        }
        if let Some(ref modal) = self.project_modal {
            return match &modal.mode {
                ProjectModalMode::List => PaletteContext::ProjectList,
                ProjectModalMode::ConfirmUnsavedSwitch { .. } => {
                    PaletteContext::ProjectConfirmUnsavedSwitch
                }
                ProjectModalMode::ConfirmDelete { .. } => PaletteContext::ProjectConfirmDelete,
            };
        }
        if self.editing_file.is_some() {
            if self.editor_prompt == EditorPrompt::ConfirmSave {
                return PaletteContext::EditorConfirmSave;
            }
            return PaletteContext::Editor;
        }
        if self.commit_popup {
            return PaletteContext::CommitPopup;
        }
        if self.confirm_revert.is_some() {
            return PaletteContext::ConfirmRevert;
        }
        if self.confirm_push.is_some() {
            return PaletteContext::ConfirmPush;
        }
        if self.confirm_history_reset.is_some() {
            return PaletteContext::ConfirmHistoryReset;
        }
        if self.tag_modal.is_some() {
            return PaletteContext::TagModal;
        }
        if self.confirm_agent_queue_delete.is_some() {
            return PaletteContext::ConfirmAgentQueueDelete;
        }
        PaletteContext::Global
    }

    pub fn context_palette_entries(&self) -> Vec<PaletteEntry> {
        let ctx = self.current_palette_context();
        let mut entries = self.raw_context_palette_entries();
        if let Some(&last_action) = self.palette_last_by_context.get(&ctx)
            && let Some(pos) = entries.iter().position(|e| e.action == last_action)
        {
            let mut last_entry = entries.remove(pos);
            last_entry.is_last = true;
            entries.insert(0, last_entry);
        }
        entries
    }

    pub fn raw_context_palette_entries(&self) -> Vec<PaletteEntry> {
        let make_entry = |label: &str, shortcut: &str, action: PaletteAction| PaletteEntry {
            label: label.to_string(),
            shortcut: shortcut.to_string(),
            action,
            is_last: false,
        };

        // 1. If a modal is open, show ONLY that modal's specific actions
        if let Some(ref modal) = self.worktree_modal {
            return match &modal.mode {
                WorktreeModalMode::List => vec![
                    make_entry(
                        "Worktree: Switch in Current Window",
                        "Enter",
                        PaletteAction::WorktreeSwitchCurrent,
                    ),
                    make_entry(
                        "Worktree: Open in New Window",
                        "Ctrl+O",
                        PaletteAction::WorktreeOpenNewWindow,
                    ),
                    make_entry(
                        "Worktree: Delete Selected",
                        "Ctrl+D, Del",
                        PaletteAction::WorktreeDeleteSelected,
                    ),
                    make_entry(
                        "Worktree: Refresh List",
                        "Ctrl+R",
                        PaletteAction::WorktreeRefresh,
                    ),
                    make_entry("Worktree: Close", "Esc", PaletteAction::WorktreeClose),
                ],
                WorktreeModalMode::ConfirmDelete {
                    target,
                    force,
                    delete_branch,
                } => {
                    let mut out = vec![
                        make_entry(
                            "Worktree: Confirm Delete",
                            "y, Enter",
                            PaletteAction::WorktreeConfirmDelete,
                        ),
                        make_entry(
                            &format!(
                                "Worktree: Toggle Force (--force: {})",
                                if *force { "ON" } else { "OFF" }
                            ),
                            "f",
                            PaletteAction::WorktreeToggleForce,
                        ),
                    ];
                    if target.branch_ref.is_some() {
                        out.push(make_entry(
                            &format!(
                                "Worktree: Toggle Delete Branch ({})",
                                if *delete_branch { "ON" } else { "OFF" }
                            ),
                            "b",
                            PaletteAction::WorktreeToggleDeleteBranch,
                        ));
                    }
                    out.push(make_entry(
                        "Worktree: Cancel Delete",
                        "n, Esc",
                        PaletteAction::WorktreeCancelSubmode,
                    ));
                    out
                }
                WorktreeModalMode::ConfirmUnsavedSwitch { .. } => vec![
                    make_entry(
                        "Worktree: Save & Switch",
                        "s",
                        PaletteAction::WorktreeSaveAndSwitch,
                    ),
                    make_entry(
                        "Worktree: Discard & Switch",
                        "d",
                        PaletteAction::WorktreeDiscardAndSwitch,
                    ),
                    make_entry(
                        "Worktree: Cancel Switch",
                        "Esc",
                        PaletteAction::WorktreeCancelSubmode,
                    ),
                ],
            };
        }

        if let Some(ref modal) = self.terminal_commands_modal {
            return match &modal.mode {
                TerminalCommandsModalMode::List => vec![
                    make_entry(
                        "Terminal Command: Run in Local Terminal",
                        "Enter",
                        PaletteAction::TerminalCommandRunSelected,
                    ),
                    make_entry(
                        "Terminal Command: Add Favorite",
                        "Ctrl+A",
                        PaletteAction::TerminalCommandAdd,
                    ),
                    make_entry(
                        "Terminal Command: Edit Selected",
                        "Ctrl+E",
                        PaletteAction::TerminalCommandEditSelected,
                    ),
                    make_entry(
                        "Terminal Command: Delete Selected",
                        "Del, Ctrl+D",
                        PaletteAction::TerminalCommandDeleteSelected,
                    ),
                    make_entry(
                        "Terminal Command: Move Up",
                        "Shift+Up",
                        PaletteAction::TerminalCommandMoveUp,
                    ),
                    make_entry(
                        "Terminal Command: Move Down",
                        "Shift+Down",
                        PaletteAction::TerminalCommandMoveDown,
                    ),
                    make_entry(
                        "Terminal Command: Close",
                        "Esc",
                        PaletteAction::TerminalCommandClose,
                    ),
                ],
                TerminalCommandsModalMode::Form { .. } => vec![make_entry(
                    "Terminal Command: Cancel Form",
                    "Esc",
                    PaletteAction::TerminalCommandClose,
                )],
                TerminalCommandsModalMode::ConfirmDelete { .. } => vec![
                    make_entry(
                        "Terminal Command: Confirm Delete",
                        "y, Enter",
                        PaletteAction::TerminalCommandConfirmDelete,
                    ),
                    make_entry(
                        "Terminal Command: Cancel Delete",
                        "n, Esc",
                        PaletteAction::TerminalCommandCancelSubmode,
                    ),
                ],
            };
        }

        if let Some(ref modal) = self.markdown_preview_modal {
            let mut entries = Vec::new();
            if modal.is_editable() {
                entries.push(make_entry(
                    "Markdown Preview: Edit File",
                    "e",
                    PaletteAction::MarkdownPreviewEdit,
                ));
                entries.push(make_entry(
                    "Markdown Preview: Open in App",
                    "o",
                    PaletteAction::MarkdownPreviewOpenInApp,
                ));
            }
            entries.push(make_entry(
                "Markdown Preview: Find",
                "Ctrl+F",
                PaletteAction::MarkdownPreviewFind,
            ));
            entries.push(make_entry(
                "Markdown Preview: Find Next",
                "F3, Ctrl+N",
                PaletteAction::MarkdownPreviewFindNext,
            ));
            entries.push(make_entry(
                "Markdown Preview: Go to Line",
                "Ctrl+G",
                PaletteAction::MarkdownPreviewGotoLine,
            ));
            entries.push(make_entry(
                &format!(
                    "Markdown Preview: Toggle Summary ({})",
                    if modal.show_summary { "ON" } else { "OFF" }
                ),
                "s",
                PaletteAction::MarkdownPreviewToggleSummary,
            ));
            if modal.has_files_pane() || modal.show_summary {
                let label = match (modal.has_files_pane(), modal.show_summary) {
                    (true, true) => "Markdown Preview: Switch Pane (Files / Summary / Preview)",
                    (true, false) => "Markdown Preview: Switch Pane (Files / Preview)",
                    (false, true) => "Markdown Preview: Switch Pane (Summary / Preview)",
                    (false, false) => unreachable!(),
                };
                entries.push(make_entry(
                    label,
                    "Tab",
                    PaletteAction::MarkdownPreviewToggleFocus,
                ));
            }
            entries.push(make_entry(
                &format!(
                    "Markdown Preview: Links ({})",
                    if modal.show_link_urls { "URL" } else { "Text" }
                ),
                "u",
                PaletteAction::MarkdownPreviewToggleLinkUrls,
            ));
            entries.push(make_entry(
                &format!(
                    "Markdown Preview: Toggle Wrap ({})",
                    if modal.wrap { "ON" } else { "OFF" }
                ),
                "w",
                PaletteAction::MarkdownPreviewToggleWrap,
            ));
            entries.push(make_entry(
                "Markdown Preview: Close",
                "Esc, q",
                PaletteAction::MarkdownPreviewClose,
            ));
            return entries;
        }

        if let Some(ref modal) = self.branch_diff_modal {
            return match &modal.mode {
                BranchDiffModalMode::View => {
                    let mut entries = Vec::new();
                    if modal
                        .selected_entry()
                        .is_some_and(|e| is_markdown_path(&e.path))
                    {
                        let prefix = match modal.source {
                            DiffPreviewSource::BranchVsTarget => "Branch Diff",
                            DiffPreviewSource::CommitVsParent { .. }
                            | DiffPreviewSource::CommitVsWorkingTree { .. } => "Commit Diff",
                        };
                        entries.push(make_entry(
                            &format!("{prefix}: Preview Markdown (.md)"),
                            "p",
                            PaletteAction::BranchDiffPreviewMarkdown,
                        ));
                    }
                    if modal.source == DiffPreviewSource::BranchVsTarget {
                        entries.push(make_entry(
                            "Branch Diff: Change Target Branch",
                            "t, Ctrl+T",
                            PaletteAction::BranchDiffChangeTarget,
                        ));
                    }
                    let prefix = match modal.source {
                        DiffPreviewSource::BranchVsTarget => "Branch Diff",
                        DiffPreviewSource::CommitVsParent { .. }
                        | DiffPreviewSource::CommitVsWorkingTree { .. } => "Commit Diff",
                    };
                    entries.push(make_entry(
                        &format!("{prefix}: Refresh"),
                        "r, Ctrl+R",
                        PaletteAction::BranchDiffRefresh,
                    ));
                    entries.push(make_entry(
                        &format!("{prefix}: Switch Pane (Files / Diff)"),
                        "Tab",
                        PaletteAction::BranchDiffToggleFocus,
                    ));
                    entries.push(make_entry(
                        &format!(
                            "{prefix}: Toggle Wrap ({})",
                            if modal.diff_wrap { "ON" } else { "OFF" }
                        ),
                        "w",
                        PaletteAction::BranchDiffToggleWrap,
                    ));
                    entries.push(make_entry(
                        &format!("{prefix}: Close"),
                        "Esc, q",
                        PaletteAction::BranchDiffClose,
                    ));
                    entries
                }
                BranchDiffModalMode::SelectTarget { .. } => vec![
                    make_entry(
                        "Branch Diff: Select Target Branch",
                        "Enter",
                        PaletteAction::BranchDiffTargetConfirm,
                    ),
                    make_entry(
                        "Branch Diff: Back to Diff",
                        "Esc",
                        PaletteAction::BranchDiffTargetCancel,
                    ),
                ],
            };
        }

        if let Some(ref modal) = self.project_modal {
            return match &modal.mode {
                ProjectModalMode::List => {
                    let mut entries = vec![make_entry(
                        "Project: Switch to Selected",
                        "Enter",
                        PaletteAction::ProjectSwitchCurrent,
                    )];
                    if !self.is_path_in_projects(&self.current_project_root()) {
                        entries.push(make_entry(
                            "Project: Add Current Path",
                            "Ctrl+A",
                            PaletteAction::ProjectAddCurrent,
                        ));
                    }
                    entries.push(make_entry(
                        "Project: Delete Selected",
                        "Del, Backspace, Ctrl+D",
                        PaletteAction::ProjectDeleteSelected,
                    ));
                    entries.push(make_entry(
                        "Project: Close",
                        "Esc",
                        PaletteAction::ProjectClose,
                    ));
                    entries
                }
                ProjectModalMode::ConfirmUnsavedSwitch { .. } => vec![
                    make_entry(
                        "Project: Save & Switch",
                        "s",
                        PaletteAction::ProjectSaveAndSwitch,
                    ),
                    make_entry(
                        "Project: Discard & Switch",
                        "d",
                        PaletteAction::ProjectDiscardAndSwitch,
                    ),
                    make_entry(
                        "Project: Cancel Switch",
                        "Esc",
                        PaletteAction::ProjectCancelSubmode,
                    ),
                ],
                ProjectModalMode::ConfirmDelete { .. } => vec![
                    make_entry(
                        "Project: Confirm Delete",
                        "y, Enter",
                        PaletteAction::ProjectConfirmDelete,
                    ),
                    make_entry(
                        "Project: Cancel Delete",
                        "n, Esc",
                        PaletteAction::ProjectCancelSubmode,
                    ),
                ],
            };
        }

        if self.editing_file.is_some() {
            if self.editor_prompt == EditorPrompt::ConfirmSave {
                return vec![
                    make_entry(
                        "Editor: Save & Close",
                        "y",
                        PaletteAction::EditorSaveAndClose,
                    ),
                    make_entry(
                        "Editor: Discard Changes & Close",
                        "n",
                        PaletteAction::EditorDiscardAndClose,
                    ),
                    make_entry(
                        "Editor: Continue Editing",
                        "Esc",
                        PaletteAction::EditorCancelPrompt,
                    ),
                ];
            }
            return vec![
                make_entry(
                    "Editor: Save & Close",
                    "Ctrl+S",
                    PaletteAction::EditorSaveAndClose,
                ),
                make_entry("Editor: Find", "Ctrl+F", PaletteAction::EditorFind),
                make_entry(
                    "Editor: Find Next",
                    "F3, Ctrl+N",
                    PaletteAction::EditorFindNext,
                ),
                make_entry(
                    "Editor: Go to Line",
                    "Ctrl+G",
                    PaletteAction::EditorGotoLine,
                ),
                make_entry("Editor: Close", "Esc", PaletteAction::EditorClose),
            ];
        }

        if self.commit_popup {
            return vec![
                make_entry(
                    "Commit: Confirm Commit",
                    "Enter",
                    PaletteAction::CommitConfirm,
                ),
                make_entry(
                    "Commit: Toggle Push After Commit",
                    "F8",
                    PaletteAction::CommitTogglePush,
                ),
                make_entry("Commit: Cancel", "Esc", PaletteAction::CommitCancel),
            ];
        }

        if self.confirm_revert.is_some() {
            return vec![
                make_entry("Revert: Confirm", "y, Enter", PaletteAction::RevertConfirm),
                make_entry("Revert: Cancel", "n, Esc", PaletteAction::RevertCancel),
            ];
        }

        if self.confirm_push.is_some() {
            return vec![
                make_entry("Push: Confirm", "y, Enter", PaletteAction::PushConfirm),
                make_entry(
                    "Push: Toggle Force (--force-with-lease)",
                    "F8",
                    PaletteAction::PushToggleForce,
                ),
                make_entry("Push: Cancel", "n, Esc", PaletteAction::PushCancel),
            ];
        }

        if self.confirm_history_reset.is_some() {
            return vec![
                make_entry(
                    "Reset: Confirm",
                    "y, Enter",
                    PaletteAction::HistoryResetConfirm,
                ),
                make_entry("Reset: Cancel", "n, Esc", PaletteAction::HistoryResetCancel),
            ];
        }

        if self.tag_modal.is_some() {
            return vec![
                make_entry("Tag: Confirm", "Enter", PaletteAction::TagConfirm),
                make_entry("Tag: Toggle Push Tag", "F8", PaletteAction::TagTogglePush),
                make_entry("Tag: Cancel", "Esc", PaletteAction::TagCancel),
            ];
        }

        if self.confirm_agent_queue_delete.is_some() {
            return vec![
                make_entry(
                    "Agent Queue: Confirm Delete",
                    "y, Enter",
                    PaletteAction::AgentQueueDeleteConfirm,
                ),
                make_entry(
                    "Agent Queue: Cancel Delete",
                    "n, Esc",
                    PaletteAction::AgentQueueDeleteCancel,
                ),
            ];
        }

        // 2. No modal open: prioritize active panel's specific actions at the top
        let priority_actions: &[PaletteAction] = match self.focus {
            Focus::Files => &[
                PaletteAction::EditSelected,
                PaletteAction::OpenSelectedInApp,
                PaletteAction::OpenFolder,
                PaletteAction::RevertSelectedFile,
                PaletteAction::RevertAllChanges,
                PaletteAction::BranchDiffPreview,
                PaletteAction::PreviewMarkdown,
                PaletteAction::PreviewReadme,
                PaletteAction::BrowseMarkdownFiles,
            ],
            Focus::History => &[
                PaletteAction::CopyCommitHash,
                PaletteAction::OpenCommitInBrowser,
                PaletteAction::ToggleHistoryBranchOnly,
                PaletteAction::OpenRepoInBrowser,
                PaletteAction::CommitDiffPreview,
                PaletteAction::CommitCompareWorkingTree,
                PaletteAction::BranchDiffPreview,
                PaletteAction::ViewCommitMessage,
                PaletteAction::SoftResetCommit,
                PaletteAction::HardResetCommit,
                PaletteAction::TagCommit,
            ],
            Focus::Diff => &[
                PaletteAction::EditSelected,
                PaletteAction::OpenSelectedInApp,
                PaletteAction::ToggleDiffWrap,
                PaletteAction::PreviewMarkdown,
                PaletteAction::OpenFolder,
                PaletteAction::BranchDiffPreview,
            ],
            Focus::Agent => &[
                PaletteAction::LaunchSelectedAgent,
                PaletteAction::LaunchSelectedAgentNew,
                PaletteAction::LaunchSelectedAgentResume,
                PaletteAction::StopAgent,
                PaletteAction::SetAgentAutoLaunch,
                PaletteAction::ToggleAgentPassthrough,
                PaletteAction::AgentQueueAdd,
                PaletteAction::AgentQueueInsert,
                PaletteAction::AgentQueueSend,
                PaletteAction::AgentQueueCopy,
                PaletteAction::ToggleAgentPanel,
                PaletteAction::ToggleAgentPosition,
            ],
            Focus::AgentQueue => &[
                PaletteAction::AgentQueueAdd,
                PaletteAction::AgentQueueInsert,
                PaletteAction::AgentQueueSend,
                PaletteAction::AgentQueueCopy,
                PaletteAction::AgentQueueEdit,
                PaletteAction::AgentQueueRemove,
                PaletteAction::AgentQueueMoveUp,
                PaletteAction::AgentQueueMoveDown,
                PaletteAction::AgentQueueClear,
                PaletteAction::ToggleAgentPanel,
                PaletteAction::ToggleAgentPosition,
            ],
            Focus::Term => &[
                PaletteAction::TerminalCommands,
                PaletteAction::OpenExternalTerminal,
                PaletteAction::ToggleTermMaximize,
                PaletteAction::FocusRemoteTerm,
            ],
            Focus::RemoteTerm => match self.remote_term_state {
                RemoteTermState::Local => &[
                    PaletteAction::BackToRemoteList,
                    PaletteAction::ToggleTermMaximize,
                    PaletteAction::FocusTerm,
                ],
                RemoteTermState::Selecting => &[
                    PaletteAction::ReloadSshHosts,
                    PaletteAction::ToggleTermMaximize,
                    PaletteAction::FocusTerm,
                ],
                _ => &[
                    PaletteAction::ToggleTermMaximize,
                    PaletteAction::DisconnectRemoteTerm,
                    PaletteAction::FocusTerm,
                ],
            },
        };

        let to_entry = |item: &PaletteItem| PaletteEntry {
            label: item.label.to_string(),
            shortcut: self.contextual_palette_shortcut(item.action, item.shortcut),
            action: item.action,
            is_last: false,
        };

        let mut entries =
            Vec::with_capacity(PALETTE_ITEMS.len() + self.settings.terminal_commands.len().min(10));
        if matches!(self.focus, Focus::Term | Focus::RemoteTerm) {
            for (idx, cmd) in self.settings.terminal_commands.iter().take(10).enumerate() {
                entries.push(make_entry(
                    &format!("Terminal: {}", cmd.name),
                    &idx.to_string(),
                    PaletteAction::RunTerminalCommand(idx),
                ));
            }
        }
        let in_git_repo = self.in_git_repo;
        let has_history = !self.history.is_empty();
        let agent_running = self.agent_active_launcher.is_some();
        let has_queue_items = !self.agent_queue.is_empty();
        let can_reorder_queue = self.agent_queue.len() > 1;
        let has_modified_files = !self.files.is_empty();
        let selected_is_md = self.selected_file_is_markdown();
        let current_in_projects = self.is_path_in_projects(&self.current_project_root());
        let is_visible = |action: PaletteAction| -> bool {
            match action {
                PaletteAction::CommitAll => in_git_repo && has_modified_files,
                PaletteAction::GitPush
                | PaletteAction::GitPull
                | PaletteAction::GitRefresh
                | PaletteAction::ToggleDiffWrap
                | PaletteAction::Worktrees
                | PaletteAction::OpenRepoInBrowser
                | PaletteAction::ToggleHistoryBranchOnly
                | PaletteAction::BranchDiffPreview => in_git_repo,
                PaletteAction::CopyCommitHash
                | PaletteAction::OpenCommitInBrowser
                | PaletteAction::CommitDiffPreview
                | PaletteAction::CommitCompareWorkingTree
                | PaletteAction::ViewCommitMessage
                | PaletteAction::SoftResetCommit
                | PaletteAction::HardResetCommit
                | PaletteAction::TagCommit => in_git_repo && has_history,
                PaletteAction::LaunchSelectedAgent
                | PaletteAction::LaunchSelectedAgentNew
                | PaletteAction::LaunchSelectedAgentResume => !agent_running,
                PaletteAction::StopAgent | PaletteAction::SetAgentAutoLaunch => agent_running,
                PaletteAction::AgentQueueInsert | PaletteAction::AgentQueueSend => {
                    agent_running && has_queue_items
                }
                PaletteAction::AgentQueueEdit
                | PaletteAction::AgentQueueCopy
                | PaletteAction::AgentQueueRemove
                | PaletteAction::AgentQueueClear => has_queue_items,
                PaletteAction::AgentQueueMoveUp | PaletteAction::AgentQueueMoveDown => {
                    can_reorder_queue
                }
                PaletteAction::ToggleAgentPassthrough => agent_running || self.agent_passthrough,
                PaletteAction::ToggleTermMaximize => {
                    matches!(self.focus, Focus::Term | Focus::RemoteTerm)
                }
                PaletteAction::DisconnectRemoteTerm => matches!(
                    self.remote_term_state,
                    RemoteTermState::Connected { .. } | RemoteTermState::Exited { .. }
                ),
                PaletteAction::BackToRemoteList => {
                    matches!(self.remote_term_state, RemoteTermState::Local)
                }
                PaletteAction::ReloadSshHosts => {
                    matches!(self.remote_term_state, RemoteTermState::Selecting)
                }
                PaletteAction::EditSelected | PaletteAction::OpenSelectedInApp => {
                    has_modified_files
                }
                PaletteAction::RevertSelectedFile | PaletteAction::RevertAllChanges => {
                    in_git_repo && has_modified_files
                }
                PaletteAction::PreviewMarkdown => selected_is_md,
                PaletteAction::ProjectAddCurrent => !current_in_projects,
                _ => true,
            }
        };
        for &prio in priority_actions {
            if is_visible(prio)
                && let Some(item) = PALETTE_ITEMS.iter().find(|i| i.action == prio)
            {
                entries.push(to_entry(item));
            }
        }
        for item in PALETTE_ITEMS {
            if is_visible(item.action) && !priority_actions.contains(&item.action) {
                entries.push(to_entry(item));
            }
        }
        entries
    }

    pub fn filtered_context_palette_entries(&self) -> Vec<PaletteEntry> {
        let entries = self.context_palette_entries();
        let q = self.palette_query.trim().to_lowercase();
        if q.is_empty() {
            return entries;
        }
        entries
            .into_iter()
            .filter(|entry| entry.label.to_lowercase().contains(&q))
            .collect()
    }

    pub fn toggle_term_maximize(&mut self) {
        if !matches!(self.focus, Focus::Term | Focus::RemoteTerm) {
            return;
        }
        match self.terminal_maximized {
            TerminalMaximized::None => {
                if self.focus == Focus::RemoteTerm {
                    self.terminal_maximized = TerminalMaximized::Remote;
                    self.status_msg = "Remote terminal maximized".into();
                } else {
                    self.terminal_maximized = TerminalMaximized::Local;
                    self.status_msg = "Local terminal maximized".into();
                }
            }
            TerminalMaximized::Local | TerminalMaximized::Remote => {
                self.terminal_maximized = TerminalMaximized::None;
                self.status_msg = "Terminal split restored".into();
            }
        }
        self.persist_terminal_maximized();
    }

    pub fn toggle_panel_zoom(&mut self) {
        if self.resize_mode {
            self.resize_mode = false;
            self.resize_mode_changed = false;
        }
        self.resize_persist_prompt = false;
        if let Some(zoomed) = self.zoomed_panel.take() {
            self.status_msg = format!("{} unzoomed (layout restored)", zoomed.display_name());
        } else {
            let target = self.focus;
            self.zoomed_panel = Some(target);
            let key = self.settings.shortcuts.toggle_panel_zoom.primary_display();
            if key.is_empty() {
                self.status_msg = format!("{} zoomed 100%", target.display_name());
            } else {
                self.status_msg =
                    format!("{} zoomed 100% ({key} to restore)", target.display_name());
            }
        }
    }

    pub fn resize_mode_status_msg(&self) -> String {
        let mut msg = format!(
            "Resize [{}]: Top {}% · Sidebar {}% · Files {}%",
            self.focus.display_name(),
            self.settings.top_height_percent,
            self.settings.sidebar_width_percent,
            self.settings.files_height_percent,
        );
        if self.agent_panel_open {
            msg.push_str(&format!(
                " · Agent {}%",
                self.effective_agent_panel_width_percent()
            ));
        }
        msg
    }

    pub fn enter_resize_mode(&mut self) {
        self.zoomed_panel = None;
        self.resize_persist_prompt = false;
        self.resize_mode = true;
        self.resize_mode_changed = false;
        self.status_msg = self.resize_mode_status_msg();
    }

    pub fn exit_resize_mode(&mut self) {
        if !self.resize_mode {
            return;
        }
        self.resize_mode = false;
        if self.resize_mode_changed {
            self.resize_mode_changed = false;
            self.resize_persist_prompt = true;
            self.status_msg = "Resize mode exited".into();
        } else {
            self.status_msg = "Resize mode exited".into();
        }
    }

    pub fn confirm_resize_persist(&mut self, save: bool) {
        self.resize_persist_prompt = false;
        if save {
            self.save_layout();
        } else {
            self.status_msg =
                "Layout kept for current session (run Layout: Save to persist)".into();
        }
    }

    pub fn resize_active_panel(&mut self, dx: i16, dy: i16, fine: bool) {
        let step: i16 = if fine { 1 } else { 5 };
        let mut changed = false;
        let apply = |val: &mut u16, delta: i16| -> bool {
            let prev = *val;
            let next = (*val as i16 + delta).clamp(20, 80) as u16;
            *val = next;
            next != prev
        };
        let adjust_agent_width = |app: &mut Self, delta: i16| -> bool {
            let cur = app.effective_agent_panel_width_percent();
            let next = (cur as i16 + delta).clamp(20, 80) as u16;
            let did_change = next != cur || app.settings.agent_panel_width_percent != next;
            app.settings.agent_panel_width_percent = next;
            if let Some(idx) = app.agent_active_launcher
                && let Some(launcher) = app.settings.agent_launchers.get_mut(idx)
                && launcher.width_percent.is_some()
            {
                launcher.width_percent = Some(next);
            }
            did_change
        };

        if dx != 0 {
            let delta = dx * step;
            match self.focus {
                Focus::Files | Focus::History | Focus::Diff => {
                    changed |= apply(&mut self.settings.sidebar_width_percent, delta);
                }
                Focus::Agent | Focus::AgentQueue => {
                    let dir = match self.settings.agent_panel_position {
                        AgentPanelPosition::Right => -delta,
                        AgentPanelPosition::Left => delta,
                    };
                    changed |= adjust_agent_width(self, dir);
                }
                Focus::Term | Focus::RemoteTerm => {
                    if self.agent_panel_open {
                        let dir = match self.settings.agent_panel_position {
                            AgentPanelPosition::Right => -delta,
                            AgentPanelPosition::Left => delta,
                        };
                        changed |= adjust_agent_width(self, dir);
                    } else {
                        changed |= apply(&mut self.settings.sidebar_width_percent, delta);
                    }
                }
            }
        }

        if dy != 0 {
            let delta = dy * step;
            match self.focus {
                Focus::Files | Focus::History => {
                    changed |= apply(&mut self.settings.files_height_percent, delta);
                }
                Focus::Diff
                | Focus::Term
                | Focus::RemoteTerm
                | Focus::Agent
                | Focus::AgentQueue => {
                    changed |= apply(&mut self.settings.top_height_percent, delta);
                }
            }
        }

        if changed {
            self.resize_mode_changed = true;
        }
        self.status_msg = self.resize_mode_status_msg();
    }

    pub fn save_layout(&mut self) {
        let top = self.settings.top_height_percent.to_string();
        let sidebar = self.settings.sidebar_width_percent.to_string();
        let files = self.settings.files_height_percent.to_string();
        let agent = self.effective_agent_panel_width_percent();
        self.settings.agent_panel_width_percent = agent;
        let agent_str = agent.to_string();
        self.persist_settings_value("top_height_percent", &top);
        self.persist_settings_value("sidebar_width_percent", &sidebar);
        self.persist_settings_value("files_height_percent", &files);
        self.persist_settings_value("agent_panel_width_percent", &agent_str);
        let target = if self.is_global_settings_file_path(&self.settings_path) {
            "settings.json"
        } else {
            ".micro-ide/settings.json"
        };
        self.status_msg = format!(
            "Layout saved ({target}): Top {top}% · Sidebar {sidebar}% · Files {files}% · Agent {agent_str}%"
        );
    }

    pub fn reset_layout(&mut self) {
        let defaults = Settings::default();
        self.settings.top_height_percent = defaults.top_height_percent;
        self.settings.sidebar_width_percent = defaults.sidebar_width_percent;
        self.settings.files_height_percent = defaults.files_height_percent;
        self.settings.agent_panel_width_percent = defaults.agent_panel_width_percent;
        if let Some(idx) = self.agent_active_launcher
            && let Some(launcher) = self.settings.agent_launchers.get_mut(idx)
            && launcher.width_percent.is_some()
        {
            launcher.width_percent = None;
        }
        self.zoomed_panel = None;
        if self.resize_mode {
            self.resize_mode_changed = true;
            self.status_msg = self.resize_mode_status_msg();
        } else {
            self.status_msg = "Layout reset to defaults (run Layout: Save to persist)".into();
        }
    }

    pub fn focus_local_term(&mut self) {
        if self.terminal_maximized == TerminalMaximized::Remote {
            self.terminal_maximized = TerminalMaximized::None;
            self.persist_terminal_maximized();
        }
        self.set_focus(Focus::Term);
    }

    pub fn focus_remote_term(&mut self) {
        if self.terminal_maximized == TerminalMaximized::Local {
            self.terminal_maximized = TerminalMaximized::None;
            self.persist_terminal_maximized();
        }
        self.set_focus(Focus::RemoteTerm);
    }

    pub fn focus_agent_panel(&mut self) {
        if !self.agent_panel_open {
            self.agent_panel_open = true;
            self.persist_agent_panel_open();
        }
        self.set_focus(Focus::Agent);
    }

    pub fn focus_agent_queue_panel(&mut self) {
        if !self.agent_panel_open {
            self.agent_panel_open = true;
            self.persist_agent_panel_open();
        }
        self.set_focus(Focus::AgentQueue);
    }

    pub fn handle_global_focus_shortcut(&mut self, key: &KeyEvent) -> bool {
        if self.settings.shortcuts.focus_term.matches(key) {
            self.focus_local_term();
            return true;
        }
        if self.settings.shortcuts.focus_remote_term.matches(key) {
            self.focus_remote_term();
            return true;
        }
        if self.settings.shortcuts.focus_files.matches(key) {
            self.set_focus(Focus::Files);
            return true;
        }
        if self.settings.shortcuts.focus_history.matches(key) {
            self.set_focus(Focus::History);
            self.update_history_status();
            return true;
        }
        if self.settings.shortcuts.focus_diff.matches(key) {
            self.set_focus(Focus::Diff);
            return true;
        }
        if self.settings.shortcuts.focus_agent.matches(key) {
            self.focus_agent_panel();
            return true;
        }
        if self.settings.shortcuts.focus_agent_queue.matches(key) {
            self.focus_agent_queue_panel();
            return true;
        }
        false
    }

    pub fn clear_panel_selection(&mut self) {
        self.panel_selection = None;
        self.panel_copy_flash = None;
    }

    pub fn supports_panel_selection(&self) -> bool {
        if !self.has_modal_open() {
            return true;
        }
        let no_blocking_modal = !self.palette_open
            && !self.commit_popup
            && self.editing_file.is_none()
            && self.tag_modal.is_none()
            && self.worktree_modal.is_none()
            && self.project_modal.is_none()
            && self.terminal_commands_modal.is_none()
            && self.confirm_revert.is_none()
            && self.confirm_push.is_none()
            && self.confirm_history_reset.is_none()
            && self.confirm_agent_queue_delete.is_none()
            && !self.resize_persist_prompt
            && self.update_modal.is_none();
        if !no_blocking_modal {
            return false;
        }
        if self.markdown_preview_modal.is_some() || self.commit_detail_modal.is_some() {
            return true;
        }
        self.branch_diff_modal
            .as_ref()
            .is_some_and(|m| matches!(m.mode, BranchDiffModalMode::View))
    }

    pub fn has_modal_open(&self) -> bool {
        self.palette_open
            || self.worktree_modal.is_some()
            || self.project_modal.is_some()
            || self.terminal_commands_modal.is_some()
            || self.branch_diff_modal.is_some()
            || self.commit_detail_modal.is_some()
            || self.markdown_preview_modal.is_some()
            || self.editing_file.is_some()
            || self.commit_popup
            || self.confirm_revert.is_some()
            || self.confirm_push.is_some()
            || self.confirm_history_reset.is_some()
            || self.tag_modal.is_some()
            || self.confirm_agent_queue_delete.is_some()
            || self.resize_persist_prompt
            || self.update_modal.is_some()
    }

    #[cfg(test)]
    pub fn execute_palette_action(&mut self, action: PaletteAction) {
        self.execute_palette_action_with_viewport(action, ViewportRect::new(0, 0, 80, 24));
    }

    pub fn execute_palette_action_with_viewport(
        &mut self,
        action: PaletteAction,
        editor_viewport: ViewportRect,
    ) {
        let ctx = self.current_palette_context();
        self.palette_last_by_context.insert(ctx, action);
        match action {
            PaletteAction::CommitAll => {
                self.commit_popup = true;
                self.commit_cursor = clamp_char_boundary(&self.commit_msg, self.commit_msg.len());
                self.commit_selection_anchor = None;
            }
            PaletteAction::GitPush => self.request_push(),
            PaletteAction::GitPull => self.run_git_cmd(&["pull"]),
            PaletteAction::GitRefresh => self.request_git_refresh(),
            PaletteAction::ToggleDiffWrap => self.toggle_diff_wrap(),
            PaletteAction::Worktrees => self.open_worktree_modal(),
            PaletteAction::RevertSelectedFile => self.request_revert_selected(),
            PaletteAction::RevertAllChanges => self.request_revert_all(),
            PaletteAction::CopyCommitHash => self.copy_selected_history_hash(),
            PaletteAction::ViewCommitMessage => self.open_commit_detail_modal(),
            PaletteAction::SoftResetCommit => self.request_history_reset(HistoryResetMode::Soft),
            PaletteAction::HardResetCommit => self.request_history_reset(HistoryResetMode::Hard),
            PaletteAction::TagCommit => self.request_tag_commit(),
            PaletteAction::OpenCommitInBrowser => self.open_selected_history_commit(),
            PaletteAction::OpenRepoInBrowser => self.open_repo_in_browser(),
            PaletteAction::ToggleHistoryBranchOnly => self.toggle_history_branch_only(),
            PaletteAction::BranchDiffPreview => self.open_branch_diff_modal(),
            PaletteAction::CommitDiffPreview => self.open_commit_diff_modal(),
            PaletteAction::CommitCompareWorkingTree => self.open_commit_working_tree_diff_modal(),
            PaletteAction::BranchDiffChangeTarget => {
                if self
                    .branch_diff_modal
                    .as_ref()
                    .is_some_and(|m| m.source == DiffPreviewSource::BranchVsTarget)
                {
                    self.open_branch_diff_target_picker();
                }
            }
            PaletteAction::BranchDiffRefresh => self.refresh_branch_diff_modal(),
            PaletteAction::BranchDiffToggleFocus => {
                if let Some(ref mut modal) = self.branch_diff_modal {
                    modal.focus = match modal.focus {
                        BranchDiffFocus::Files => BranchDiffFocus::Diff,
                        BranchDiffFocus::Diff => BranchDiffFocus::Files,
                    };
                }
            }
            PaletteAction::BranchDiffToggleWrap => {
                if let Some(ref mut modal) = self.branch_diff_modal {
                    modal.diff_wrap = !modal.diff_wrap;
                    modal.diff_scroll_x = 0;
                }
            }
            PaletteAction::BranchDiffPreviewMarkdown => {
                self.open_branch_diff_selected_markdown_preview();
            }
            PaletteAction::BranchDiffClose => {
                self.branch_diff_modal = None;
                self.clear_panel_selection();
            }
            PaletteAction::MarkdownPreviewEdit => self.edit_markdown_preview_file(),
            PaletteAction::MarkdownPreviewOpenInApp => self.open_markdown_preview_file_in_app(),
            PaletteAction::MarkdownPreviewFind => {
                if let Some(ref mut modal) = self.markdown_preview_modal {
                    modal.prompt = MarkdownPreviewPrompt::Search;
                    modal.prompt_input = modal.search_query.clone();
                    modal.prompt_cursor = modal.prompt_input.len();
                }
            }
            PaletteAction::MarkdownPreviewFindNext => {
                self.markdown_preview_find_next(true);
            }
            PaletteAction::MarkdownPreviewGotoLine => {
                if let Some(ref mut modal) = self.markdown_preview_modal {
                    modal.prompt = MarkdownPreviewPrompt::GotoLine;
                    modal.prompt_input.clear();
                    modal.prompt_cursor = 0;
                }
            }
            PaletteAction::MarkdownPreviewToggleSummary => {
                self.toggle_markdown_preview_summary();
            }
            PaletteAction::MarkdownPreviewToggleFocus => {
                if let Some(ref mut modal) = self.markdown_preview_modal {
                    modal.cycle_focus(true);
                }
            }
            PaletteAction::MarkdownPreviewToggleLinkUrls => {
                self.toggle_markdown_preview_link_urls();
            }
            PaletteAction::MarkdownPreviewToggleWrap => {
                self.toggle_markdown_preview_wrap();
            }
            PaletteAction::MarkdownPreviewClose => {
                self.markdown_preview_modal = None;
                self.clear_panel_selection();
            }
            PaletteAction::BranchDiffTargetConfirm => {
                let chosen = self.branch_diff_modal.as_ref().and_then(|m| {
                    if let BranchDiffModalMode::SelectTarget {
                        query,
                        branches,
                        selected,
                    } = &m.mode
                    {
                        let filtered =
                            BranchDiffModalState::filtered_target_branches(query, branches);
                        filtered
                            .get((*selected).min(filtered.len().saturating_sub(1)))
                            .map(|s| (*s).clone())
                    } else {
                        None
                    }
                });
                if let Some(target) = chosen {
                    self.set_branch_diff_target(target);
                }
            }
            PaletteAction::BranchDiffTargetCancel => {
                if let Some(ref mut modal) = self.branch_diff_modal {
                    modal.mode = BranchDiffModalMode::View;
                    modal.error = None;
                }
            }
            PaletteAction::EditSelected => self.open_selected_file(),
            PaletteAction::PreviewMarkdown => self.open_selected_markdown_preview(),
            PaletteAction::PreviewReadme => self.open_readme_markdown_preview(),
            PaletteAction::BrowseMarkdownFiles => self.open_browse_markdown_files_modal(),
            PaletteAction::OpenSelectedInApp => self.open_selected_file_in_app(),
            PaletteAction::OpenFolder => self.open_repo_folder(),
            PaletteAction::TerminalCommands => self.open_terminal_commands_modal(),
            PaletteAction::TerminalCommandRunSelected => self.run_selected_terminal_command(),
            PaletteAction::TerminalCommandAdd => self.start_add_terminal_command(),
            PaletteAction::TerminalCommandEditSelected => {
                self.start_edit_selected_terminal_command()
            }
            PaletteAction::TerminalCommandDeleteSelected => {
                self.request_delete_selected_terminal_command();
            }
            PaletteAction::TerminalCommandConfirmDelete => {
                let target_idx = self.terminal_commands_modal.as_ref().and_then(|m| {
                    if let TerminalCommandsModalMode::ConfirmDelete { index, .. } = m.mode {
                        Some(index)
                    } else {
                        None
                    }
                });
                if let Some(idx) = target_idx {
                    self.execute_delete_terminal_command(idx);
                }
            }
            PaletteAction::TerminalCommandCancelSubmode => {
                if let Some(ref mut modal) = self.terminal_commands_modal {
                    modal.mode = TerminalCommandsModalMode::List;
                    modal.error = None;
                }
            }
            PaletteAction::TerminalCommandMoveUp => self.move_selected_terminal_command(true),
            PaletteAction::TerminalCommandMoveDown => self.move_selected_terminal_command(false),
            PaletteAction::TerminalCommandClose => self.terminal_commands_modal = None,
            PaletteAction::Projects => self.open_project_modal(),
            PaletteAction::FocusFiles => self.set_focus(Focus::Files),
            PaletteAction::FocusHistory => {
                self.set_focus(Focus::History);
                self.update_history_status();
            }
            PaletteAction::FocusDiff => self.set_focus(Focus::Diff),
            PaletteAction::FocusTerm => self.focus_local_term(),
            PaletteAction::FocusRemoteTerm => self.focus_remote_term(),
            PaletteAction::OpenExternalTerminal => self.open_external_terminal(),
            PaletteAction::ToggleTermMaximize => self.toggle_term_maximize(),
            PaletteAction::TogglePanelZoom => self.toggle_panel_zoom(),
            PaletteAction::LayoutResizeMode => self.enter_resize_mode(),
            PaletteAction::LayoutSave => self.save_layout(),
            PaletteAction::LayoutReset => self.reset_layout(),
            PaletteAction::DisconnectRemoteTerm | PaletteAction::BackToRemoteList => {
                self.remote_pending_disconnect = true;
            }
            PaletteAction::ReloadSshHosts => {
                self.remote_hosts = load_ssh_config_hosts();
                self.remote_selected_host = 0;
                self.status_msg =
                    format!("Reloaded ~/.ssh/config ({} hosts)", self.remote_hosts.len());
            }
            PaletteAction::RunTerminalCommand(idx) => {
                if let Some(cmd) = self.settings.terminal_commands.get(idx) {
                    self.terminal_pending_command = Some(cmd.command.clone());
                }
            }
            PaletteAction::FocusAgent => self.focus_agent_panel(),
            PaletteAction::FocusAgentQueue => self.focus_agent_queue_panel(),
            PaletteAction::FocusPrev => self.focus_prev(),
            PaletteAction::FocusNext => self.focus_next(),
            PaletteAction::LaunchSelectedAgent => {
                let active = self.settings.active_agent_launchers();
                if !active.is_empty() {
                    let vis_idx = self.agent_selected_launcher.min(active.len() - 1);
                    let real_idx = active[vis_idx].0;
                    self.request_launch_agent(real_idx);
                }
            }
            PaletteAction::LaunchSelectedAgentNew => {
                let active = self.settings.active_agent_launchers();
                if !active.is_empty() {
                    let vis_idx = self.agent_selected_launcher.min(active.len() - 1);
                    let real_idx = active[vis_idx].0;
                    self.request_launch_agent_with_resume(real_idx, Some(false));
                }
            }
            PaletteAction::LaunchSelectedAgentResume => {
                let active = self.settings.active_agent_launchers();
                if !active.is_empty() {
                    let vis_idx = self.agent_selected_launcher.min(active.len() - 1);
                    let real_idx = active[vis_idx].0;
                    self.request_launch_agent_with_resume(real_idx, Some(true));
                }
            }
            PaletteAction::ToggleAgentPanel => self.toggle_agent_panel(),
            PaletteAction::ToggleAgentPassthrough => self.toggle_agent_passthrough(),
            PaletteAction::ToggleAgentPosition => self.toggle_agent_position(),
            PaletteAction::SetAgentAutoLaunch => self.set_active_agent_as_auto_launch(),
            PaletteAction::StopAgent => self.agent_pending_stop = true,
            PaletteAction::AgentQueueAdd => {
                if !self.agent_panel_open {
                    self.agent_panel_open = true;
                    self.persist_agent_panel_open();
                }
                self.start_agent_queue_add();
            }
            PaletteAction::AgentQueueEdit => self.start_agent_queue_edit(),
            PaletteAction::AgentQueueInsert => self.insert_agent_queue_selected(),
            PaletteAction::AgentQueueSend => self.send_agent_queue_selected(),
            PaletteAction::AgentQueueCopy => self.copy_agent_queue_selected(),
            PaletteAction::AgentQueueRemove => self.request_remove_agent_queue_selected(),
            PaletteAction::AgentQueueClear => self.request_clear_agent_queue(),
            PaletteAction::AgentQueueDeleteConfirm => {
                if let Some(target) = self.confirm_agent_queue_delete.take() {
                    self.execute_agent_queue_delete(target);
                }
            }
            PaletteAction::AgentQueueDeleteCancel => {
                self.confirm_agent_queue_delete = None;
                self.status_msg = "Queue delete canceled".into();
            }
            PaletteAction::AgentQueueMoveUp => self.move_agent_queue_selected(true),
            PaletteAction::AgentQueueMoveDown => self.move_agent_queue_selected(false),
            PaletteAction::ToggleMouse => self.toggle_mouse(),
            PaletteAction::ToggleAutoCopySelection => self.toggle_auto_copy_selection(),
            PaletteAction::EditSettingsGlobal => self.open_global_settings_editor(),
            PaletteAction::EditSettingsLocal => self.open_local_settings_editor(),
            PaletteAction::ReloadSettings => self.reload_settings(),
            PaletteAction::CheckForUpdates => self.start_update_check(true),
            PaletteAction::VisitProjectPage => self.open_project_page(),
            PaletteAction::NewInstance => self.launch_new_instance(),
            PaletteAction::Quit => self.should_quit = true,
            // Modal-specific actions
            PaletteAction::ProjectSwitchCurrent => {
                let target = self.project_modal.as_ref().and_then(|m| {
                    let filtered = filtered_project_entries(m);
                    filtered
                        .get(m.selected.min(filtered.len().saturating_sub(1)))
                        .map(|e| e.path.clone())
                });
                if let Some(path) = target {
                    self.request_switch_project(path);
                }
            }
            PaletteAction::ProjectAddCurrent => self.add_current_project(),
            PaletteAction::ProjectDeleteSelected => self.request_delete_selected_project(),
            PaletteAction::ProjectConfirmDelete => {
                let target_entry = self.project_modal.as_ref().and_then(|m| {
                    if let ProjectModalMode::ConfirmDelete { entry } = &m.mode {
                        Some(entry.clone())
                    } else {
                        None
                    }
                });
                if let Some(entry) = target_entry {
                    self.execute_delete_project(entry);
                }
            }
            PaletteAction::ProjectClose => self.close_project_modal(),
            PaletteAction::ProjectSaveAndSwitch => {
                let target = self.project_modal.as_ref().and_then(|m| {
                    if let ProjectModalMode::ConfirmUnsavedSwitch { target_path } = &m.mode {
                        Some(target_path.clone())
                    } else {
                        None
                    }
                });
                if let Some(path) = target {
                    self.save_editor_and_switch_project(&path);
                }
            }
            PaletteAction::ProjectDiscardAndSwitch => {
                let target = self.project_modal.as_ref().and_then(|m| {
                    if let ProjectModalMode::ConfirmUnsavedSwitch { target_path } = &m.mode {
                        Some(target_path.clone())
                    } else {
                        None
                    }
                });
                if let Some(path) = target {
                    self.switch_to_project(&path);
                }
            }
            PaletteAction::ProjectCancelSubmode => {
                if let Some(ref mut modal) = self.project_modal {
                    modal.mode = ProjectModalMode::List;
                    modal.error = None;
                }
            }
            PaletteAction::WorktreeSwitchCurrent => {
                let target = self
                    .worktree_modal
                    .as_ref()
                    .and_then(|m| m.selected_entry().map(|e| e.path.clone()));
                if let Some(path) = target {
                    self.request_switch_worktree(path);
                }
            }
            PaletteAction::WorktreeOpenNewWindow => {
                let target = self
                    .worktree_modal
                    .as_ref()
                    .and_then(|m| m.selected_entry().map(|e| e.path.clone()));
                if let Some(path) = target {
                    self.worktree_modal = None;
                    self.launch_new_instance_at(&path);
                }
            }
            PaletteAction::WorktreeDeleteSelected => {
                let target = self
                    .worktree_modal
                    .as_ref()
                    .and_then(|m| m.selected_entry().cloned());
                if let Some(entry) = target {
                    self.request_delete_worktree(entry);
                }
            }
            PaletteAction::WorktreeRefresh => self.refresh_worktree_modal(),
            PaletteAction::WorktreeClose => self.worktree_modal = None,
            PaletteAction::WorktreeConfirmDelete => {
                if self.pending_worktree_delete.is_some() {
                    return;
                }
                let confirm = self.worktree_modal.as_ref().and_then(|m| {
                    if let WorktreeModalMode::ConfirmDelete {
                        target,
                        force,
                        delete_branch,
                    } = &m.mode
                    {
                        Some((target.clone(), *force, *delete_branch))
                    } else {
                        None
                    }
                });
                if let Some((target, force, delete_branch)) = confirm {
                    self.execute_delete_worktree(target, force, delete_branch);
                }
            }
            PaletteAction::WorktreeToggleForce => {
                if self.pending_worktree_delete.is_some() {
                    return;
                }
                if let Some(ref mut modal) = self.worktree_modal
                    && let WorktreeModalMode::ConfirmDelete {
                        target,
                        force,
                        delete_branch,
                    } = &modal.mode
                {
                    modal.mode = WorktreeModalMode::ConfirmDelete {
                        target: target.clone(),
                        force: !*force,
                        delete_branch: *delete_branch,
                    };
                    modal.error = None;
                }
            }
            PaletteAction::WorktreeToggleDeleteBranch => {
                if self.pending_worktree_delete.is_some() {
                    return;
                }
                if let Some(ref mut modal) = self.worktree_modal
                    && let WorktreeModalMode::ConfirmDelete {
                        target,
                        force,
                        delete_branch,
                    } = &modal.mode
                    && target.branch_ref.is_some()
                {
                    modal.mode = WorktreeModalMode::ConfirmDelete {
                        target: target.clone(),
                        force: *force,
                        delete_branch: !*delete_branch,
                    };
                    modal.error = None;
                }
            }
            PaletteAction::WorktreeCancelSubmode => {
                if self.pending_worktree_delete.is_some() {
                    self.worktree_modal = None;
                    return;
                }
                if let Some(ref mut modal) = self.worktree_modal {
                    modal.mode = WorktreeModalMode::List;
                    modal.error = None;
                }
            }
            PaletteAction::WorktreeSaveAndSwitch => {
                let target = self.worktree_modal.as_ref().and_then(|m| {
                    if let WorktreeModalMode::ConfirmUnsavedSwitch { target_path } = &m.mode {
                        Some(target_path.clone())
                    } else {
                        None
                    }
                });
                if let Some(path) = target {
                    self.save_editor_and_switch_worktree(&path);
                }
            }
            PaletteAction::WorktreeDiscardAndSwitch => {
                let target = self.worktree_modal.as_ref().and_then(|m| {
                    if let WorktreeModalMode::ConfirmUnsavedSwitch { target_path } = &m.mode {
                        Some(target_path.clone())
                    } else {
                        None
                    }
                });
                if let Some(path) = target {
                    self.switch_to_worktree(&path);
                }
            }
            PaletteAction::EditorSaveAndClose => {
                if let Some(path) = self.editing_file.clone() {
                    self.save_and_close_editor(&path);
                }
            }
            PaletteAction::EditorDiscardAndClose => {
                self.editing_file = None;
                self.editor_prompt = EditorPrompt::None;
                self.editor_prompt_input.clear();
                self.status_msg = "Edit canceled".into();
            }
            PaletteAction::EditorFind => {
                if self.editing_file.is_some() {
                    self.editor_prompt = EditorPrompt::Search;
                    self.editor_prompt_input = self.editor_search_query.clone();
                    self.editor_prompt_cursor = self.editor_prompt_input.len();
                }
            }
            PaletteAction::EditorFindNext => {
                if self.editing_file.is_some() {
                    self.editor_find_next(true, editor_viewport);
                }
            }
            PaletteAction::EditorGotoLine => {
                if self.editing_file.is_some() {
                    self.editor_prompt = EditorPrompt::GotoLine;
                    self.editor_prompt_input.clear();
                }
            }
            PaletteAction::EditorClose => {
                if self.editing_file.is_some() {
                    if self.has_unsaved_editor_changes() {
                        self.editor_prompt = EditorPrompt::ConfirmSave;
                        self.editor_prompt_input.clear();
                    } else {
                        self.editing_file = None;
                        self.editor_prompt = EditorPrompt::None;
                        self.editor_prompt_input.clear();
                    }
                }
            }
            PaletteAction::EditorCancelPrompt => {
                self.editor_prompt = EditorPrompt::None;
                self.editor_prompt_input.clear();
            }
            PaletteAction::CommitConfirm => {
                self.submit_commit_popup();
            }
            PaletteAction::CommitTogglePush => {
                self.commit_and_push = !self.commit_and_push;
            }
            PaletteAction::CommitCancel => {
                self.commit_popup = false;
                self.commit_msg.clear();
                self.commit_cursor = 0;
                self.commit_selection_anchor = None;
            }
            PaletteAction::RevertConfirm => {
                if let Some(target) = self.confirm_revert.take() {
                    self.execute_revert(target);
                }
            }
            PaletteAction::RevertCancel => {
                self.confirm_revert = None;
                self.status_msg = "Revert canceled".into();
            }
            PaletteAction::PushConfirm => {
                self.execute_confirm_push();
            }
            PaletteAction::PushToggleForce => {
                self.push_force_with_lease = !self.push_force_with_lease;
            }
            PaletteAction::PushCancel => {
                self.cancel_confirm_push();
            }
            PaletteAction::HistoryResetConfirm => {
                if let Some(target) = self.confirm_history_reset.take() {
                    self.execute_history_reset(target);
                }
            }
            PaletteAction::HistoryResetCancel => {
                self.confirm_history_reset = None;
                self.status_msg = "Reset canceled".into();
            }
            PaletteAction::TagConfirm => {
                self.submit_tag_modal();
            }
            PaletteAction::TagTogglePush => {
                if let Some(ref mut modal) = self.tag_modal {
                    modal.push_tag = !modal.push_tag;
                }
            }
            PaletteAction::TagCancel => {
                self.cancel_tag_modal();
            }
        }
    }

    pub fn launch_new_instance(&mut self) {
        let root = resolve_repo_root();
        self.launch_new_instance_at(&root);
    }

    pub fn launch_new_instance_at(&mut self, root: &Path) {
        let exe = match std::env::current_exe() {
            Ok(path) => path,
            Err(err) => {
                self.status_msg = format!("Failed to locate micro-ide binary: {err}");
                return;
            }
        };
        let spec = build_new_instance_spec(&exe, root);
        match spawn_open_folder(&spec) {
            Ok(()) => {
                self.status_msg =
                    format!("Launched new micro-ide instance in {}", spec.cwd.display());
            }
            Err(err) => {
                self.status_msg = format!("Failed to launch new instance: {err}");
            }
        }
    }

    pub fn open_external_terminal(&mut self) {
        let dir = self
            .local_term_cwd
            .clone()
            .unwrap_or_else(resolve_repo_root);
        let spec = build_external_terminal_spec(&dir);
        match spawn_open_folder(&spec) {
            Ok(()) => {
                self.status_msg = format!("Opened external terminal in {}", spec.cwd.display());
            }
            Err(err) => {
                self.status_msg = format!("Failed to open external terminal: {err}");
            }
        }
    }

    pub fn projects_settings_path(&self) -> &Path {
        if !self.global_settings_path.as_os_str().is_empty() {
            &self.global_settings_path
        } else {
            &self.settings_path
        }
    }
}
