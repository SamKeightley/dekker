//! Segmented Word-Vector Identifier Canonicalization (`WordVec` & `WordInterner`).
//! Eliminates cross-language casing wars (`IngestPacketBatch` <-> `ingest_packet_batch`).

use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct SymId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(transparent)]
pub struct AcronymMask(pub u32);

impl AcronymMask {
    #[must_use]
    pub const fn is_acronym(self, word_idx: usize) -> bool {
        word_idx < 32 && ((self.0 >> word_idx) & 1) != 0
    }

    pub fn mark(&mut self, word_idx: usize) {
        if word_idx < 32 {
            self.0 |= 1 << word_idx;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CasingStyle {
    PascalCase,
    CamelCase,
    SnakeCase,
    UpperSnakeCase,
}

const KNOWN_ACRONYMS: &[&str] = &[
    "simd", "mmu", "io", "kib", "mib", "gib", "abi", "tls", "cpu", "gpu", "id", "dma", "ffi",
];

const VERBATIM_PRIMITIVES: &[&str] = &[
    "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "f32", "f64",
    "bool", "KiB",
];

/// Canonical skin-neutral identifier tuple.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WordVec {
    pub words: Vec<String>,
    pub acronyms: u32,
    pub verbatim_lock: Option<String>,
}

impl WordVec {
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        if VERBATIM_PRIMITIVES.contains(&raw) || raw.starts_with("__") {
            return Self {
                words: vec![raw.to_ascii_lowercase()],
                acronyms: 0,
                verbatim_lock: Some(raw.to_owned()),
            };
        }
        let segments: Vec<String> = if raw.contains('_') {
            raw.split('_')
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase)
                .collect()
        } else {
            split_camel_or_pascal(raw)
        };

        let mut mask = AcronymMask::default();
        for (i, w) in segments.iter().enumerate() {
            if KNOWN_ACRONYMS.contains(&w.as_str()) {
                mask.mark(i);
            }
        }
        Self {
            words: segments,
            acronyms: mask.0,
            verbatim_lock: None,
        }
    }

    #[must_use]
    pub fn format(&self, style: CasingStyle) -> String {
        if let Some(v) = &self.verbatim_lock {
            return v.clone();
        }
        let mask = AcronymMask(self.acronyms);
        match style {
            CasingStyle::SnakeCase => self.words.join("_"),
            CasingStyle::UpperSnakeCase => self
                .words
                .iter()
                .map(|w| w.to_ascii_uppercase())
                .collect::<Vec<_>>()
                .join("_"),
            CasingStyle::PascalCase => self
                .words
                .iter()
                .enumerate()
                .map(|(i, w)| {
                    if mask.is_acronym(i) {
                        w.to_ascii_uppercase()
                    } else {
                        capitalize_ascii(w)
                    }
                })
                .collect(),
            CasingStyle::CamelCase => {
                let mut out = String::new();
                for (i, w) in self.words.iter().enumerate() {
                    if i == 0 {
                        out.push_str(w);
                    } else if mask.is_acronym(i) {
                        out.push_str(&w.to_ascii_uppercase());
                    } else {
                        out.push_str(&capitalize_ascii(w));
                    }
                }
                out
            }
        }
    }
}

fn capitalize_ascii(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
    }
}

fn split_camel_or_pascal(raw: &str) -> Vec<String> {
    let bytes = raw.as_bytes();
    let mut words = Vec::new();
    let mut start = 0;
    for i in 1..bytes.len() {
        let prev = bytes[i - 1];
        let curr = bytes[i];
        let next_is_lower = i + 1 < bytes.len() && bytes[i + 1].is_ascii_lowercase();

        let boundary = (prev.is_ascii_lowercase() || prev.is_ascii_digit())
            && curr.is_ascii_uppercase()
            || (prev.is_ascii_uppercase() && curr.is_ascii_uppercase() && next_is_lower);
        if boundary {
            words.push(raw[start..i].to_ascii_lowercase());
            start = i;
        }
    }
    if start < raw.len() {
        words.push(raw[start..].to_ascii_lowercase());
    }
    words
}

/// Deduplicated Plane-1 symbol table mapping `SymId <-> WordVec`.
#[derive(Debug, Clone, Default)]
pub struct WordInterner {
    entries: Vec<WordVec>,
    lookup: BTreeMap<Vec<String>, SymId>,
}

impl WordInterner {
    /// Interns a raw identifier in any skin casing into a canonical `SymId`.
    ///
    /// # Panics
    /// Panics if the symbol table exceeds `u32::MAX` unique word vectors.
    pub fn intern(&mut self, raw: &str) -> SymId {
        let wv = WordVec::parse(raw);
        if let Some(&id) = self.lookup.get(&wv.words) {
            return id;
        }
        let id = SymId(u32::try_from(self.entries.len()).expect("symbol table overflow"));
        self.lookup.insert(wv.words.clone(), id);
        self.entries.push(wv);
        id
    }

    #[must_use]
    pub fn resolve(&self, id: SymId) -> &WordVec {
        &self.entries[id.0 as usize]
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_skin_identifiers_unify_to_same_sym_id() {
        let mut interner = WordInterner::default();
        let a = interner.intern("IngestPacketBatch");
        let b = interner.intern("ingest_packet_batch");
        let c = interner.intern("ingestPacketBatch");
        assert_eq!(a, b);
        assert_eq!(b, c);

        let wv = interner.resolve(a);
        assert_eq!(wv.format(CasingStyle::PascalCase), "IngestPacketBatch");
        assert_eq!(wv.format(CasingStyle::CamelCase), "ingestPacketBatch");
        assert_eq!(wv.format(CasingStyle::SnakeCase), "ingest_packet_batch");
    }
}
