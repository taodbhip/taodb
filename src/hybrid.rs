//! Optional hybrid lexical-vector lane (v2.0, **default off**).
//!
//! This is **not** a semantic embedding model and does not call any LLM, network
//! service or external dependency. It is a deterministic, rebuildable bag-of-ngrams
//! count vector:
//!
//! - CJK characters → unigram + bigram features (`u:<char>`, `b:<c1><c2>`)
//! - ASCII alphanumeric/underscore runs → lowercased word feature (`w:<word>`)
//!   (length >= 2, or pure digits); CJK and ASCII runs are treated separately
//! - every feature is hashed (FNV-1a 64-bit) into one of [`HYBRID_DIM`] = 512 buckets
//!   and the bucket counts form a sparse count vector, L2-normalized
//! - similarity = cosine similarity over those vectors
//!
//! Properties:
//! - pure & deterministic: `embed(text)` is a pure function of the text, no time,
//!   no randomness, no global state;
//! - rebuildable: vectors are never persisted; `HybridCache::rebuild` can recompute
//!   every vector from raw text at any time (and a text change invalidates its
//!   cached vector automatically);
//! - lexical, not semantic: hash collisions and surface n-gram overlap are expected
//!   failure modes — the lane is an optional ranking hint, never a source of truth.
//!
//! The pipeline only consults this lane when `hybrid=true` (or the
//! `TAODB_HYBRID=1` environment variable is set); with the lane off, no result
//! changes. External embedding providers are out of scope for v2.0.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Dimension of the hashed n-gram vector.
pub const HYBRID_DIM: usize = 512;
/// Stable identifier reported in `capabilities` / diagnostics.
pub const HYBRID_METHOD: &str = "hashed-ngram-512-cosine-v1";
/// Environment variable that enables the lane when set to `1`/`true`.
pub const HYBRID_ENV_VAR: &str = "TAODB_HYBRID";
/// Weight added to the selection score per unit of cosine similarity.
pub const HYBRID_WEIGHT: f32 = 1.0;

