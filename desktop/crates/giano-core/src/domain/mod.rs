//! Domain model: enums, value objects and pure comparison logic.
//!
//! Identifiers are stored in English in the database; labels shown to the user are in
//! Portuguese (`.label()`). Same rules as `src/giano/domain.py`.
//!
//! One file per entity; everything is re-exported here, so callers keep using
//! `crate::domain::X`.

mod chat;
mod choice;
mod field;
mod field_change;
mod item_change;
mod item_data;
mod item_group;
mod item_pr;
mod item_timeline;
mod item_key;
mod item_status;
mod item_type;
mod item_view;
mod note;
mod note_status;
mod priority;
mod project;
mod ranges;
mod repo_check;
mod revision;
mod revision_diff;
mod text;

pub use chat::ProjectChat;
pub use choice::{fold as fold_text, parse_choice, Choice};
pub use field::{display_value, Field, FieldValue};
pub use field_change::{compare_items, FieldChange};
pub use item_change::ItemChange;
pub use item_data::{ItemData, DIFFICULTY_MAX, DIFFICULTY_MIN};
pub use item_group::{
    group_search_snippet, group_summary, next_group_color, normalize_group_color, parse_group_number, GroupData, GroupMember, GroupStatus,
    GroupSummary, ItemGroup, GROUP_COLORS,
};
pub use item_pr::{is_github_pr, normalize_pr_url, pr_label, pr_summary, ItemPr, PrState, PrSummary, PrSummaryKind};
pub use item_key::{format_item_key, item_code, parse_item_keys, ItemKey};
pub use item_status::ItemStatus;
pub use item_timeline::{item_timeline, source_label, ItemEvent, TimelineEntry, TimelineKind};
pub use item_type::ItemType;
pub use item_view::ItemView;
pub use note::Note;
pub use note_status::NoteStatus;
pub use priority::Priority;
pub use project::{auto_archive_label, Project, AUTO_ARCHIVE_OPTIONS};
pub use ranges::{format_ranges, parse_ranges};
pub use repo_check::{CheckResult, CommitInfo, RepoCheck, TouchRelation, TouchedItem};
pub use revision::{Revision, RevisionChange};
pub use revision_diff::RevisionDiff;
pub use text::{normalize_body, normalize_code, normalize_tag, normalize_tags, split_tags};
