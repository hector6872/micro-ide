//! Command palette actions, contexts, and filtering (presentation-agnostic).

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaletteAction {
    CommitAll,
    GitPush,
    GitPull,
    GitRefresh,
    ToggleDiffWrap,
    Worktrees,
    RevertSelectedFile,
    RevertAllChanges,
    CopyCommitHash,
    OpenCommitInBrowser,
    OpenRepoInBrowser,
    ToggleHistoryBranchOnly,
    EditSelected,
    PreviewMarkdown,
    PreviewReadme,
    BrowseMarkdownFiles,
    OpenSelectedInApp,
    OpenFolder,
    FocusFiles,
    FocusHistory,
    FocusDiff,
    FocusTerm,
    FocusRemoteTerm,
    OpenExternalTerminal,
    ToggleTermMaximize,
    TogglePanelZoom,
    LayoutResizeMode,
    LayoutSave,
    LayoutReset,
    DisconnectRemoteTerm,
    BackToRemoteList,
    ReloadSshHosts,
    RunTerminalCommand(usize),
    FocusAgent,
    FocusAgentQueue,
    FocusPrev,
    FocusNext,
    LaunchSelectedAgent,
    LaunchSelectedAgentNew,
    LaunchSelectedAgentResume,
    ToggleAgentPanel,
    ToggleAgentPassthrough,
    ToggleAgentPosition,
    SetAgentAutoLaunch,
    StopAgent,
    AgentQueueAdd,
    AgentQueueEdit,
    AgentQueueInsert,
    AgentQueueSend,
    AgentQueueCopy,
    AgentQueueRemove,
    AgentQueueClear,
    AgentQueueDeleteConfirm,
    AgentQueueDeleteCancel,
    AgentQueueMoveUp,
    AgentQueueMoveDown,
    ToggleMouse,
    ToggleAutoCopySelection,
    EditSettingsGlobal,
    EditSettingsLocal,
    ReloadSettings,
    CheckForUpdates,
    VisitProjectPage,
    NewInstance,
    Quit,
    // Modal-specific actions
    TerminalCommands,
    TerminalCommandRunSelected,
    TerminalCommandAdd,
    TerminalCommandEditSelected,
    TerminalCommandDeleteSelected,
    TerminalCommandConfirmDelete,
    TerminalCommandCancelSubmode,
    TerminalCommandMoveUp,
    TerminalCommandMoveDown,
    TerminalCommandClose,
    Projects,
    ProjectSwitchCurrent,
    ProjectAddCurrent,
    ProjectDeleteSelected,
    ProjectConfirmDelete,
    ProjectClose,
    ProjectSaveAndSwitch,
    ProjectDiscardAndSwitch,
    ProjectCancelSubmode,
    WorktreeSwitchCurrent,
    WorktreeOpenNewWindow,
    WorktreeDeleteSelected,
    WorktreeRefresh,
    WorktreeClose,
    WorktreeConfirmDelete,
    WorktreeToggleForce,
    WorktreeToggleDeleteBranch,
    WorktreeCancelSubmode,
    WorktreeSaveAndSwitch,
    WorktreeDiscardAndSwitch,
    EditorSaveAndClose,
    EditorDiscardAndClose,
    EditorFind,
    EditorFindNext,
    EditorGotoLine,
    EditorClose,
    EditorCancelPrompt,
    CommitConfirm,
    CommitTogglePush,
    CommitCancel,
    RevertConfirm,
    RevertCancel,
    PushConfirm,
    PushToggleForce,
    PushCancel,
    HistoryResetConfirm,
    HistoryResetCancel,
    BranchDiffPreview,
    BranchDiffChangeTarget,
    BranchDiffRefresh,
    BranchDiffToggleFocus,
    BranchDiffToggleWrap,
    BranchDiffPreviewMarkdown,
    BranchDiffClose,
    BranchDiffTargetConfirm,
    BranchDiffTargetCancel,
    MarkdownPreviewEdit,
    MarkdownPreviewOpenInApp,
    MarkdownPreviewFind,
    MarkdownPreviewFindNext,
    MarkdownPreviewGotoLine,
    MarkdownPreviewToggleSummary,
    MarkdownPreviewToggleFocus,
    MarkdownPreviewToggleLinkUrls,
    MarkdownPreviewToggleWrap,
    MarkdownPreviewClose,
    CommitDiffPreview,
    CommitCompareWorkingTree,
    ViewCommitMessage,
    SoftResetCommit,
    HardResetCommit,
    TagCommit,
    TagConfirm,
    TagTogglePush,
    TagCancel,
}

