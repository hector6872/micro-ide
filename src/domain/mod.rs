//! Presentation-agnostic domain layer for micro-ide.
//!
//! Nothing inside `domain` may depend on `ratatui` or `crossterm`.

pub mod input;
pub mod json;
pub mod style;
pub mod theme;
