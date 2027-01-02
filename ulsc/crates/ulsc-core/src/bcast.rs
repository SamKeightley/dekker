//! 64-Byte Aligned BCAST 3-Plane Wire Container & 4-Tier Red-Green Merkle Digests.
//! Reconciles Spec 05 BCAST Planes 0..2 with Dekker `DkStore` 4-tier incremental caching.

use crate::hash::{Digest256, MerkleHasher};
use crate::node::{Opcode, UlscArena};
use crate::symbol::{SymId, WordInterner};
use crate::trivia::TriviaSidecar;

pub const BCAST_MAGIC: [u8; 8] = *b"BCAST\x00\x01\x00";

/// Four-Tier Red-Green Incremental Cache Digests (`DkStore` + `BCAST` unification).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FourTierDigests {
    /// Tier 1: Parameter/return layouts & calling convention (`abi_hash`).
    pub abi_hash: Digest256,
    /// Tier 2: Inferred or declared algebraic effect & capability row (`effect_hash`).
    pub effect_hash: Digest256,
    /// Tier 3: Refinement `where`/`requires`/`ensures` contract clauses (`contract_hash`).
    pub contract_hash: Digest256,
    /// Tier 4: Plane-0 De Bruijn alpha-normalized RVSDG body (`semantic_root_hash`).
    pub semantic_root_hash: Digest256,
}

/// Exact 64-byte header for `.bcast` / `.csc` artifacts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct BcastHeader {
    pub magic: [u8; 8],
    pub semantic_root_hash: [u8; 32],
    pub plane0_offset: u32,
    pub plane0_len: u32,
    pub plane1_offset: u32,
    pub plane1_len: u32,
    pub plane2_offset: u32,
    pub plane2_len: u32,
}

const _: () = assert!(core::mem::size_of::<BcastHeader>() == 64);

#[derive(Debug, Clone)]
pub struct BcastArtifact {
    pub header: BcastHeader,
    pub digests: FourTierDigests,
    pub wire_bytes: Vec<u8>,
}

fn encode_plane1_symbols(symbols: &WordInterner) -> Vec<u8> {
    let mut plane1 = Vec::new();
    let sym_count = u32::try_from(symbols.len()).expect("BCAST symbol count fits u32");
    plane1.extend_from_slice(&sym_count.to_le_bytes());
    for idx in 0..sym_count {
        let wv = symbols.resolve(SymId(idx));
        let joined = wv.words.join("_");
        let bytes = joined.as_bytes();
        let len_u32 = u32::try_from(bytes.len()).expect("BCAST symbol byte length fits u32");
        plane1.extend_from_slice(&len_u32.to_le_bytes());
        plane1.extend_from_slice(bytes);
    }
    plane1
}

fn encode_plane2_trivia(trivia: &TriviaSidecar) -> Vec<u8> {
    let mut plane2 = Vec::new();
    let triv_count = u32::try_from(trivia.by_node.len()).expect("BCAST trivia count fits u32");
    plane2.extend_from_slice(&triv_count.to_le_bytes());
    for (nid, nt) in &trivia.by_node {
        plane2.extend_from_slice(&nid.0.to_le_bytes());
        let doc_joined = nt.doc_lines.join("\n");
        let doc_len = u32::try_from(doc_joined.len()).expect("BCAST trivia doc length fits u32");
        plane2.extend_from_slice(&doc_len.to_le_bytes());
        plane2.extend_from_slice(doc_joined.as_bytes());
    }
    plane2
}

