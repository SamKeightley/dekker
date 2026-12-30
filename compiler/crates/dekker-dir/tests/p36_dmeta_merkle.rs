#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use dekker_dir::dmeta::{
    decode_dmeta, emit_bcki_from_dmeta, encode_dmeta, render_dmeta_inspect, DmetaDepLink,
    DmetaError, DMETA_FLAG_CONSTANT_TIME, DMETA_FLAG_DETERMINISTIC, DMETA_FLAG_NO_DYNAMIC_GROWTH,
    DMETA_FLAG_PROOF_VERIFIED, DMETA_HEADER_BYTES, DMETA_MAGIC, SEC_TRAILER_SHA256,
};
use dekker_dir::manifest::{
    load_package, load_package_with_loader, parse_manifest, PackageSourceLoader,
};
use dekker_dir::sha256::{
    hex_to_sha256, merkle_leaf_sha256, merkle_node_sha256, merkle_root_sha256, sha256, sha256_hex,
    sha256_to_hex,
};
use dekker_dir::{canonical_proof_interface_sha256, lower_to_dir, ColumnAccess};
use dekker_front::ast::RegionMember;
use dekker_front::diag::DiagnosticBag;
use dekker_front::parser::parse_module;

fn parse_and_lower(src: &str) -> (dekker_front::ast::Module, dekker_dir::DirModule) {
    let mut diags = DiagnosticBag::new();
    let module = parse_module(src, &mut diags);
    let dir = lower_to_dir(&module, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("test.dk"));
    (module, dir)
}

