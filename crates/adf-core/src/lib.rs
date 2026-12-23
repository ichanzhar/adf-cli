//! Everything `adf` knows about Atlassian Document Format (ADF).
//!
//! No network and no secrets live here, so the whole crate can be tested on
//! saved JSON files.
//!
//! - [`markdown::to_adf`]: Markdown to ADF
//! - [`render::to_edit`]: ADF to Markdown that converts back without loss
//! - [`render::to_view`]: ADF to compact text for reading
//! - [`rules`]: drop, highlight or flatten text by its style
//! - [`merge::merge`]: keep untouched original nodes when saving an edit

pub mod color;
pub mod diff;
pub mod inline;
pub mod markdown;
pub mod merge;
pub mod node;
pub mod render;
pub mod rules;
