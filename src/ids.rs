//! Strict identifier validation for user/project IDs and path-safe lookups.

use anyhow::{Result, bail};

/// IDs are used as directory names, so they must be a single safe path
/// component. We intentionally allow only ASCII letters, digits, '.', '_' and
/// '-', reject leading dots and any path separator or traversal sequence.
pub fn validate_id(kind: &str, id: &str) -> Result<()> {
    if id.is_empty() {
        bail!("{kind} id must not be empty");
    }
    if id.len() > 64 {
        bail!("{kind} id is too long (max 64 bytes)");
    }
    if id == "." || id == ".." || id.starts_with('.') {
        bail!("{kind} id must not start with '.' or be '.'/'..'");
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
    {
        bail!("{kind} id may contain only ASCII letters, digits, '.', '_' and '-'");
    }
    if id.contains("..") {
        bail!("{kind} id must not contain '..'");
    }
    Ok(())
}

/// Validate a user/project pair and return a clear error.
pub fn validate_pair(user_id: &str, project_id: &str) -> Result<()> {
    validate_id("user", user_id)?;
    validate_id("project", project_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_safe_ids() {
        for id in ["alice", "default", "p1", "my-project", "user_1", "v1.2", "A-Z_09"] {
            assert!(validate_id("user", id).is_ok(), "should accept {id}");
        }
    }

    #[test]
    fn rejects_unsafe_ids() {
        for id in [
            "",
            ".",
            "..",
            ".hidden",
            "../bob",
            "a/b",
            "a\\b",
            "a b",
            "a\0b",
            "é",
            &"x".repeat(65),
        ] {
            assert!(validate_id("project", id).is_err(), "should reject {id:?}");
        }
    }
}