#[test]
fn dmeta_roundtrip_is_deterministic_and_preserves_full_contract_interface() {
    let src = r#"
[ModulePolicy(
    Environment = Std.Env.Sys,
    Deterministic = true,
    ConstantTime = true,
    NoDynamicGrowth = true,
    MaxStackBytes = 4096,
    MaxMemoryBytes = 131_072,
    MaxSolverMs = 500,
    ForbidCapabilities = [Capability.Net]
)]
namespace Acme.Telemetry;

pub unit Meters;
pub type PositiveU32 = u32 where self > 0;
pub const u32 MaxItems = 64;

pub enum Status : u8 {
    Ok = 0,
    Fault = 1
}

[Endian(Big)]
pub wire struct PacketHeader {
    u16 kind;
    u16 length;
}

pub interface Measurable {
    u32 Measure(in u32 sample)
        requires(sample > 0)
        ensures(result >= 1);
}

[Monotonic]
pub region Sensors[64] {
    u32 reading;
    ghost u32 shadowCount;
}

u32 PrivateHelper(u32 x) {
    return x + 1;
}

pub ghost u32 SpecSum(u32 a, u32 b) {
    return a + b;
}

[Capability(Clock)]
pub u32 RecordReading(ref Sensors s, in u32 val)
    requires(val > 0)
    ensures(result >= val)
{
    foreach (var id in s) {
        id.reading = val;
    }
    return PrivateHelper(val);
}
"#;
    let (module, dir) = parse_and_lower(src);
    let own_root = sha256(b"own-obligations-root");
    let pkg_root = sha256(b"pkg-proof-root");
    let dep_links = vec![
        DmetaDepLink {
            package: "acme.z_dep".to_string(),
            version: "0.2.0".to_string(),
            dmeta_sha256: "b".repeat(64),
            proof_merkle_root: "2".repeat(64),
            capabilities: vec!["Fs".to_string(), "Clock".to_string()],
        },
        DmetaDepLink {
            package: "acme.a_dep".to_string(),
            version: "0.1.0".to_string(),
            dmeta_sha256: "a".repeat(64),
            proof_merkle_root: "1".repeat(64),
            capabilities: vec![],
        },
    ];
    let dep_links_reversed = vec![dep_links[1].clone(), dep_links[0].clone()];

    let bytes1 = encode_dmeta(
        &module,
        &dir,
        "acme.telemetry",
        "1.2.3",
        own_root,
        pkg_root,
        7,
        true,
        &dep_links,
    );
    let bytes2 = encode_dmeta(
        &module,
        &dir,
        "acme.telemetry",
        "1.2.3",
        own_root,
        pkg_root,
        7,
        true,
        &dep_links_reversed,
    );

    assert_eq!(
        bytes1, bytes2,
        "encoding twice (even with reordered dep_links) must be byte-for-byte identical"
    );
    assert!(bytes1.len() > DMETA_HEADER_BYTES + 37);
    assert_eq!(&bytes1[0..8], DMETA_MAGIC);

    let artifact = decode_dmeta(&bytes1).expect("decode_dmeta must succeed");
    assert_eq!(artifact.package_name, "acme.telemetry");
    assert_eq!(artifact.version, "1.2.3");
    assert_eq!(artifact.namespace, "Acme.Telemetry");
    assert_ne!(artifact.flags & DMETA_FLAG_DETERMINISTIC, 0);
    assert_ne!(artifact.flags & DMETA_FLAG_CONSTANT_TIME, 0);
    assert_ne!(artifact.flags & DMETA_FLAG_NO_DYNAMIC_GROWTH, 0);
    assert_ne!(artifact.flags & DMETA_FLAG_PROOF_VERIFIED, 0);

    let expected_ast = hex_to_sha256(&dir.ast_sha256).unwrap();
    let expected_iface = hex_to_sha256(&canonical_proof_interface_sha256(&module, &dir)).unwrap();
    assert_eq!(artifact.ast_sha256, expected_ast);
    assert_eq!(artifact.interface_sha256, expected_iface);
    assert_eq!(artifact.own_obligations_merkle_root, own_root);
    assert_eq!(artifact.proof_merkle_root, pkg_root);
    assert_eq!(artifact.obligation_count, 7);
    assert_eq!(artifact.capabilities_used, vec!["Clock".to_string()]);

    // Dep links sorted deterministically by package name & capabilities sorted inside each link
    assert_eq!(artifact.dep_links.len(), 2);
    assert_eq!(artifact.dep_links[0].package, "acme.a_dep");
    assert_eq!(artifact.dep_links[1].package, "acme.z_dep");
    assert_eq!(
        artifact.dep_links[1].capabilities,
        vec!["Clock".to_string(), "Fs".to_string()]
    );

    // Exported types/regions/functions preserved; private helper excluded
    let stub = &artifact.stub_module;
    assert_eq!(stub.units.len(), 1);
    assert_eq!(stub.units[0].name, "Meters");
    assert_eq!(stub.type_aliases.len(), 1);
    assert_eq!(stub.type_aliases[0].name, "PositiveU32");
    assert_eq!(
        stub.type_aliases[0].base_ty.refinement.as_deref(),
        Some("self > 0")
    );
    assert_eq!(stub.consts.len(), 1);
    assert_eq!(stub.consts[0].name, "MaxItems");
    assert_eq!(stub.enums.len(), 1);
    assert_eq!(stub.enums[0].name, "Status");
    assert_eq!(stub.structs.len(), 1);
    assert!(stub.structs[0].is_wire);
    assert_eq!(stub.interfaces.len(), 1);
    assert_eq!(stub.interfaces[0].name, "Measurable");
    assert_eq!(stub.regions.len(), 1);
    assert_eq!(stub.regions[0].name, "Sensors");
    assert_eq!(stub.regions[0].capacity, 64);
    assert!(stub.regions[0].members.iter().any(|m| {
        matches!(m, RegionMember::Column(c) if c.name == "shadowCount" && c.is_ghost)
    }));

    assert!(
        !stub.functions.iter().any(|f| f.name == "PrivateHelper"),
        "private function must not leak into `.dmeta`"
    );
    let rec_fn = stub
        .functions
        .iter()
        .find(|f| f.name == "RecordReading")
        .expect("exported RecordReading present");
    assert!(rec_fn.is_pub);
    assert!(!rec_fn.is_ghost);
    assert_eq!(rec_fn.contracts.len(), 2);
    assert!(stub
        .functions
        .iter()
        .any(|f| f.name == "SpecSum" && f.is_ghost && f.is_pub));

    // Re-lowering decoded `stub_module` succeeds and preserves policy + column effects
    let mut relower_diags = DiagnosticBag::new();
    let relowered = lower_to_dir(stub, &mut relower_diags);
    assert!(
        !relower_diags.has_errors(),
        "re-lowering stub_module failed:\n{}",
        relower_diags.to_human("stub.dk")
    );
    assert_eq!(relowered.policy.max_memory_bytes, Some(131_072));
    assert_eq!(relowered.policy.max_stack_bytes, Some(4096));
    assert_eq!(relowered.policy.max_solver_ms, Some(500));
    assert!(relowered.policy.deterministic);
    assert!(relowered.policy.constant_time);
    assert!(relowered.policy.no_dynamic_growth);
    assert!(relowered.wire_layouts.contains_key("PacketHeader"));
    let rec_dir_fn = &relowered.functions[relowered.fn_index["RecordReading"]];
    assert!(rec_dir_fn.inferred_effects.iter().any(|e| {
        e.region == "Sensors" && e.column == "reading" && e.access == ColumnAccess::Write
    }));
}

