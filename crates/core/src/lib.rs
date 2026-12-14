//! Shared domain types for termden.
//!
//! This crate deliberately has no GPUI dependency: the daemon, the control CLI
//! and the UI all speak the same model.

pub mod config;
pub mod conversation;
pub mod layout;
pub mod model;
pub mod prompt;
pub mod state;
pub mod stats;

pub use config::{Config, Sidebar, ThemeId, TitleBar};
pub use layout::{Axis, DropZone, LayoutNode};
pub use model::{
    AGENT_COLORS, Activity, Harness, HarnessId, HarnessKind, HarnessStatus, Mail, MailKind,
    ShowItem, Showcase, Subagent, SubagentId, Workspace, WorkspaceId, agent_color,
    assign_agent_colors,
};
pub use state::AppState;
