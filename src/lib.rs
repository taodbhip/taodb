//! taodb — LLM's Hippocampus
//!
//! TaoDB is the hippocampus, not the brain: it stores raw evidence, indexes by
//! time and space (and sensory anchors), and keeps lifecycle (supersede/forget/decay)
//! auditable. Meaning, judgment and creation stay with the host LLM.
//!
//! v2.0: JSON-envelope records (schema 2) with orthogonal axes
//! (kind × scope × time × retention × provenance × version), four-part time,
//! links, constraint tiers + token-budgeted brief, unified recall pipeline,
//! forgetting ladder + append-only audit, capture inbox + derived consolidation,
//! daemon (local socket), Team/ACL (HTTP), and an optional lexical-vector hybrid lane.

pub mod api;
pub mod audit;
pub mod brief;
pub mod client;
pub mod crc;
pub mod crypto;
pub mod daemon;
pub mod hash;
pub mod hybrid;
pub mod ids;
pub mod license;
pub mod mcp;
pub mod model;
pub mod pipeline;
pub mod recall;
pub mod schema;
pub mod store;
pub mod team;
pub mod tenant;

pub use client::DaemonClient;
pub use model::*;
pub use recall::{
    AnchorSource, SUPERSEDED_DISCOUNT, derive_narrative_anchor, derive_narrative_anchor_ex, recall_constraints,
    recall_constraints_with_meta, recall_constraints_with_meta_opts, recall_multidimensional,
    recall_multidimensional_ordered, recall_multidimensional_with_options, recall_narrative,
    recall_narrative_with_options, recall_sensory, recall_sensory_with_options, recall_window, recall_window_with_days,
    recall_window_with_options, tokenize_text,
};
pub use schema::*;
pub use store::{FormatInfo, Store, read_meta_for_test, remove_meta_for_test, set_meta_for_test};
pub use team::{TeamConfig, TeamMember, TeamStore};
pub use tenant::{ProjectConfig, ProjectShare, Role, Tenant, TenantManager, UserConfig};
