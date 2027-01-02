---
name: dekker
description: Write, verify, refactor, and simulate Dekker (.dk) systems code using SoA regions, ProvenId handles, value errors (T ! E), static service/layer/provide DI, and sub-second DkStore incremental checks.
Dekker Coding Agent Skill (skills/dekker/SKILL.md)

Use this skill whenever authoring, porting, testing, or optimizing Dekker (.dk) source files.

1. Fast Verification Loop (Run After Every Edit)

dekker check --agent-diag — Sub-0.2s incremental type, capability, secret, and region-aliasing check (single-line JSONL diagnostics).

dekker test — Incrementally compiles modified NativeThunks and executes only transitively affected tests via TestLedger.

dekker sim --seeds 256 — Runs deterministic virtual-layer fault-injection sweeps and ensure / law forall conservation checks.

dekker guide <topic> — Offline syntax & stdlib reference built into the dekker binary (regions, errors, services, simd, proofs).

2. Write This / Not That (Anti-Hallucination Reference)
Intent	WRITE THIS (Valid Dekker Precision C-Brace)	NOT THAT (Rejected / Hallucinated)
Immutable local binding	let count := items.Len	let count = items.len(); (E_BARE_EQ, E_SEMICOLON)
Mutable local + update	let mut total : u64 := 0 then total <- total + 1 (or total += 1)	mut total = 0; or total = total + 1
Generic / Array / Unit brackets	Slice[u8], Id[Users], f32[m / s]	Slice<u8>, Id<Users> (angle brackets are comparison operators only)
Prefix attributes	@Vectorize, @StrictEpoch, @Capability(Fs), @tail	#[derive(...)] or [Vectorize] (E_LEGACY_ATTR)
Recoverable error return	fn Load(p : Str) -> Config ! IoErr	Result<Config, IoErr> or fails { IoErr }
Runtime precondition guard	must buf.Len >= 16 else fail Truncated(16, buf.Len)	if buf.Len < 16 { panic!(...) } (panics on untrusted input are forbidden)
Release-proven static contract	require idx < world.Len / ensure result <= world.Capacity	Assuming require is just a runtime trap—in --mode=release it must be statically provable (QF_LIA)!
Cross-entity references	region Orders { Buyer : Id[Users] }	Raw pointers *User, &'a User, or Rc<RefCell<User>>
Testable I/O & Clock DI	service Fs + provide (FsMem(), ClockVirtual()) { ... }	Mocking frameworks, monkey-patching, or opening real sockets/files in unit tests
Cryptographic secrets	key : secret Slice[u8, 32] + CtEq(secret a, b)	Branching (when, must, match) or array-indexing on a secret value (E_SECRET_BRANCH)
Compound booleans	(a and b) or c	`a && b
3. Anti-Goodhart Integrity Rule (Mandatory for Optimizations & Ports)

Never replace exact semantic equality (such as Str key comparison or full cryptographic/structural validation) with lossy hash shortcuts to pass unit tests faster. Pair performance optimizations with an ensure postcondition or verify law forall equivalence check against the reference specification.
