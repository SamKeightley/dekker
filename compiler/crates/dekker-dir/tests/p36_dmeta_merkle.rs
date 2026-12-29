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

#[test]
fn bcki_and_inspect_renderers_emit_deterministic_structured_output() {
    let src = r#"
[ModulePolicy(Deterministic = true, MaxMemoryBytes = 262_144)]
namespace Demo.Inspect;

pub struct Point {
    i32 x;
    i32 y;
}

pub region Grid[16] {
    i32 cell;
}

[Capability(Clock)]
pub i32 Step(ref Grid g, in i32 delta)
    requires(delta >= 0)
    ensures(result >= 0)
{
    foreach (var id in g) {
        id.cell = delta;
    }
    return delta;
}
"#;
    let (module, dir) = parse_and_lower(src);
    let own_root = sha256(b"inspect-own");
    let pkg_root = sha256(b"inspect-pkg");
    let encoded = encode_dmeta(
        &module,
        &dir,
        "demo.inspect",
        "0.3.0",
        own_root,
        pkg_root,
        4,
        true,
        &[DmetaDepLink {
            package: "demo.core".to_string(),
            version: "0.1.0".to_string(),
            dmeta_sha256: "c".repeat(64),
            proof_merkle_root: "d".repeat(64),
            capabilities: vec!["Clock".to_string()],
        }],
    );
    let artifact = decode_dmeta(&encoded).unwrap();

    let bcki = emit_bcki_from_dmeta(&artifact);
    assert_eq!(bcki, emit_bcki_from_dmeta(&artifact));
    assert!(bcki.contains(&format!(
        "// proof_merkle_root: {}",
        sha256_to_hex(&pkg_root)
    )));
    assert!(bcki.contains("MaxMemoryBytes = 262144"));
    assert!(bcki.contains("module Demo.Inspect exports ["));
    assert!(bcki.contains("struct Point {"));
    assert!(bcki.contains("region Grid[16] {"));
    assert!(bcki.contains("fn Step("));
    assert!(bcki.contains("writes(Grid.cell)"));
    assert!(bcki.contains("require delta >= 0"));
    assert!(bcki.contains("ensure result >= 0"));

    let human = render_dmeta_inspect(&artifact, false);
    assert_eq!(human, render_dmeta_inspect(&artifact, false));
    assert!(human.contains("demo.inspect v0.3.0"));
    assert!(human.contains(&sha256_to_hex(&pkg_root)));
    assert!(human.contains("max_memory=Some(262144)"));
    assert!(human.contains("Grid[16]"));
    assert!(human.contains("Step("));
    assert!(human.contains("demo.core v0.1.0"));

    let json = render_dmeta_inspect(&artifact, true);
    assert_eq!(json, render_dmeta_inspect(&artifact, true));
    assert!(json.contains("\"format\": \"DKMETA01\""));
    assert!(json.contains("\"package\": \"demo.inspect\""));
    assert!(json.contains(&format!(
        "\"proof_merkle_root\": \"{}\"",
        sha256_to_hex(&pkg_root)
    )));
    assert!(json.contains("\"max_memory_bytes\": 262144"));
    assert!(json.contains("\"capabilities_used\": [\"Clock\"]"));
    assert!(json.contains("\"name\": \"Grid\""));
    assert!(json.contains("\"name\": \"Step\""));
    assert!(json.contains("\"package\": \"demo.core\""));
}

struct BinaryMemLoader {
    text_files: BTreeMap<PathBuf, String>,
    bin_files: BTreeMap<PathBuf, Vec<u8>>,
}

impl BinaryMemLoader {
    fn norm(p: &Path) -> PathBuf {
        p.components().collect()
    }

    fn new() -> Self {
        Self {
            text_files: BTreeMap::new(),
            bin_files: BTreeMap::new(),
        }
    }

    fn add_text(&mut self, path: &str, content: &str) {
        self.text_files
            .insert(Self::norm(Path::new(path)), content.to_string());
    }

    fn add_bin(&mut self, path: &str, bytes: Vec<u8>) {
        self.bin_files.insert(Self::norm(Path::new(path)), bytes);
    }
}