/// Whether the hybrid lane is enabled through the environment.
pub fn env_enabled() -> bool {
    match std::env::var(HYBRID_ENV_VAR) {
        Ok(v) => {
            let t = v.trim().to_ascii_lowercase();
            t == "1" || t == "true" || t == "yes" || t == "on"
        }
        Err(_) => false,
    }
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x3040..=0x30FF | 0xAC00..=0xD7AF
    )
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Deterministic 64-bit FNV-1a (independent of `std::collections::hash_map::DefaultHasher`
/// so vectors are stable across processes, platforms and Rust versions).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Extract the raw feature stream (with repetitions, so counts are preserved).
///
/// - contiguous CJK run of length 1 → one unigram; length n>1 → n unigrams + n-1 bigrams
/// - contiguous ASCII word run → lowercased, kept when `len >= 2` or all digits
/// - everything else (punctuation, whitespace, emoji) is ignored
pub fn features(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if is_cjk(c) {
            let start = i;
            while i < chars.len() && is_cjk(chars[i]) {
                i += 1;
            }
            let run = &chars[start..i];
            for ch in run {
                out.push(format!("u:{ch}"));
            }
            for w in run.windows(2) {
                out.push(format!("b:{}{}", w[0], w[1]));
            }
        } else if is_word_char(c) {
            let start = i;
            while i < chars.len() && is_word_char(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect::<String>().to_ascii_lowercase();
            if word.chars().count() >= 2 || word.chars().all(|ch| ch.is_ascii_digit()) {
                out.push(format!("w:{word}"));
            }
        } else {
            i += 1;
        }
    }
    out
}

/// Hash a feature into `[0, HYBRID_DIM)`.
pub fn bucket(feature: &str) -> usize {
    (fnv1a64(feature.as_bytes()) % (HYBRID_DIM as u64)) as usize
}

/// L2-normalized 512-dim count vector for `text` (zero vector for empty/no-feature text).
pub fn embed(text: &str) -> Vec<f32> {
    let mut v = vec![0.0f32; HYBRID_DIM];
    for f in features(text) {
        v[bucket(&f)] += 1.0;
    }
    l2_normalize(&mut v);
    v
}

fn l2_normalize(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm.is_finite() && norm > 0.0 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

/// Cosine similarity between two vectors (0 when either is zero / dimensions differ).
pub fn cosine(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (x, y) in a.iter().zip(b.iter()) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    let denom = na.sqrt() * nb.sqrt();
    if denom.is_finite() && denom > 0.0 {
        (dot / denom).clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Pure convenience: cosine similarity between two raw texts.
pub fn text_cosine(a: &str, b: &str) -> f32 {
    if a.trim().is_empty() || b.trim().is_empty() {
        return 0.0;
    }
    cosine(&embed(a), &embed(b))
}

/// Optional, rebuildable in-memory vector cache keyed by record id.
///
/// Vectors are derived data: `rebuild` recomputes everything from raw text,
/// and `vector_for` transparently recomputes a vector when the text changes
/// (compared through a full-text FNV-1a fingerprint).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HybridCache {
    method: String,
    vectors: HashMap<String, Vec<f32>>,
    fingerprints: HashMap<String, u64>,
}

impl HybridCache {
    pub fn new() -> Self {
        Self {
            method: HYBRID_METHOD.to_string(),
            vectors: HashMap::new(),
            fingerprints: HashMap::new(),
        }
    }

    pub fn method(&self) -> &str {
        &self.method
    }

    pub fn len(&self) -> usize {
        self.vectors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.vectors.is_empty()
    }

    pub fn clear(&mut self) {
        self.vectors.clear();
        self.fingerprints.clear();
    }

    /// Drop and recompute all vectors from `(id, text)` pairs. Returns the vector count.
    pub fn rebuild<I>(&mut self, items: I) -> usize
    where
        I: IntoIterator<Item = (String, String)>,
    {
        self.clear();
        for (id, text) in items {
            self.insert(&id, &text);
        }
        self.vectors.len()
    }

    /// Insert/replace the vector for `id` from `text`.
    pub fn insert(&mut self, id: &str, text: &str) -> &[f32] {
        let fp = fnv1a64(text.as_bytes());
        self.fingerprints.insert(id.to_string(), fp);
        let v = embed(text);
        self.vectors.insert(id.to_string(), v);
        self.vectors.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Vector for `id`, recomputing it when missing or when `text` changed.
    pub fn vector_for(&mut self, id: &str, text: &str) -> &[f32] {
        let fp = fnv1a64(text.as_bytes());
        let stale = self.fingerprints.get(id).copied() != Some(fp) || !self.vectors.contains_key(id);
        if stale {
            self.insert(id, text);
        }
        self.vectors.get(id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Cached vector without recomputation, if present.
    pub fn get(&self, id: &str) -> Option<&[f32]> {
        self.vectors.get(id).map(Vec::as_slice)
    }

    /// Cosine between a precomputed query vector and `text` (cached per id).
    pub fn score(&mut self, query_vec: &[f32], id: &str, text: &str) -> f32 {
        let v = self.vector_for(id, text);
        cosine(query_vec, v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deterministic_and_normalized() {
        let a = embed("涩味在舌根漫开 apple-42");
        let b = embed("涩味在舌根漫开 apple-42");
        assert_eq!(a, b);
        assert_eq!(a.len(), HYBRID_DIM);
        let norm: f32 = a.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-4, "L2 norm should be 1, got {norm}");
    }

    #[test]
    fn empty_text_is_zero_vector() {
        let v = embed("   ，。！ ");
        assert!(v.iter().all(|x| *x == 0.0));
        assert_eq!(cosine(&v, &v), 0.0);
        assert_eq!(text_cosine("", "anything"), 0.0);
        assert_eq!(text_cosine("。。。", "。。。"), 0.0);
    }

    #[test]
    fn cjk_unigram_and_bigram_features() {
        let f = features("涩凉");
        assert!(f.contains(&"u:涩".to_string()));
        assert!(f.contains(&"u:凉".to_string()));
        assert!(f.contains(&"b:涩凉".to_string()));
        let one = features("涩");
        assert_eq!(one, vec!["u:涩".to_string()]);
    }

    #[test]
    fn ascii_words_are_lowercased_and_punctuation_dropped() {
        let f = features("Hello, WORLD! x 42 foo_bar");
        assert!(f.contains(&"w:hello".to_string()));
        assert!(f.contains(&"w:world".to_string()));
        assert!(f.contains(&"w:42".to_string()));
        assert!(f.contains(&"w:foo_bar".to_string()));
        assert!(!f.iter().any(|t| t == "w:x"), "single letters are dropped");
        assert!(!f.iter().any(|t| t.contains("hello,")));
    }

    #[test]
    fn cosine_ranks_related_text_above_unrelated() {
        let q = "记录员在邯郸酒肆发现青瓷碗";
        let related = "邯郸酒肆的青瓷碗被记录员注意到";
        let unrelated = "version control commit pipeline";
        let r = text_cosine(q, related);
        let u = text_cosine(q, unrelated);
        assert!(r > 0.2, "related cosine too low: {r}");
        assert!(r > u, "related {r} should beat unrelated {u}");
        assert!((text_cosine(q, q) - 1.0).abs() < 1e-5);
    }

    #[test]
    fn cosine_is_bounded_and_symmetric() {
        let a = embed("alpha beta gamma");
        let b = embed("beta gamma delta");
        let ab = cosine(&a, &b);
        let ba = cosine(&b, &a);
        assert!((ab - ba).abs() < 1e-6);
        assert!((-1.0..=1.0).contains(&ab));
        assert_eq!(cosine(&a, &a[..10]), 0.0, "dimension mismatch → 0");
    }

    #[test]
    fn cache_rebuilds_and_invalidates_on_text_change() {
        let mut cache = HybridCache::new();
        assert!(cache.is_empty());
        let n = cache.rebuild(vec![
            ("a".to_string(), "涩味 凉".to_string()),
            ("b".to_string(), "阳光 暖".to_string()),
        ]);
        assert_eq!(n, 2);
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.get("a").unwrap(), embed("涩味 凉").as_slice());

        let q = embed("涩味");
        let s_before = cache.score(&q, "a", "涩味 凉");
        assert!(s_before > 0.0);
        // Text changed → cached vector must be recomputed, not stale.
        let s_after = cache.score(&q, "a", "完全不同的一段文字");
        assert_eq!(cache.get("a").unwrap(), embed("完全不同的一段文字").as_slice());
        assert!(s_after < s_before);

        cache.clear();
        assert!(cache.is_empty());
    }

    #[test]
    fn hash_is_stable_across_calls() {
        assert_eq!(fnv1a64(b"taodb"), fnv1a64(b"taodb"));
        assert_ne!(fnv1a64(b"taodb"), fnv1a64(b"taodc"));
        // Known FNV-1a 64 test vector, pinned so a hidden hash change cannot
        // silently reorder the lane: FNV-1a-64("a") = 0xaf63dc4c8601ec8c.
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
