//! taodb — LLM's Hippocampus
//!
//! Store raw memories. Retrieve by time and space. No semantic understanding.

pub mod api;
pub mod crc;
pub mod mcp;
pub mod model;
pub mod recall;
pub mod store;
pub mod tenant;

pub use model::*;
pub use recall::{
    AnchorSource, SUPERSEDED_DISCOUNT, derive_narrative_anchor, derive_narrative_anchor_ex, recall_constraints,
    recall_constraints_with_meta, recall_multidimensional, recall_multidimensional_ordered, recall_narrative,
    recall_sensory, recall_window, recall_window_with_days, recall_window_with_options,
};
pub use store::{FormatInfo, Store, read_meta_for_test, remove_meta_for_test, set_meta_for_test};
pub use tenant::{ProjectConfig, Tenant, TenantManager, UserConfig};