impl PackageSourceLoader for BinaryMemLoader {
    fn read_file(&mut self, path: &Path) -> io::Result<String> {
        let key = Self::norm(path);
        self.text_files
            .get(&key)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, key.display().to_string()))
    }

    fn list_dir(&mut self, path: &Path) -> io::Result<Vec<PathBuf>> {
        let dir = Self::norm(path);
        let mut out: Vec<PathBuf> = self
            .text_files
            .keys()
            .chain(self.bin_files.keys())
            .filter(|p| p.parent() == Some(dir.as_path()))
            .cloned()
            .collect();
        out.sort();
        out.dedup();
        if out.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                dir.display().to_string(),
            ));
        }
        Ok(out)
    }

    fn read_bytes(&mut self, path: &Path) -> io::Result<Vec<u8>> {
        let key = Self::norm(path);
        if let Some(b) = self.bin_files.get(&key) {
            return Ok(b.clone());
        }
        if let Some(s) = self.text_files.get(&key) {
            return Ok(s.as_bytes().to_vec());
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            key.display().to_string(),
        ))
    }
}

#[test]
fn manifest_max_memory_bytes_parsing_tightening_and_non_weakening() {
    // 1. Parsing valid `max_memory_bytes` with underscores
    let mut diags = DiagnosticBag::new();
    let manifest = parse_manifest(
        r#"
[package]
name = "demo.mem"
version = "0.1.0"

[policy]
deterministic = true
max_memory_bytes = 1_048_576
"#,
        &mut diags,
    );
    assert!(!diags.has_errors(), "{}", diags.to_human("dekker.toml"));
    assert_eq!(manifest.policy.max_memory_bytes, Some(1_048_576));

    // 2. Malformed `max_memory_bytes` in `dekker.toml` -> DK-E709
    let mut bad_diags = DiagnosticBag::new();
    let _ = parse_manifest(
        r#"
[package]
name = "demo.badmem"
version = "0.1.0"

[policy]
max_memory_bytes = "not_a_number"
"#,
        &mut bad_diags,
    );
    assert!(bad_diags
        .items()
        .iter()
        .any(|d| d.code == "DK-E709" && d.message.contains("max_memory_bytes")));

    // 3. Tightening in module (`min(mod, pkg)`) succeeds and propagates into DirPolicy
    let mut loader = BinaryMemLoader::new();
    loader.add_text(
        "pkg/dekker.toml",
        r#"
[package]
name = "demo.mem"
version = "0.1.0"

[policy]
deterministic = true
max_memory_bytes = 65_536
"#,
    );
    loader.add_text(
        "pkg/src/main.dk",
        r#"
[ModulePolicy(Deterministic = true, MaxMemoryBytes = 32_768)]
namespace Demo.Mem;
i32 Main() { return 0; }
"#,
    );
    let mut ok_diags = DiagnosticBag::new();
    let loaded = load_package_with_loader(Path::new("pkg/dekker.toml"), &mut loader, &mut ok_diags)
        .expect("tightening MaxMemoryBytes must succeed");
    let dir = lower_to_dir(&loaded.merged_module, &mut ok_diags);
    assert!(!ok_diags.has_errors(), "{}", ok_diags.to_human("pkg"));
    assert_eq!(dir.policy.max_memory_bytes, Some(32_768));

    // 4. Weakening (`MaxMemoryBytes > manifest.policy.max_memory_bytes`) -> DK-E703
    loader.add_text(
        "pkg/src/main.dk",
        r#"
[ModulePolicy(Deterministic = true, MaxMemoryBytes = 131_072)]
namespace Demo.Mem;
i32 Main() { return 0; }
"#,
    );
    let mut weak_diags = DiagnosticBag::new();
    assert!(
        load_package_with_loader(Path::new("pkg/dekker.toml"), &mut loader, &mut weak_diags)
            .is_none()
    );
    assert!(
        weak_diags
            .items()
            .iter()
            .any(|d| d.code == "DK-E703" && d.message.contains("MaxMemoryBytes")),
        "expected DK-E703 for MaxMemoryBytes weakening, got:\n{}",
        weak_diags.to_human("pkg")
    );
}