#[test]
fn dmeta_decoder_fails_closed_on_corruption() {
    let src = r#"
[ModulePolicy(Deterministic = true)]
namespace Demo.Corrupt;
pub u32 Add(u32 a, u32 b) { return a + b; }
"#;
    let (module, dir) = parse_and_lower(src);
    let encoded = encode_dmeta(
        &module,
        &dir,
        "demo.corrupt",
        "0.1.0",
        sha256(b"own"),
        sha256(b"pkg"),
        1,
        true,
        &[],
    );

    // 1. Bad magic
    let mut bad_magic = encoded.clone();
    bad_magic[0] = b'X';
    assert_eq!(decode_dmeta(&bad_magic).unwrap_err(), DmetaError::BadMagic);

    // 2. Truncated buffers (< 8 bytes, < 108 bytes, mid-section, trailing garbage)
    assert_eq!(
        decode_dmeta(&encoded[..4]).unwrap_err(),
        DmetaError::Truncated
    );
    assert_eq!(
        decode_dmeta(&encoded[..50]).unwrap_err(),
        DmetaError::Truncated
    );
    assert_eq!(
        decode_dmeta(&encoded[..encoded.len() - 10]).unwrap_err(),
        DmetaError::Truncated
    );
    let mut trailing = encoded.clone();
    trailing.push(0x00);
    assert_eq!(decode_dmeta(&trailing).unwrap_err(), DmetaError::Truncated);

    // 3. Flipped 1 byte in section payload -> ChecksumMismatch
    let mut flipped_payload = encoded.clone();
    let payload_idx = DMETA_HEADER_BYTES + 8;
    flipped_payload[payload_idx] ^= 0x01;
    assert_eq!(
        decode_dmeta(&flipped_payload).unwrap_err(),
        DmetaError::ChecksumMismatch
    );

    // 4. Flipped 1 byte in header (ast_sha256) -> ChecksumMismatch
    let mut flipped_header = encoded.clone();
    flipped_header[20] ^= 0x80;
    assert_eq!(
        decode_dmeta(&flipped_header).unwrap_err(),
        DmetaError::ChecksumMismatch
    );

    // 5. Missing trailer section -> ChecksumMismatch
    let without_trailer = &encoded[..encoded.len() - 37];
    assert_eq!(
        decode_dmeta(without_trailer).unwrap_err(),
        DmetaError::ChecksumMismatch
    );

    // 6. Unknown section tag (both in-place and with freshly recomputed trailer)
    let mut unknown_inplace = encoded.clone();
    unknown_inplace[DMETA_HEADER_BYTES] = 0x77;
    assert_eq!(
        decode_dmeta(&unknown_inplace).unwrap_err(),
        DmetaError::UnknownSection(0x77)
    );

    let mut unknown_signed = without_trailer.to_vec();
    unknown_signed.push(0x66);
    unknown_signed.extend_from_slice(&2u32.to_le_bytes());
    unknown_signed.extend_from_slice(&[0xAA, 0xBB]);
    let digest = sha256(&unknown_signed);
    unknown_signed.push(SEC_TRAILER_SHA256);
    unknown_signed.extend_from_slice(&32u32.to_le_bytes());
    unknown_signed.extend_from_slice(&digest);
    assert_eq!(
        decode_dmeta(&unknown_signed).unwrap_err(),
        DmetaError::UnknownSection(0x66)
    );

    // 7. Invalid UTF-8 inside section with valid recomputed trailer -> InvalidUtf8
    let mut bad_utf8 = without_trailer.to_vec();
    // Package name starts at DMETA_HEADER_BYTES + 5 (section header) + 4 (string len)
    let str_byte_idx = DMETA_HEADER_BYTES + 9;
    bad_utf8[str_byte_idx] = 0xFF;
    let utf8_digest = sha256(&bad_utf8);
    bad_utf8.push(SEC_TRAILER_SHA256);
    bad_utf8.extend_from_slice(&32u32.to_le_bytes());
    bad_utf8.extend_from_slice(&utf8_digest);
    assert_eq!(
        decode_dmeta(&bad_utf8).unwrap_err(),
        DmetaError::InvalidUtf8
    );
}

