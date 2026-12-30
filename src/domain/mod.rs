//! Presentation-agnostic domain layer for micro-ide.
//!
//! Nothing inside `domain` may depend on `ratatui` or `crossterm`.

pub mod app;
pub mod cli;
pub mod diff;
pub mod editor;
pub mod git;
pub mod input;
pub mod json;
pub mod markdown;
pub mod modals;
pub mod os;
pub mod palette;
pub mod pty;
pub mod selection;
pub mod settings;
pub mod shortcuts;
pub mod ssh;
pub mod style;
pub mod theme;
pub mod update;