#[test]
fn manifest_loads_precompiled_dmeta_dependency_and_enforces_ceilings_and_pins() {
    let dep_src = r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Dep.Math;

[Capability(Clock)]
pub u64 ScaleValue(u64 x)
    requires(x < 1000)
    ensures(result >= x)
{
    return x + x;
}
"#;
    let (dep_mod, dep_dir) = parse_and_lower(dep_src);
    let dep_own_root = sha256(b"dep-math-own");
    let dep_proof_root = sha256(b"dep-math-pkg-root");
    let dep_proof_hex = sha256_to_hex(&dep_proof_root);
    let dep_dmeta = encode_dmeta(
        &dep_mod,
        &dep_dir,
        "dep.math",
        "0.4.0",
        dep_own_root,
        dep_proof_root,
        3,
        true,
        &[],
    );
    let dep_sha = sha256_hex(&dep_dmeta);
    let pin_prefix = &dep_sha[..16];

    // A. Direct `.dmeta` path with valid allow, require, and sha256 pin
    let mut loader = BinaryMemLoader::new();
    loader.add_text(
        "app/dekker.toml",
        &format!(
            r#"
[package]
name = "demo.app"
version = "0.1.0"
entry = "src/main.dk"

[policy]
deterministic = true
no_dynamic_growth = true

[dependencies]
"dep.math" = {{ path = "deps/dep.math.dmeta", version = "0.4.0", sha256 = "{pin_prefix}", allow = ["Clock"], require = ["Deterministic", "NoDynamicGrowth"] }}
"#
        ),
    );
    loader.add_text(
        "app/src/main.dk",
        r#"
[ModulePolicy(Deterministic = true, NoDynamicGrowth = true)]
namespace Demo.App;
using Dep.Math;
i32 Main() {
    u64 v = ScaleValue(21);
    return 0;
}
"#,
    );
    loader.add_bin("app/deps/dep.math.dmeta", dep_dmeta.clone());

    let mut diags = DiagnosticBag::new();
    let loaded = load_package_with_loader(Path::new("app/dekker.toml"), &mut loader, &mut diags)
        .unwrap_or_else(|| panic!("expected .dmeta load to pass:\n{}", diags.to_human("app")));
    assert_eq!(loaded.merged_module.namespace, "Demo.App");
    assert_eq!(loaded.dependency_proof_roots.len(), 1);
    let root = &loaded.dependency_proof_roots[0];
    assert_eq!(root.package, "dep.math");
    assert_eq!(root.version, "0.4.0");
    assert_eq!(root.dmeta_sha256, dep_sha);
    assert_eq!(
        root.proof_merkle_root.as_deref(),
        Some(dep_proof_hex.as_str())
    );
    assert_eq!(root.capabilities, vec!["Clock".to_string()]);

    let merged_dir = lower_to_dir(&loaded.merged_module, &mut diags);
    assert!(!diags.has_errors(), "{}", diags.to_human("merged"));
    assert!(merged_dir.fn_index.contains_key("ScaleValue"));
    assert!(merged_dir.fn_index.contains_key("Main"));

    // B. Directory containing `<dep.name>.dmeta` without `dekker.toml` on real filesystem (`FsPackageLoader`)
    let tmp = std::env::temp_dir().join(format!("dekker_p36_dmeta_dir_{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("src")).unwrap();
    fs::create_dir_all(tmp.join("deps").join("math_bin")).unwrap();
    fs::write(
        tmp.join("dekker.toml"),
        format!(
            r#"
[package]
name = "fs.app"
version = "0.1.0"

[dependencies]
"dep.math" = {{ path = "deps/math_bin", sha256 = "{pin_prefix}", allow = ["Clock"], require = ["Deterministic"] }}
"#
        ),
    )
    .unwrap();
    fs::write(
        tmp.join("src").join("main.dk"),
        "namespace Fs.App;\nusing Dep.Math;\ni32 Main() { u64 v = ScaleValue(5); return 0; }\n",
    )
    .unwrap();
    fs::write(
        tmp.join("deps").join("math_bin").join("dep.math.dmeta"),
        &dep_dmeta,
    )
    .unwrap();

    let mut fs_diags = DiagnosticBag::new();
    let fs_loaded = load_package(&tmp.join("dekker.toml"), &mut fs_diags)
        .unwrap_or_else(|| panic!("expected FS .dmeta dir load:\n{}", fs_diags.to_human("fs")));
    assert_eq!(fs_loaded.merged_module.namespace, "Fs.App");
    assert_eq!(
        fs_loaded.dependency_proof_roots[0]
            .proof_merkle_root
            .as_deref(),
        Some(dep_proof_hex.as_str())
    );
    let _ = fs::remove_dir_all(&tmp);

    // C. Capability ceiling violation -> DK-E702
    loader.add_text(
        "app/dekker.toml",
        r#"
[package]
name = "demo.app"
version = "0.1.0"
entry = "src/main.dk"

[dependencies]
"dep.math" = { path = "deps/dep.math.dmeta", version = "0.4.0", allow = [] }
"#,
    );
    let mut cap_diags = DiagnosticBag::new();
    assert!(
        load_package_with_loader(Path::new("app/dekker.toml"), &mut loader, &mut cap_diags)
            .is_none()
    );
    assert!(cap_diags.items().iter().any(|d| d.code == "DK-E702"));

    // D. Policy `require` violation (`ConstantTime` not set on dep) -> DK-E704
    loader.add_text(
        "app/dekker.toml",
        r#"
[package]
name = "demo.app"
version = "0.1.0"
entry = "src/main.dk"

[dependencies]
"dep.math" = { path = "deps/dep.math.dmeta", version = "0.4.0", allow = ["Clock"], require = ["ConstantTime"] }
"#,
    );
    let mut pol_diags = DiagnosticBag::new();
    assert!(
        load_package_with_loader(Path::new("app/dekker.toml"), &mut loader, &mut pol_diags)
            .is_none()
    );
    assert!(pol_diags.items().iter().any(|d| d.code == "DK-E704"));

    // E. SHA-256 pin mismatch -> DK-E705
    loader.add_text(
        "app/dekker.toml",
        r#"
[package]
name = "demo.app"
version = "0.1.0"
entry = "src/main.dk"

[dependencies]
"dep.math" = { path = "deps/dep.math.dmeta", version = "0.4.0", sha256 = "0000000000000000", allow = ["Clock"] }
"#,
    );
    let mut pin_diags = DiagnosticBag::new();
    assert!(
        load_package_with_loader(Path::new("app/dekker.toml"), &mut loader, &mut pin_diags)
            .is_none()
    );
    assert!(pin_diags.items().iter().any(|d| d.code == "DK-E705"));

    // F. Corrupt `.dmeta` artifact -> DK-E709
    let mut corrupt_dmeta = dep_dmeta.clone();
    corrupt_dmeta[DMETA_HEADER_BYTES + 10] ^= 0xFF;
    loader.add_bin("app/deps/dep.math.dmeta", corrupt_dmeta);
    loader.add_text(
        "app/dekker.toml",
        r#"
[package]
name = "demo.app"
version = "0.1.0"
entry = "src/main.dk"

[dependencies]
"dep.math" = { path = "deps/dep.math.dmeta", version = "0.4.0", allow = ["Clock"] }
"#,
    );
    let mut cor_diags = DiagnosticBag::new();
    assert!(
        load_package_with_loader(Path::new("app/dekker.toml"), &mut loader, &mut cor_diags)
            .is_none()
    );
    assert!(cor_diags.items().iter().any(|d| d.code == "DK-E709"));
}

#[test]
fn rfc6962_merkle_properties_and_transitive_sensitivity() {
    // 1. Determinism & empty root sentinel
    assert_eq!(merkle_root_sha256(&[]), sha256(b"dekker:merkle:empty:v1"));

    let a = merkle_leaf_sha256(b"ob-a");
    let b = merkle_leaf_sha256(b"ob-b");
    let c = merkle_leaf_sha256(b"ob-c");
    assert_eq!(
        merkle_root_sha256(&[a, b, c]),
        merkle_root_sha256(&[a, b, c])
    );

    // 2. Domain separation: leaf(left || right) != node(left, right)
    let mut concat = Vec::with_capacity(64);
    concat.extend_from_slice(&a);
    concat.extend_from_slice(&b);
    assert_ne!(
        merkle_leaf_sha256(&concat),
        merkle_node_sha256(&a, &b),
        "RFC-6962 domain separation must prevent leaf/internal-node forgery"
    );

    // 3. Odd-leaf promotion without duplication (prevents CVE-2012-2459)
    let root_3 = merkle_root_sha256(&[a, b, c]);
    let expected_3 = merkle_node_sha256(&merkle_node_sha256(&a, &b), &c);
    assert_eq!(root_3, expected_3);
    let root_4_dup = merkle_root_sha256(&[a, b, c, c]);
    assert_ne!(
        root_3, root_4_dup,
        "odd leaf must be promoted without duplication"
    );

    // 4. Transitive sensitivity across leaf -> mid -> root package proof roots
    let pkg_root = |ast_tag: &[u8], own: [u8; 32], dep_roots: &[[u8; 32]]| -> [u8; 32] {
        let dep_leaves: Vec<[u8; 32]> = dep_roots
            .iter()
            .map(|r| merkle_leaf_sha256(sha256_to_hex(r).as_bytes()))
            .collect();
        let dep_merkle = merkle_root_sha256(&dep_leaves);
        let mut buf = Vec::new();
        buf.extend_from_slice(b"dekker:pkg_proof_root:v1\0");
        buf.extend_from_slice(&sha256(ast_tag));
        buf.extend_from_slice(&own);
        buf.extend_from_slice(&dep_merkle);
        sha256(&buf)
    };

    let leaf_v1 = pkg_root(b"leaf", merkle_root_sha256(&[a]), &[]);
    let mid_v1 = pkg_root(b"mid", merkle_root_sha256(&[b]), &[leaf_v1]);
    let root_v1 = pkg_root(b"root", merkle_root_sha256(&[c]), &[mid_v1]);

    // Perturb a single obligation in the leaf package
    let a_perturbed = merkle_leaf_sha256(b"ob-a-mutated");
    let leaf_v2 = pkg_root(b"leaf", merkle_root_sha256(&[a_perturbed]), &[]);
    let mid_v2 = pkg_root(b"mid", merkle_root_sha256(&[b]), &[leaf_v2]);
    let root_v2 = pkg_root(b"root", merkle_root_sha256(&[c]), &[mid_v2]);

    assert_ne!(leaf_v1, leaf_v2);
    assert_ne!(mid_v1, mid_v2);
    assert_ne!(
        root_v1, root_v2,
        "changing a leaf dependency's proof_merkle_root must propagate to root package proof_merkle_root"
    );
}

#[test]
fn dmeta_verified_extern_flag_and_anti_spoofing() {
    let src = r#"
[ModulePolicy(Deterministic = true)]
namespace Demo.ExternFlag;
pub u32 DoubleIt(u32 x) requires(x < 1000) ensures(result == x + x) {
    return x + x;
}
"#;
    let (module, dir) = parse_and_lower(src);

    let verified_bytes = encode_dmeta(
        &module,
        &dir,
        "demo.extern",
        "0.1.0",
        sha256(b"own"),
        sha256(b"pkg"),
        1,
        true,
        &[],
    );
    let verified_art = decode_dmeta(&verified_bytes).expect("decode verified .dmeta");
    let verified_fn = verified_art
        .stub_module
        .functions
        .iter()
        .find(|f| f.name == "DoubleIt")
        .expect("DoubleIt stub");
    assert!(
        dekker_dir::dmeta::is_dmeta_verified_extern(verified_fn),
        "proof-verified .dmeta stub must be recognized as external verified symbol"
    );

    let unverified_bytes = encode_dmeta(
        &module,
        &dir,
        "demo.extern",
        "0.1.0",
        sha256(b"own"),
        sha256(b"pkg"),
        1,
        false,
        &[],
    );
    let unverified_art = decode_dmeta(&unverified_bytes).expect("decode unverified .dmeta");
    let unverified_fn = unverified_art
        .stub_module
        .functions
        .iter()
        .find(|f| f.name == "DoubleIt")
        .expect("DoubleIt stub");
    assert!(
        !dekker_dir::dmeta::is_dmeta_verified_extern(unverified_fn),
        "unverified .dmeta stub must stay fail-closed (not marked verified extern)"
    );

    // Spoofing `[__dmeta_verified_extern]` in user source must NEVER pass `is_dmeta_verified_extern`.
    let spoof_src = r#"
namespace Demo.Spoof;
[__dmeta_verified_extern]
pub u32 Forged(u32 x) ensures(result > x) todo;
"#;
    let (spoof_mod, _) = parse_and_lower(spoof_src);
    let forged_fn = spoof_mod
        .functions
        .iter()
        .find(|f| f.name == "Forged")
        .expect("Forged fn");
    assert!(
        !dekker_dir::dmeta::is_dmeta_verified_extern(forged_fn),
        "source-written [__dmeta_verified_extern] must never spoof a verified .dmeta extern"
    );
}