impl BcastArtifact {
    /// Encodes Plane 0 (Semantic RVSDG), Plane 1 (`WordVec` Ledger), and Plane 2 (Anchored Trivia).
    /// Note that `Origin::Inferred` vs `Origin::Explicit` is masked out of Plane-0 hashing so
    /// materializing inferred annotations never changes `semantic_root_hash`.
    ///
    /// # Panics
    /// Panics only if serialized BCAST plane or symbol lengths exceed `u32::MAX` (4 GiB).
    #[must_use]
    pub fn encode(
        arena: &UlscArena,
        symbols: &WordInterner,
        trivia: &TriviaSidecar,
        effect_syms: &[SymId],
    ) -> Self {
        let mut plane0 = Vec::with_capacity(arena.nodes.len() * 16);
        let mut abi_h = MerkleHasher::new(b"ULSC-ABI-V1");
        let mut contract_h = MerkleHasher::new(b"ULSC-CONTRACT-V1");

        for n in &arena.nodes {
            let canonical_flags = n.flags.0 & !0x40;
            plane0.push(n.opcode as u8);
            plane0.push(canonical_flags);
            plane0.extend_from_slice(&n.type_id.to_le_bytes());
            plane0.extend_from_slice(&n.in_a.to_le_bytes());
            plane0.extend_from_slice(&n.in_b.to_le_bytes());
            plane0.extend_from_slice(&n.in_c.to_le_bytes());

            if matches!(n.opcode, Opcode::Param | Opcode::FnRegion) {
                abi_h.update(&[n.opcode as u8, canonical_flags]);
                abi_h.update(&n.type_id.to_le_bytes());
            }
            if matches!(n.opcode, Opcode::Contract | Opcode::MustGuard) {
                contract_h.update(&n.in_a.to_le_bytes());
                contract_h.update(&n.in_b.to_le_bytes());
            }
        }
        for &c in &arena.int_constants {
            plane0.extend_from_slice(&c.to_le_bytes());
        }

        let mut body_h = MerkleHasher::new(b"ULSC-PLANE0-V1");
        body_h.update(&plane0);
        let semantic_root_hash = body_h.finalize();

        let mut eff_h = MerkleHasher::new(b"ULSC-EFFECTS-V1");
        for &e in effect_syms {
            eff_h.update(symbols.resolve(e).words.join("_").as_bytes());
        }

        let plane1 = encode_plane1_symbols(symbols);
        let plane2 = encode_plane2_trivia(trivia);

        let p0_off = 64u32;
        let p0_len = u32::try_from(plane0.len()).expect("BCAST Plane 0 fits u32");
        let p1_off = p0_off + p0_len;
        let p1_len = u32::try_from(plane1.len()).expect("BCAST Plane 1 fits u32");
        let p2_off = p1_off + p1_len;
        let p2_len = u32::try_from(plane2.len()).expect("BCAST Plane 2 fits u32");

        let header = BcastHeader {
            magic: BCAST_MAGIC,
            semantic_root_hash: semantic_root_hash.0,
            plane0_offset: p0_off,
            plane0_len: p0_len,
            plane1_offset: p1_off,
            plane1_len: p1_len,
            plane2_offset: p2_off,
            plane2_len: p2_len,
        };

        let mut wire = Vec::with_capacity(64 + plane0.len() + plane1.len() + plane2.len());
        wire.extend_from_slice(&header.magic);
        wire.extend_from_slice(&header.semantic_root_hash);
        wire.extend_from_slice(&header.plane0_offset.to_le_bytes());
        wire.extend_from_slice(&header.plane0_len.to_le_bytes());
        wire.extend_from_slice(&header.plane1_offset.to_le_bytes());
        wire.extend_from_slice(&header.plane1_len.to_le_bytes());
        wire.extend_from_slice(&header.plane2_offset.to_le_bytes());
        wire.extend_from_slice(&header.plane2_len.to_le_bytes());
        wire.extend_from_slice(&plane0);
        wire.extend_from_slice(&plane1);
        wire.extend_from_slice(&plane2);

        Self {
            header,
            digests: FourTierDigests {
                abi_hash: abi_h.finalize(),
                effect_hash: eff_h.finalize(),
                contract_hash: contract_h.finalize(),
                semantic_root_hash,
            },
            wire_bytes: wire,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{Cap, NodeFlags, Opcode, Origin, Stratum, UlscNode};

    #[test]
    fn trivia_and_symbol_renames_preserve_semantic_root_hash() {
        let mut arena = UlscArena::with_capacity(4);
        let p0 = arena.push_node(UlscNode {
            opcode: Opcode::Param,
            flags: NodeFlags::pack(Cap::Val, Stratum::S0FrameLocal, Origin::Inferred, true),
            type_id: 1,
            in_a: 0,
            in_b: 0,
            in_c: 0,
        });
        let _ret = arena.push_node(UlscNode {
            opcode: Opcode::ReturnVal,
            flags: NodeFlags::pack(Cap::Val, Stratum::S1CallerDps, Origin::Explicit, true),
            type_id: 1,
            in_a: p0.0,
            in_b: 0,
            in_c: 0,
        });

        let mut syms_dek = WordInterner::default();
        syms_dek.intern("rawStream");
        let mut triv_dek = TriviaSidecar::default();
        triv_dek.attach_doc(p0, "C# style doc comment");

        let mut syms_pyk = WordInterner::default();
        syms_pyk.intern("renamed_input_buffer");
        let mut triv_pyk = TriviaSidecar::default();
        triv_pyk.attach_doc(p0, "Completely different Python comment!");

        let a1 = BcastArtifact::encode(&arena, &syms_dek, &triv_dek, &[]);
        let a2 = BcastArtifact::encode(&arena, &syms_pyk, &triv_pyk, &[]);

        assert_eq!(a1.digests.semantic_root_hash, a2.digests.semantic_root_hash);
        assert_eq!(a1.digests.abi_hash, a2.digests.abi_hash);
    }
}