pub struct PaletteItem {
    pub label: &'static str,
    pub shortcut: &'static str,
    pub action: PaletteAction,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PaletteContext {
    Global,
    WorktreeList,
    WorktreeConfirmDelete,
    WorktreeConfirmUnsavedSwitch,
    TerminalCommandsList,
    TerminalCommandsForm,
    TerminalCommandsConfirmDelete,
    MarkdownPreview,
    BranchDiffView,
    BranchDiffSelectTarget,
    ProjectList,
    ProjectConfirmUnsavedSwitch,
    ProjectConfirmDelete,
    EditorConfirmSave,
    Editor,
    CommitPopup,
    ConfirmRevert,
    ConfirmPush,
    ConfirmHistoryReset,
    TagModal,
    ConfirmAgentQueueDelete,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PaletteEntry {
    pub label: String,
    pub shortcut: String,
    pub action: PaletteAction,
    pub is_last: bool,
}

#[cfg(target_os = "macos")]
pub const REVERT_ALL_SHORTCUT: &str = "Opt+R";
#[cfg(not(target_os = "macos"))]
pub const REVERT_ALL_SHORTCUT: &str = "Alt+R";

#[cfg(target_os = "macos")]
pub const OPEN_FOLDER_PALETTE_LABEL: &str = "File: Open Folder in Finder";
#[cfg(windows)]
pub const OPEN_FOLDER_PALETTE_LABEL: &str = "File: Open Folder in Explorer";
#[cfg(not(any(target_os = "macos", windows)))]
pub const OPEN_FOLDER_PALETTE_LABEL: &str = "File: Open Folder in File Manager";

pub const PALETTE_ITEMS: &[PaletteItem] = &[
    PaletteItem {
        label: "Git: Commit All",
        shortcut: "",
        action: PaletteAction::CommitAll,
    },
    PaletteItem {
        label: "Git: Push",
        shortcut: "",
        action: PaletteAction::GitPush,
    },
    PaletteItem {
        label: "Git: Pull",
        shortcut: "",
        action: PaletteAction::GitPull,
    },
    PaletteItem {
        label: "Git: Refresh",
        shortcut: "",
        action: PaletteAction::GitRefresh,
    },
    PaletteItem {
        label: "Diff: Toggle Line Wrap",
        shortcut: "w",
        action: PaletteAction::ToggleDiffWrap,
    },
    PaletteItem {
        label: "Git: Worktrees",
        shortcut: "",
        action: PaletteAction::Worktrees,
    },
    PaletteItem {
        label: "Git: Revert Selected File",
        shortcut: "r",
        action: PaletteAction::RevertSelectedFile,
    },
    PaletteItem {
        label: "Git: Revert All Changes",
        shortcut: "Alt+R",
        action: PaletteAction::RevertAllChanges,
    },
    PaletteItem {
        label: "Git: Copy Commit Hash",
        shortcut: "c",
        action: PaletteAction::CopyCommitHash,
    },
    PaletteItem {
        label: "Git: Open Commit in Browser",
        shortcut: "o",
        action: PaletteAction::OpenCommitInBrowser,
    },
    PaletteItem {
        label: "Git: Open Repository in Browser",
        shortcut: "F9",
        action: PaletteAction::OpenRepoInBrowser,
    },
    PaletteItem {
        label: "Git: Toggle Branch-Only History",
        shortcut: "b",
        action: PaletteAction::ToggleHistoryBranchOnly,
    },
    PaletteItem {
        label: "Git: Branch Diff / PR Preview",
        shortcut: "",
        action: PaletteAction::BranchDiffPreview,
    },
    PaletteItem {
        label: "Git: Commit Diff (vs Parent)",
        shortcut: "d",
        action: PaletteAction::CommitDiffPreview,
    },
    PaletteItem {
        label: "Git: Compare Commit with Working Tree",
        shortcut: "w",
        action: PaletteAction::CommitCompareWorkingTree,
    },
    PaletteItem {
        label: "Git: View Commit Message",
        shortcut: "i",
        action: PaletteAction::ViewCommitMessage,
    },
    PaletteItem {
        label: "Git: Soft Reset to Commit",
        shortcut: "",
        action: PaletteAction::SoftResetCommit,
    },
    PaletteItem {
        label: "Git: Hard Reset to Commit",
        shortcut: "",
        action: PaletteAction::HardResetCommit,
    },
    PaletteItem {
        label: "Git: Add Tag to Commit",
        shortcut: "t",
        action: PaletteAction::TagCommit,
    },
    PaletteItem {
        label: "File: Edit Selected",
        shortcut: "Enter, e",
        action: PaletteAction::EditSelected,
    },
    PaletteItem {
        label: "File: Preview Markdown (.md)",
        shortcut: "p",
        action: PaletteAction::PreviewMarkdown,
    },
    PaletteItem {
        label: "File: Preview README.md",
        shortcut: "",
        action: PaletteAction::PreviewReadme,
    },
    PaletteItem {
        label: "File: Browse Markdown Files",
        shortcut: "",
        action: PaletteAction::BrowseMarkdownFiles,
    },
    PaletteItem {
        label: "File: Open Selected in App",
        shortcut: "o",
        action: PaletteAction::OpenSelectedInApp,
    },
    PaletteItem {
        label: OPEN_FOLDER_PALETTE_LABEL,
        shortcut: "",
        action: PaletteAction::OpenFolder,
    },
    PaletteItem {
        label: "Project: Switch / Manage",
        shortcut: "",
        action: PaletteAction::Projects,
    },
    PaletteItem {
        label: "Project: Add Current Path",
        shortcut: "",
        action: PaletteAction::ProjectAddCurrent,
    },
    PaletteItem {
        label: "View: Focus Files",
        shortcut: "",
        action: PaletteAction::FocusFiles,
    },
    PaletteItem {
        label: "View: Focus History",
        shortcut: "",
        action: PaletteAction::FocusHistory,
    },
    PaletteItem {
        label: "View: Focus Diff",
        shortcut: "",
        action: PaletteAction::FocusDiff,
    },
    PaletteItem {
        label: "View: Focus Local Terminal",
        shortcut: "",
        action: PaletteAction::FocusTerm,
    },
    PaletteItem {
        label: "View: Focus Remote Terminal",
        shortcut: "",
        action: PaletteAction::FocusRemoteTerm,
    },
    PaletteItem {
        label: "Terminal: Favorite Commands",
        shortcut: "",
        action: PaletteAction::TerminalCommands,
    },
    PaletteItem {
        label: "Terminal: Open External",
        shortcut: "",
        action: PaletteAction::OpenExternalTerminal,
    },
    PaletteItem {
        label: "Terminal: Toggle Maximize",
        shortcut: "",
        action: PaletteAction::ToggleTermMaximize,
    },
    PaletteItem {
        label: "Layout: Toggle Panel Zoom",
        shortcut: "",
        action: PaletteAction::TogglePanelZoom,
    },
    PaletteItem {
        label: "Layout: Resize Mode",
        shortcut: "",
        action: PaletteAction::LayoutResizeMode,
    },
    PaletteItem {
        label: "Layout: Save",
        shortcut: "",
        action: PaletteAction::LayoutSave,
    },
    PaletteItem {
        label: "Layout: Reset",
        shortcut: "",
        action: PaletteAction::LayoutReset,
    },
    PaletteItem {
        label: "Terminal: Disconnect Remote",
        shortcut: "",
        action: PaletteAction::DisconnectRemoteTerm,
    },
    PaletteItem {
        label: "Terminal: Back to Remote List",
        shortcut: "",
        action: PaletteAction::BackToRemoteList,
    },
    PaletteItem {
        label: "Terminal: Reload SSH Hosts",
        shortcut: "r",
        action: PaletteAction::ReloadSshHosts,
    },
    PaletteItem {
        label: "View: Focus Agent Panel",
        shortcut: "",
        action: PaletteAction::FocusAgent,
    },
    PaletteItem {
        label: "View: Focus Agent Queue",
        shortcut: "",
        action: PaletteAction::FocusAgentQueue,
    },
    PaletteItem {
        label: "View: Focus Previous Panel",
        shortcut: "",
        action: PaletteAction::FocusPrev,
    },
    PaletteItem {
        label: "View: Focus Next Panel",
        shortcut: "",
        action: PaletteAction::FocusNext,
    },
    PaletteItem {
        label: "Agent: Launch Selected",
        shortcut: "Enter",
        action: PaletteAction::LaunchSelectedAgent,
    },
    PaletteItem {
        label: "Agent: Launch Selected (New Session)",
        shortcut: "n",
        action: PaletteAction::LaunchSelectedAgentNew,
    },
    PaletteItem {
        label: "Agent: Launch Selected (Resume Last)",
        shortcut: "r",
        action: PaletteAction::LaunchSelectedAgentResume,
    },
    PaletteItem {
        label: "Agent: Toggle Side Panel",
        shortcut: "",
        action: PaletteAction::ToggleAgentPanel,
    },
    PaletteItem {
        label: "Agent: Toggle Passthrough Mode",
        shortcut: "",
        action: PaletteAction::ToggleAgentPassthrough,
    },
    PaletteItem {
        label: "Agent: Toggle Position (Left/Right)",
        shortcut: "",
        action: PaletteAction::ToggleAgentPosition,
    },
    PaletteItem {
        label: "Agent: Toggle Active as Auto-Launch",
        shortcut: "",
        action: PaletteAction::SetAgentAutoLaunch,
    },
    PaletteItem {
        label: "Agent: Stop Active Command",
        shortcut: "",
        action: PaletteAction::StopAgent,
    },
    PaletteItem {
        label: "Agent Queue: Add Message",
        shortcut: "a",
        action: PaletteAction::AgentQueueAdd,
    },
    PaletteItem {
        label: "Agent Queue: Edit Selected",
        shortcut: "e",
        action: PaletteAction::AgentQueueEdit,
    },
    PaletteItem {
        label: "Agent Queue: Insert Selected into Agent",
        shortcut: "Enter",
        action: PaletteAction::AgentQueueInsert,
    },
    PaletteItem {
        label: "Agent Queue: Send Selected to Agent",
        shortcut: "Alt+Enter, s",
        action: PaletteAction::AgentQueueSend,
    },
    PaletteItem {
        label: "Agent Queue: Copy Selected",
        shortcut: "c",
        action: PaletteAction::AgentQueueCopy,
    },
    PaletteItem {
        label: "Agent Queue: Remove Selected",
        shortcut: "d, Del",
        action: PaletteAction::AgentQueueRemove,
    },
    PaletteItem {
        label: "Agent Queue: Clear All",
        shortcut: "Alt+X",
        action: PaletteAction::AgentQueueClear,
    },
    PaletteItem {
        label: "Agent Queue: Move Up",
        shortcut: "j, Shift+↑, Alt+↑",
        action: PaletteAction::AgentQueueMoveUp,
    },
    PaletteItem {
        label: "Agent Queue: Move Down",
        shortcut: "k, Shift+↓, Alt+↓",
        action: PaletteAction::AgentQueueMoveDown,
    },
    PaletteItem {
        label: "View: Toggle Mouse Capture",
        shortcut: "",
        action: PaletteAction::ToggleMouse,
    },
    PaletteItem {
        label: "View: Toggle Auto-Copy Selection",
        shortcut: "",
        action: PaletteAction::ToggleAutoCopySelection,
    },
    PaletteItem {
        label: "Settings: Edit Global (settings.json)",
        shortcut: "",
        action: PaletteAction::EditSettingsGlobal,
    },
    PaletteItem {
        label: "Settings: Edit Local (.micro-ide/settings.json)",
        shortcut: "",
        action: PaletteAction::EditSettingsLocal,
    },
    PaletteItem {
        label: "Settings: Reload",
        shortcut: "",
        action: PaletteAction::ReloadSettings,
    },
    PaletteItem {
        label: "App: Check for Updates",
        shortcut: "",
        action: PaletteAction::CheckForUpdates,
    },
    PaletteItem {
        label: "App: micro-ide Home",
        shortcut: "",
        action: PaletteAction::VisitProjectPage,
    },
    PaletteItem {
        label: "App: New Instance",
        shortcut: "",
        action: PaletteAction::NewInstance,
    },
    PaletteItem {
        label: "App: Quit",
        shortcut: "",
        action: PaletteAction::Quit,
    },
];

#[cfg(test)]
pub fn filtered_palette_items(query: &str) -> Vec<&'static PaletteItem> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return PALETTE_ITEMS.iter().collect();
    }
    PALETTE_ITEMS
        .iter()
        .filter(|item| item.label.to_lowercase().contains(&q))
        .collect()
}

pub fn format_palette_shortcut(shortcut: &str) -> String {
    shortcut
        .split(',')
        .map(|chord| {
            chord
                .trim()
                .split('+')
                .map(|part| {
                    let lower = part.trim().to_lowercase();
                    #[cfg(target_os = "macos")]
                    if lower == "alt" {
                        return "opt".to_string();
                    }
                    if let Some(num_str) = lower.strip_prefix('f')
                        && let Ok(n) = num_str.parse::<u8>()
                        && (1..=24).contains(&n)
                    {
                        return format!("F{n}");
                    }
                    lower
                })
                .collect::<Vec<_>>()
                .join("+")
        })
        .collect::<Vec<_>>()
        .join(", ")
}
