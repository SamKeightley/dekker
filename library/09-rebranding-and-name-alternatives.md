# Volume 09 — Rebranding, Name Alternatives & Dekker ↔ Binchkn Precision C-Brace Harmonization

> **Source Session:** `New Language Dev` Notebook — *Rebranding and Name Alternatives* (`https://gemini.google.com/app/5d3e46e994da9f1e`)  
> **Companion Executable Snippets:** ``./snippets/unified_precision_c_brace/`` (`./snippets/unified_precision_c_brace/`)

---

I've had an image made for the branding of this, leaning towards a rename called RPLC, Replicant or something more unique if you can think of any. the logo and banner are here.


The visual identity looks sharp—it reads immediately like an industrial, aerospace-grade systems toolchain rather than generic dev-tool branding.
image_0f2359.jpg
+ 1

Feedback on the Logo & Banner

The [ ] brackets carry real architectural meaning: Framing the mark inside bold square brackets visually encodes the language's core primitives—guard-paged memory regions, slices, and declarative attributes like [Static] and [Tmr]—making the icon conceptually tied to the compiler rather than purely decorative.
image_0f2359.jpg
+ 2

Strong silhouette with one small scaling caveat: The geometric R split by the crimson diagonal slash pops cleanly against pure black and evokes precision and column separation. At tiny sizes (16×16 favicons or terminal tabs), the needle-thin tips of the red slash will antialias and fade, so keeping a slightly thicker uniform-stroke favicon variant will preserve its punch.
image_0f2359.jpg
+ 1

One copy tweak on the banner: C# ERGONOMICS // SUB-ASSEMBLY SPEED // PROVABLE MEMORY SAFETY has great rhythm, but "SUB-ASSEMBLY SPEED" can be misread by pedantic systems engineers as "slower than assembly" (like "sub-par") or confused with mechanical "sub-assemblies". Swapping that middle clause to BEYOND-ASSEMBLY SPEED or EXCEEDS-ASSEMBLY SPEED removes the ambiguity while matching the exact technical claim.
image_0f2359.jpg
+ 1

Candid Take on RPLC and Replicant

RPLC — Looks awesome in that wide geometric typeface on the banner and makes a clean 4-letter CLI (rplc build, rplc prove). The friction points are spoken pronunciation ("Are-Pee-El-See" vs. "Replic" vs. "Replace"), mental overlap with REPL and industrial PLCs, and two existing minor collisions: rPLC (a Rust-based PLC programming project for Linux) and rplc (the compiler binary for Reverse Polish Lisp 2).
image_0f2359.jpg

Replicant — A clever nod evolving out of Dekker (Deckard → Replicant), fitting both the "more human than human" ergonomics-over-bare-metal ethos and literal features like [Tmr] replication and [Replicated] CRDTs. Its main drawback is heavy search and trademark noise: Replicant is already a major enterprise voice-AI company and a well-known free Android OS distribution, so searching "Replicant docs" or "Replicant error" will constantly fight unrelated results.
Dekker Memory Architecture

Unique Name Alternatives
Keep Your Exact [R] Logo Untouched

Name

	

CLI / Ext

	

Why It Fits

	

Collision Check




Replic (stylized RPLC)

	

rplc / .rp

	

Best bridge if you love the current banner: two crisp syllables, fixes the pronunciation problem, keeps the Dekker sci-fi lineage, and lets you keep RPLC as the wordmark without changing a pixel of your art.
image_0f2359.jpg
+ 2

	

Only a tiny legacy Common Lisp readline helper on GitHub.




Riven

	

riven / .rv

	

Means "cleanly split apart"—directly mirrors the red diagonal slash cleaving the R in your icon, as well as SoA column splitting and guard-paged isolation.
image_0f2074.png
+ 1

	

Clean in programming languages (only the 1997 Myst sequel).




Retic

	

retic / .rt

	

Short for reticle (optical crosshair)—ties straight into the blueprint grid, corner crosshairs, and red laser line across your banner.
image_0f2359.jpg

	

Clean in systems/compilers (only an unmaintained 2020 Python REST library).




Rygor (or Rigor)

	

rygor / .rg

	

Anchors on mathematical certainty, embedded SMT proofs, and zero-UB bare-metal discipline rather than sci-fi.
Dekker Memory Architecture

	

Clean in programming languages.

Fresh Direction (Swapping the Inner Glyph Inside [ ])

Name

	

CLI / Ext

	

Why It Fits

	

Collision Check




Voight

	

voight / .vt

	

Deep-cut Blade Runner nod (the Voight-Kampff verification test)—connects the Dekker lineage directly to formal SMT verification and proving safety invariants.
Dekker Memory Architecture

	

Clean in programming languages.




Silon

	

silon / .sl

	

Coined blend of Silicon + Column with a subtle sci-fi edge—two syllables, easy to say, and built directly around the relational-silicon core.
Dekker Memory Architecture

	

Clean in programming languages.




Kova

	

kova / .kv

	

Compact 4-letter wordmark matching RPLC's banner geometry, rooted in the Finnish/Slavic word for "hard / forged" (bare metal).
image_0f2359.jpg

	

Clean in systems languages.


(Worth noting: even if you rename the language away from Dekker, Std.Math.Dekker stays naturally named after mathematician Theodorus Dekker's 1971 double-double arithmetic.)
Dekker Memory Architecture

If keeping the existing [R] icon and banner intact is a priority, Replic (with RPLC as the stylized mark and CLI) or Riven are the cleanest wins—whereas Voight is the standout if you want a totally distinct name that ties formal verification back to the project's roots. Which direction pulls at you most, and do you want to lock in the name + file extension/CLI before planning a codebase-wide rename?


So I'm basically stuck at the branding and design of that brand. There's so many options and nothing sounds good for what it is, what it does, what it represents and how it will be percieved.  


That stuck feeling makes complete sense, and it isn't because you're indecisive—it's because you're trying to reconcile a genuine contradiction at the heart of what you're building. Underneath, this is an unforgivingly serious bare-metal machine: guard-paged columnar regions, embedded SMT formal verification, hardware-enforced capabilities, and tiny single-digit-kilobyte binaries. On top, your whole guiding philosophy is zero-friction joy: the easiest, cleanest, lowest-ceremony language out there for both humans and AI agents, hiding all that architectural weight so nobody burns out. No wonder every option feels slightly off—anything that sounds hardcore enough for the compiler feels too cold for everyday joy, and anything approachable enough for everyday coding feels too lightweight for the silicon underneath.
Dekker Memory Architecture

You can see that exact tug-of-war right in the RPLC banner. Visually, it looks killer—pitch black, stark brackets, blueprint crosshairs, and a razor-thin crimson slash that immediately communicates "aerospace-grade bare-metal precision". The catch is how developers instinctively read that aesthetic in three seconds: dark tactical sci-fi signals "steep learning curve, niche systems elitism, probably miserable to write a quick CLI or web server in." That works great if you want people to perceive it as a specialist weapon first and be pleasantly surprised by how friendly it is later, but if effortless general-purpose usability is half the pitch, that visual vibe is actively fighting you.
image_0f2359.jpg
+ 2

The other trap behind naming paralysis is expecting one word to explain the entire architecture. Think about the languages people actually fall in love with: Rust isn't called AffineBorrow, Zig doesn't try to say comptime, and Swift doesn't explain value semantics. A great language name isn't a technical spec—it's a clean vessel that feels natural when someone says "I wrote this in X," then gets out of the way so the actual coding experience fills it with meaning. Even Dekker—which you already have—quietly does that well, carrying real mathematical heritage from Theodorus Dekker's exact arithmetic without forcing people to decode an acronym or lean into cyberpunk clichés.
Dekker Memory Architecture

The fastest way out of the loop is to stop browsing names and design variations and decide on one single first impression you want to own. Your project naturally fits three very different brand archetypes: precision craft (like a Leica camera or a Swiss mechanical watch—calm, tactile, obsessively engineered inside, effortless in the hand), light-speed clarity (crisp, bright, modern, all about minimum steps from human intent to machine instructions), or unapologetic bare-metal intensity (leaning all the way into the dark industrial power of the current banner and letting the ease of use be the plot twist). Once you pick which perception comes first, 90% of the names, palettes, and logo directions eliminate themselves on the spot.
Dekker Memory Architecture
+ 2

When you picture a developer landing on your homepage a year from now, which of those three gut reactions do you want them to have in the first three seconds—calm precision craft, effortless clarity, or hardcore bare-metal intensity?


precision craft


Choosing precision craft immediately cuts through 90% of the noise. The mental model shifts from cyberpunk sci-fi to Braun instruments, Leica optics, and Swiss watchmaking: obsessively engineered tolerances hidden inside an object that feels calm, obvious, and effortless the moment you pick it up.

The Visual & Verbal Shift

Moving from the current RPLC artwork to a precision-craft identity changes four concrete things:

Keep the [ ] geometry, drop the laser slash: Square brackets are already a strong, timeless symbol for guard-paged memory regions and bounded tolerances—just refine them into clean, caliper-like proportions without sharp diagonal blades or glowing accents.

Warm industrial palette over pitch black: Lead with drafting-paper off-white (#F6F4EF) and milled graphite (#18191B) as balanced light/dark modes, backed by subtle titanium grays and one disciplined instrument accent (a matte vermilion red dot or Braun signal amber—never neon).

Calm typography over sci-fi display fonts: Pair a crisp neo-grotesk sans (like Neue Haas Grotesk, Söhne, or Inter) in understated title case or lowercase with a sharp technical monospace (like Berkeley Mono or JetBrains Mono).

Quiet, factual voice: Let numbers and restraint do the talking instead of shouting "SUB-ASSEMBLY SPEED"—lines like "Effortless to write. Proven to the metal." or "Zero-friction code. Minimum-instruction silicon." communicate real confidence without sounding aggressive.
image_0f2359.jpg
+ 2

Four Names That Actually Fit Precision Craft

Every option below is short, natural to say aloud in a sentence ("We rewrote the engine in X"), and verified clear of major programming-language collisions:

Name

	

CLI / Ext

	

Why It Works for Precision Craft




Dekker

	

dekker / .dk

	

Honestly your strongest option once you drop the sci-fi framing. Like Leica, Braun, Pascal, or Ada, a crisp two-syllable surname carries quiet engineering pedigree—and directly honors Theodorus Dekker's exact floating-point arithmetic (Std.Math.Dekker) and foundational mutual-exclusion proofs, with zero rename churn.
Dekker Memory Architecture




Hone

	

hone / .hn

	

Four letters, one syllable. In machining and toolmaking, honing brings a surface to mirror-smooth exactness—capturing both the frictionless feel in the developer's hands and the compiler stripping code down to minimum instructions.
Dekker Memory Architecture




Stave

	

stave / .sv

	

Five letters, one syllable, completely clear in language tooling. Evokes tight craft joinery (milled wooden staves locking into a watertight vessel without glue) alongside parallel musical staves—a subtle visual nod to columnar regions and parallel pipeline lanes.
Dekker Memory Architecture




Miter

	

miter / .mt

	

Five letters, two syllables. Carries a rare double meaning: exact 45° joinery where parts meet cleanly with zero gap, and formal verification's miter construction used to prove two implementations bit-for-bit equivalent.
Dekker Memory Architecture


Notice how Dekker itself stops feeling awkward the moment you take it out of the neon-dark sci-fi box—it already sounds like a precision instrument company.

Which of those four names feels closest to the mark—and would you like me to generate a precision-craft logo and banner concept for your favorite so you can compare it side-by-side against the current RPLC artwork?


Still Dekker


Sticking with Dekker is the right call. You avoid renaming a live ecosystem (dekker-lang/dekker, dekker.toml, dekker.lock, .dk, DkRegion), and—paired with a precision-craft visual identity—the name immediately shifts from feeling like a sci-fi placeholder to reading like an heirloom engineering marque alongside Braun, Leica, Pascal, and Ada, grounded directly in Theodorus Dekker's exact arithmetic (Std.Math.Dekker) and concurrency foundations.
Dekker Memory Architecture

Here is a locked-in identity system built specifically around what Dekker is and how you want it perceived, so you have one cohesive direction instead of an open-ended brainstorm.

1. Positioning & Perception

Every design choice serves Dekker's symmetrical core law: zero-friction joy on top, minimum-instruction silicon underneath.
Dekker Memory Architecture

What it is: A general-purpose systems language built on a single relational-silicon core—guard-paged columnar regions, static column effects, and an embedded SMT verifier.
Dekker Memory Architecture

How it feels: Like picking up a machined mechanical instrument—calm, obvious, and pleasant in the hand, with obsessive tolerances hidden inside.

What it avoids: No dark tactical cyber-aggressiveness (which signals steep learning curves and burnout), and no soft, playful mascot energy (which undercuts bare-metal credibility).

2. Visual System
The Mark

Keep the bold square brackets [ ] from your original concept—they already encode guard-paged memory regions and declarative attributes—and replace the slashed sci-fi R with a clean, caliper-proportioned geometric D (optionally divided by a subtle vertical column split to echo SoA columnar memory and double-double precision). Dropping the needle-thin diagonal slash also makes the icon hold up crisply down to a 16×16 favicon or terminal prompt.
image_0f2359.jpg
+ 2

Color Palette (Balanced Light & Dark)

Instead of pure #000000 with neon red, anchor Dekker on warm drafting paper and anodized graphite, with one disciplined instrument accent:

Role

	

Name

	

Hex

	

Usage




Light Ground

	

Drafting Ivory

	

#F6F4EF

	

Docs, homepage default, light banner—instantly distinct from generic black dev sites




Dark Ground / Ink

	

Milled Graphite

	

#18191B

	

Primary typography on light mode; dark-mode IDE/docs canvas and dark banner




Secondary / Grid

	

Titanium Slate

	

#6E737A

	

Subtle drafting ticks, hairline dividers, muted metadata




Single Accent

	

Signal Vermilion

	

#D9381E

	

Used sparingly like a Leica dot or Braun switch: active states, PROVEN badges, one small indicator inside the mark

Typography

Wordmark & UI: A crisp neo-grotesk sans (Inter, Neue Haas Grotesk, or IBM Plex Sans) in clean title case (Dekker) or understated medium-weight caps with generous letter-spacing (DEKKER)—retiring wide sci-fi display geometry.

Code & Specs: Berkeley Mono or JetBrains Mono for code blocks, CLI commands (dekker run, dekker prove), and quiet technical proof points (<= 8 KiB, 0 allocs, PROVEN).
Dekker Memory Architecture

3. Voice & Banner Copy

Precision craft speaks with quiet, verifiable restraint rather than hype. Swapping the aggressive // sci-fi banner tagline for measured clarity fixes the "SUB-ASSEMBLY SPEED" ambiguity while keeping the punch:
image_0f2359.jpg

Headline options:

"Effortless to write. Proven to the metal."

"Minimum steps for you. Minimum instructions for silicon."

"Zero-friction code. Bare-metal certainty."

Banner three-pillar line:

EFFORTLESS ERGONOMICS  ·  BEYOND-ASSEMBLY SPEED  ·  PROVEN MEMORY SAFETY

Would you like me to generate the precision-craft Dekker logo and banner (in both Drafting Ivory light and Milled Graphite dark) so you can put them side-by-side with the old RPLC artwork and see how it lands?


Here is the precision-craft Dekker identity set in both Drafting Ivory (#F6F4EF) and Milled Graphite (#18191B) with Signal Vermilion (#D9381E) accents.

Logo · Drafting Ivory (1:1)

Edit

Logo · Milled Graphite (1:1)

Edit

Banner · Drafting Ivory (21:9)

Edit

Banner · Milled Graphite (21:9)

Edit
1.

Drafting Ivory Logo (1:1): Primary avatar and light-mode docs/site icon built for crisp legibility down to small favicon sizes.

2.

Milled Graphite Logo (1:1): Dark-mode app, terminal, and GitHub organization avatar with matching bracket proportions and vermilion index dot.

3.

Drafting Ivory Banner (21:9): Light-mode README header, landing hero, and release announcement banner.

4.

Milled Graphite Banner (21:9): Dark-mode README header and GitHub social preview banner.

Use GitHub's <picture> prefers-color-scheme markup in README.md so visitors automatically see the Drafting Ivory banner in light mode and Milled Graphite in dark mode.

Trace the 1:1 mark into a clean SVG (assets/dekker-mark.svg) so docs, CLI badges, and VS Code extension icons stay razor-sharp at 16×16.

Keep Signal Vermilion (#D9381E) strictly to the single index dot and PROVEN status indicators so the layout stays calm and disciplined.

Save this Dekker palette, typography, and precision-craft look as a reusable brand style so future docs graphics, release cards, and social visuals stay automatically consistent.

add_image_spark
Start a new brand style

Save these colours, fonts and visual details to a brand style so that Gemini can instantly style your social posts, product shots, promos and more

Not now
Get started

So given the further research conducted in the latest added conversation, have a look over all of the details and see if another name can be made up for Binchkn, or what a merged language with Dekker might be called, or perhaps its a subset or super set of all of the details and frontier functionality that has been uncovered

keyboard_arrow_down

Looking across both repositories and the reconciled v2.9 / Freeze 0.1 review, Dekker and Binchkn are not currently a strict subset or superset of each other—they are two complementary halves of the same architecture that grew out of opposite starting points.
https://github.com/SamKeightley/Binchkn
+ 3

Dekker (SamKeightley/dekker) is ahead on relational-silicon execution and memory physics: an active Rust Stage-0 compiler (dekker0) and Stage-1 (dekker1), guard-paged SoA Region planes, S+/S- column-effect parallel and pipeline scheduling, Relational Quiescent Compaction (r.Compact), [StrictEpoch], [Monotonic], dependent refinements with SMT lowering, and Std.Math.Dekker exact arithmetic.
Dekker Memory Architecture
+ 1

Binchkn (SamKeightley/Binchkn, Freeze 0.1 / v2.9) is ahead on formal grammar discipline, capability security, and Tri-Channel (Human + Agent + Silicon) ergonomics: stateless 
𝑘
=
1
k=1 LL(1) Clean C-Brace syntax ({ ... }, [T] generics, postfix x : T, zero ;, zero <T>, zero bare =), second-class non-escaping in/inout borrows, generational Link[T @G] handles, using [...] object-capability effects (@tail / @isr), LS-UCA loop-rewound scratch strata, .bcki contract outlines with ?? synthesis holes, a 5-ring freestanding stdlib, and collapsing the 28 industry blind spots onto five orthogonal primitives.
https://github.com/SamKeightley/Binchkn
+ 1

Subset, Superset, or Twin-Track?

Your v2.9 review nailed the key constraint: combination is a theory choice, not a union (the "Omni-200" trap). Bolting Dekker's C#-style <T> syntax onto Binchkn's LL(1) [T] grammar—or keeping two competing handle models (Id<R> vs. Link[T @G])—would fracture the language. There are three clean structural ways these two tracks can relate:
Overall specification generation

Architecture

	

How Dekker & Binchkn Relate

	

What It Wins

	

Main Trade-Off




1. Formal Core Subset → Layered Ecosystem

	

The Binchkn Freeze 0.1/0.2 5-primitive core (generational handles, in/inout, using [...], QF_LIA must, 0 ambient I/O) serves as the minimal verified core calculus & IR underneath Dekker's richer relational machinery (Region compaction, parallel waves, SMT proofs).

	

Cleanest mathematical soundness; keeps the verified trusted computing base tiny and freestanding-first (Rings 0–2).

	

Requires maintaining a strict lowering boundary between high-level Dekker sugar and the minimal core.




2. Unified Frontier Superset (5-Primitive Convergence)

	

One language absorbing Dekker's SoA Regions, compaction, parallel/pipeline waves, and SMT proofs together with Binchkn's LL(1) Clean C-Brace grammar, LS-UCA Stratum-0 loop rewind, using [...] OCap effects, .bcki cones, and @profile(freestanding..script) tiers.

	

Eliminates split engineering effort; occupies the exact empty census cell (freestanding + value errors + OCap + SoA performance + agent ergonomics) in one toolchain.

	

Forces a hard syntax decision: either drop <T>/;/= from Dekker or give up strict 
𝑘
=
1
k=1 LL(1) parsing.




3. Quarantined Twin-Track (Current Law XII)

	

Keep Dekker moving through its Phases 1–5 compiler roadmap while the lab tests Freeze 0.2 mechanisms and frontier research (diachronic morph lenses, secret lowering, .bcki cones) until they pass the 4 Graduation Gates as Dekker RFCs.

	

Protects Dekker's active 49-commit compiler from research churn while keeping epistemic discipline high.

	

Long-term risk of duplicate specs if graduation takes too long.


Structurally, the strongest move is Twin-Track now → Subset-Core Convergence later: let the lab prove Freeze 0.1/0.2 laws without destabilizing dekker0/dekker1, while aligning both specs on one shared handle law (generational (slot, gen) + brand, trapping dereference, fallible .get()) and one capability/effect model so graduation is seamless rather than a rewrite.
Overall specification generation
+ 1

Precision-Craft Alternatives for Binchkn (Standalone)

Binchkn (/bin/chkn) is genuinely fun as an Australian skunkworks codename—and the "Within Arenas Scavenged" Perceus pun is sharp—but once a repo carries 22 chapters of formal memory strata, generational handle laws, Tri-Channel Rate-Distortion theory, and a 5-ring OS stdlib, a joke name can create an uphill perception battle.
https://github.com/SamKeightley/Binchkn
+ 1

Moving beyond the earlier workshop batch (Broach, Sinebar, Ordon, Trunnion, Calkin, Thresk), here are four fresh, collision-checked names rooted specifically in what the latest research uncovered:
Overall specification generation

Name

	

CLI / Ext

	

Connection to the Frontier Research

	

Collision Check




Stria

	

stria / .st

	

Fine parallel grooves or sedimentary layers—directly encodes Laminar Strata (LS-UCA) and aligned SoA columnar memory lanes in two crisp syllables.

	

Clear in programming languages and compilers (shares name only with John Chowning's landmark 1977 algorithmic music piece Stria).




Alidade

	

alid / .ald

	

The precision optical sighting bar on a transit or astrolabe that projects an exact line of sight—mirrors Tri-Channel Markov Cone projections (.bcki) and disciplined calibration.

	

Clear in programming languages and compilers.




Sluice

	

sluice / .slc

	

A calibrated, gated channel that regulates clean laminar flow—captures Laminar Strata, using [...] capability gates, and bounded zero-ambient execution in one syllable.

	

Clear in programming languages and compilers (only a dormant 2019 Rust async pipe crate).




Gnomon

	

gnomon / .gnm

	

The precision blade/axis that casts exact geometric projections across time—ties Tri-Channel projections directly to diachronic schema evolution (Schema@v1 <-> v2) and temporal proofs.

	

Clear as a programming language (only a CAD axis helper in Wolfram and a small Python repo).


(Note: several tempting craft names—including Lamina, Quoin, Scarp, Weir, Sill, Tauto, and Purlin—are already taken by active languages, compiler backends, or 2026 research tools, so all of those were filtered out.)

What a Merged Language (Dekker + Binchkn Superset) Should Be Called

There are two honest answers depending on how deep the merge goes:

1.

Keep Dekker (if Binchkn graduates into Dekker's core).
If the merged language is Dekker's relational-silicon engine upgraded with Binchkn's graduated wins (generational branded handles, in/inout borrows, using [...] capabilities, loop-rewound scratch strata, and .bcki contract cones), keeping Dekker is easily the strongest brand move. You already have a clean precision-craft identity in @dekker, 49 commits on SamKeightley/dekker, and Theodorus Dekker's mathematical pedigree (exact arithmetic + provable concurrency) stretches effortlessly to cover the whole frontier. In that setup, the lab can stay Binchkn (or become Stria for formal papers) as the R&D proving ground whose graduates ship in Dekker.
Dekker Memory Architecture
+ 1

2.

Adopt a New Unified Name (if the Superset breaks cleanly with Dekker's C# surface).
If unifying means starting fresh on one strict 
𝑘
=
1
k=1 LL(1) Clean C-Brace syntax ([T], postfix x : T, zero ;, zero bare =) fused with Dekker's SoA Regions, Quiescent Compaction, SMT verifier, and Menhir OS substrate—creating a true successor rather than an incremental Dekker update—these three verified-clear names carry the full weight of both halves:

Merged Name

	

CLI / Ext

	

Why It Fits the Unified Superset

	

Collision Check




Miter

	

miter / .mt

	

Dual meaning that nails the merge: an exact 45° join where two halves meet with zero gap, and formal verification's miter construction used to prove implementation equivalence against a specification.

	

Clear as a programming language (only graphics stroke constants and hardware equivalence terminology).




Batten

	

batten / .btn

	

A precision locking strip that secures structural panels flush with zero play—embodies the 12 Constitutional Laws, guard-paged regions, and locked-down zero-ambient authority.

	

Clear in programming languages and compilers.




Kerne

	

kerne / .krn

	

Bridges bare-metal kernel (Menhir / freestanding Rings 0–2) and typographic kern (exact spacing / Tri-Channel human-agent token economy) in five letters.

	

Clear as a programming language (minor caveat: occasional typo confusion with kernel).


If you want the cleanest path forward without throwing away momentum, Dekker as the flagship unified destination paired with Stria (or keeping Binchkn strictly as an internal Aussie skunkworks codename) for the quarantined Freeze 0.1/0.2 lab gives you zero identity conflict—whereas Miter is the standout if you decide to collapse both repos into one clean-slate 
𝑘
=
1
k=1 LL(1) superset.

Which structural path feels right to you right now: keeping Dekker as the flagship that absorbs graduated lab features, or collapsing both tracks into a single clean-slate superset under one grammar?


can you please write me an example program in Binchkn that showcases all current and proposed features, operators and syntax


This single end-to-end Binchkn (/bin/chkn) module—an autonomous telemetry and clearing node—exercises every canonical Freeze 0.1 / 0.2 construct, operator, and safety rule alongside a clearly fenced section of Proposed / Research Goal mechanisms from the v2.9 reconciliation.

Every line obeys the strict 
𝑘
=
1
k=1 LL(1) Clean C-Brace laws: { ... } scopes, // comments, [ ... ] compile-time metadata, ( ... ) runtime arguments/constructors, zero ;, zero <T>, zero bare =, no unparenthesized and/or mixes, and no chained < comparisons.
Overall specification generation

Rust
// ============================================================================
//  showcase.bck — Binchkn (/bin/chkn) Complete Feature, Operator & Syntax Tour
//  Tags: [F0.1] Freeze 0.1 Live  |  [F0.2] Freeze 0.2 Law  |  [PROP] Research Goal
// ============================================================================

@profile(systems)                                             // [F0.1] Profile tier (freestanding | systems | app | script)
module telemetry.clearing exports [                           // [F0.1] Line-1 export contract (all else module-private)
    MAGIC_BCKN, MAX_PAYLOAD,
    Particle, EscrowState, Escrow, EscrowCard, OpsErr,
    ClearingPort, UnsafeHw,
    step_particles, decode_frame, fund_escrow, auth_tag_ct,
    run_scheduler_pool, dma_irq_handler,
    // Proposed frontier exports:
    spring_potential, spring_force, migrate_v1_to_v2, settle_atomic
]

// ── 1. CONSTANTS, TYPESTATES, UNITS, BRANDS & SCHEMAS ───────────────────────

const MAGIC_BCKN  : u32   := 0x4E4B_4342                      // [F0.1] ':=' value binding, '_' numeric separators
const MAX_PAYLOAD : usize := 16_384

state EscrowState { Created | Funded | Settled | Aborted }    // [F0.1] First-class compile-time typestate

// [F0.1] Declarative schema with Abelian dimensional units (erased at codegen)
schema Particle {
    px, py : f32[m]
    vx, vy : f32[m / s]
    ax, ay : f32[m / (s * s)]
}

// [F0.1/F0.2] Branded schema + invariants + additive @since(N) evolution
schema Escrow[@Tenant] {
    id              : u64
    principal, fee  : i64[aud_cents]
    updated_at      : Instant[@Tai]                           // [PROP] Branded monotonic/TAI clock
    @since(2) tax   : u16 := 10                               // [F0.1] Dual-hash additive field (preserves abi_hash)
    invariant (principal >= 0[aud_cents]) and (fee >= 0[aud_cents])
}

// [F0.1] Structural 'pick' projection lens (zero-boilerplate DTO)
schema EscrowCard[@Tenant] := Escrow[@Tenant] pick [id, principal, fee]

schema WireFrame {
    version, flags : u8
    seq            : u64
    body           : Slice[u8]
    invariant body.len <= 16_384
}

schema TaskNode {
    prio : u8
    next : Option[Link[TaskNode @G]]                          // [F0.2] Generational branded handle (never raw pointer)
}

// [F0.1] Tagged sum type for carry-flag / value error unions ('T ! E')
variant OpsErr {
    Truncated(needed : usize, actual : usize)
    BadMagic(found : u32)
    Oversized(declared : usize)
    BadMac
    PoolFull
    InsufficientFunds(have : i64[aud_cents], need : i64[aud_cents])
    LinkFault(code : u16)
}

// ── 2. OBJECT-CAPABILITY ALGEBRAIC EFFECTS ──────────────────────────────────

effect ClearingPort {                                         // [F0.1] Explicit authority; functions without 'using' are pure
    @tail fn post_entry(id : u64, amount : i64[aud_cents], timeout : i64[ms]) -> u64 ! OpsErr
    @tail fn void_entry(receipt : u64) -> Unit ! OpsErr
}

effect UnsafeHw {                                             // [F0.2] Freestanding MMIO / hardware capability gate
    @tail fn read_reg(reg : Mmio[u32]) -> u32
    @tail fn write_reg(reg : Mmio[u32], val : u32) -> Unit
}

// ── 3. SIMD SoA KERNEL, SECOND-CLASS BORROWS & STRUCTURED LOOP CONTROL ──────

// [F0.1/F0.2] Pure function (zero 'using') + 64B-aligned SoA + second-class 'in'/'inout'
fn step_particles`[N : usize](swarm : inout Columnar[Particle, N],                      // [F0.2] Exclusive non-escaping borrow (cannot store/return)`
    dt    : in f32[s],                                        // [F0.2] Immutable non-escaping read borrow
    limit : usize
)
    require (dt > 0.0[s]) and (limit <= N)                    // [F0.1] Modular QF_LIA precondition
{
    let half_dt2 := 0.5 * dt * dt                             // [F0.1] Unit algebra: f32[s * s]
    let mut active : usize := 0                               // [F0.1] Mutable local binding

    for p in swarm {
        when active >= limit => break                         // [F0.1/F0.2] 1-line guard + structured 'break'
        when (p.vx == 0.0[m / s]) and (p.vy == 0.0[m / s]) => continue

        p.px += p.vx * dt + p.ax * half_dt2                   // [F0.1] Compound '+=' + unit check: [m/s]*[s] == [m]
        p.py += p.vy * dt + p.ay * half_dt2
        p.vx += p.ax * dt                                     // [m/(s*s)]*[s] == [m/s]
        p.vy += p.ay * dt
        active <- active + 1                                  // [F0.1] Explicit '<-' in-place mutation (bare '=' banned)
    }
}

// Helper showing disjoint syntactic access-path checking:
// swap_axes(inout p.px, inout p.py) is legal; swap_axes(inout p, inout p.px) is rejected statically.
fn swap_axes(a : inout f32[m], b : inout f32[m]) {
    let tmp := a
    a <- b
    b <- tmp
}

// ── 4. BINARY WIRE PARSING, OPERATORS, PIPELINES & GRADUATED 'narrow' ───────

fn decode_frame(buf : in Slice[u8], rows : usize, cols : usize) -> WireFrame ! OpsErr {
    // [F0.1] 'must ... else fail' checks bounds and injects proven facts into scope
    must buf.len >= 16 else fail Truncated(@needed 16, @actual buf.len)

    let magic := buf.u32_le(0)
    must magic == MAGIC_BCKN else fail BadMagic(@found magic)

    let version := buf.u8(4)
    let flags   := buf.u8(5)
    let body_n  := buf.u16_le(6) as usize                     // Explicit widening (no silent lossy casts)

    // [F0.1] Explicit parenthesization when combining 'and' / 'or' and range bounds
    must ((version >= 1) and (version <= 3)) or (flags == 0xFF) else fail Oversized(@declared body_n)
    must (body_n <= MAX_PAYLOAD) and (16 + body_n <= buf.len) else fail Truncated(@needed 16 + body_n, @actual buf.len)

    // [F0.1] Graduated non-linear promotion: 1 checked branch injects (rows * cols <= body_n) into static proof env
    narrow((rows * cols) <= body_n) else fail Oversized(@declared rows * cols)

    let seq  := buf.u64_le(8)
    let body := buf.slice(16, body_n)
    // [F0.1] Named '@label' arguments + '@field' punning (parses strictly at k=1)
    return WireFrame(@version, @flags, @seq, @body)
}

// Pure left-to-right value pipe '|>' and fallible short-circuit pipe '?>'
fn sanitize_and_score(raw : in Slice[u8], rows : usize, cols : usize) -> u64 ! OpsErr {
    let frame := raw ?> decode_frame(@rows, @cols)?           // [F0.1] Short-circuit pipe '?>' + '?' propagation
    let score := frame.body.checksum_u64()
        |> mix_crc(@seed frame.seq)                           // [F0.1] Pure value pipe '|>' (subject-first)
        |> clamp_u64(@lo 1, @hi 999_999)
    return score
}

// ── 5. LINEAR 'iso' TYPESTATE TRANSITIONS & CONSTANT-TIME 'secret' ──────────

fn fund_escrow`[@Tenant](acct    : iso Escrow[@Tenant]@Created,                    // [F0.1/F0.2] Linear ownership transfer in @Created state
    deposit : i64[aud_cents],
    fee     : i64[aud_cents])` -> iso Escrow[@Tenant]@Funded ! OpsErr
    require (deposit > 0[aud_cents]) and (fee >= 0[aud_cents])
    ensure  result.principal == deposit - fee
{
    must deposit > fee else fail InsufficientFunds(@have deposit, @need fee)
    // [F0.1] Consumes @Created linearly and morphs slot in-place (Perceus S2) into @Funded
    return acct@Funded(@principal deposit - fee, @fee)
}

// [F0.1/F0.2] Secret taint non-interference: branching ('when'/'if') on 'secret' is E_SECRET_BRANCH
fn auth_tag_ct(expected : secret Slice[u8], actual : secret Slice[u8]) -> u8 {
    let mut diff : secret u8 := 0
    for i in 0..expected.len {                                // [F0.1] Range operator '..'
        diff <- diff | (expected.at(i) ^ actual.at(i))        // Bitwise OR / XOR without secret-dependent branch
    }
    let is_zero : secret bool := (diff == 0)
    return select(is_zero, 1, 0)                              // [F0.2] Branchless CMOV/CSEL; secret zeroized on scope exit
}

// ── 6. GENERATIONAL BRANDED TOPOLOGY POOLS ('Link[T @G]', '~>', 'pool.get') ─

fn run_scheduler_pool() -> u8 ! OpsErr {
    // [F0.2] Lexical arena + rank-2 branded pool @G (Link[T @G] structurally cannot escape this block)
    arena {
        topology[TaskNode, 64] @G as pool {
            let h1 : Link[TaskNode @G] := pool.mint(TaskNode(@prio 1, @next None))?
            let h2 : Link[TaskNode @G] := pool.mint(TaskNode(@prio 2, @next Some(h1)))?

            // [F0.2] '~>' trapping dereference (bounds + generation check -> deterministic trap on stale handle)
            let p_top := h2 ~> prio

            // [F0.2] Saturating generation bump on destroy (ABA-safe)
            pool.destroy(h1)

            // [F0.2] Recoverable lookup returns Option[in TaskNode] (NEVER silent default!)
            match pool.get(h1) {
                Some(node) => return node.prio
                None       => return p_top                    // Only plain scalar u8 escapes @G
            }
        }
    }
}

// ── 7. FREESTANDING BARE-METAL ISR & TYPED SYNTHESIS HOLE ───────────────────

@isr(@max_stack 512)                                          // [F0.1/F0.2] Rejects 'arena' (E_ISR_ALLOC) & async/par
fn dma_irq_handler(status_reg : Mmio[u32], ack_reg : Mmio[u32]) using [UnsafeHw] {
    let flags := UnsafeHw.read_reg(status_reg)
    when (flags & 0x01) != 0 => UnsafeHw.write_reg(ack_reg, 0x01)
}

fn pending_retry_backoff(attempt : u32) -> i64[ms]
    require (attempt >= 1) and (attempt <= 8)
{
    return ??                                                 // [F0.1] Typed synthesis hole ('bck check --hole-json')
}

// ── 8. INLINE VERIFICATION & DETERMINISTIC EFFECT SIMULATION ────────────────

verify "escrow funding conservation and mocked clearing" {    // [F0.1] Stripped from release binaries
    let e0 := Escrow`[@Acme](@id 42, @principal 0[aud_cents], @fee 0[aud_cents])`@Created
    let e1 := fund_escrow(iso e0, 1000[aud_cents], 25[aud_cents])?
    check (e1.principal == 975[aud_cents]) and (not (e1.fee == 0[aud_cents]))

    handle {
        let receipt := ClearingPort.post_entry(e1.id, e1.principal, @timeout 50[ms])?
        check receipt == 9001
    } with {
        ClearingPort.post_entry(id, amt, t) => resume(9001)
        ClearingPort.void_entry(rcpt)       => resume(Unit)
    }
}

// ============================================================================
//  [PROPOSED / RESEARCH GOALS] — Post-Freeze 0.2 Frontier Mechanisms
//  (Unimplemented in current checker; tracked in docs/13, 15, 17, 19, 20)
// ============================================================================

// [PROP] Pure zero-sigma function eligible for reverse-mode symbolic 'grad' & GPU warp schedule
@schedule(CpuSimd | GpuWarp64)
@wcet(cycles <= 128)
fn spring_potential(x : f32[m], target : f32[m], k : f32) -> f32 {
    let d := x - target
    return 0.5 * k * d * d
}

// [PROP] Symbolic reverse-mode differentiation lowers in BCAST before codegen (0 runtime tape)
fn spring_force(x : f32[m], target : f32[m], k : f32) -> f32 {
    return -grad(spring_potential, @wrt x)(x, target, k)
}

// [PROP] Diachronic schema evolution with explicit residual preservation (no silent field loss)
@version(1) schema AccountV1 { id : u64, balance : i64[aud_cents], legacy_branch : u16 }
@version(2) schema AccountV2 { id : u64, balance : i64[aud_cents], currency : u16 }

fn migrate_v1_to_v2(old : AccountV1) -> Pair[AccountV2, u16] {
    // Compiles to register/SIMD byte shuffle + carries dropped field out as explicit residual
    return morph old -> AccountV2(@currency 36) keeping [legacy_branch]
}

// [PROP] Structured 'par' nursery + linear Saga 'compensate' rollback + durability typestate
@homeostatic(max_inflight <= 64)
fn settle_atomic`[@Tenant](acct : iso Escrow[@Tenant]@Funded,
    wal  : iso DiskPage@Dirty)` -> Pair[iso Escrow[@Tenant]@Settled, iso DiskPage@Synced] ! OpsErr using [ClearingPort, Storage] {
    let receipt := ClearingPort.post_entry(acct.id, acct.principal, @timeout 100[ms])?
    compensate {                                              // [PROP] Linear rollback runs automatically on downstream fail
        let _ := ClearingPort.void_entry(receipt)
    }

    let synced_wal := Storage.fsync(iso wal)?                 // [PROP] Real fsync barrier mints @Synced typestate
    let settled    := acct@Settled(@principal 0[aud_cents])
    return Pair(settled, synced_wal)
}

// [PROP] External CEGIS synthesis hole with 1-bit counterfactual fork pin (outside fast typechecker)
fn fee_rounding_policy(gross : i64[aud_cents], bps : u16) -> i64[aud_cents]
    fork witness(@gross 101[aud_cents], @bps 50) => [ceil_cent] // Pinned 1-bit disambiguation
{
    return synthesize ??
}

Operator, Construct & Epistemic Status Reference

Category

	

Tokens / Syntax Shown

	

Precedence / Rule

	

Status




Bindings & Mutation

	

: (type), := (bind/default), <- (assign), += (compound)

	

Standalone bare = is hard error E_BARE_EQ

	

Freeze 0.1 Live




Bracket Partition

	

{ ... } scopes · [ ... ] types/units/caps/brands · ( ... ) values

	

Strict 
𝑘
=
1
k=1 LL(1); < and > are comparisons only

	

Freeze 0.1 Live




Postfix & Links

	

.field, ~> (trapping deref), (args), [T], ? (propagate)

	

Tier 1 (highest); pool.get(h) for fallible lookup

	

Freeze 0.1 / 0.2




Arithmetic & Range

	

Unary -, * / %, + -, .. (range), | ^ & (bitwise)

	

Tiers 2–3; units checked via Abelian exponent algebra

	

Freeze 0.1 / 0.2




Comparisons & Logic

	

== != < <= > >= (non-assoc) · not, and, or

	

Tiers 4–5; chaining < (E_CHAINED_CMP) or unparenthesized and/or (E_AMBIGUOUS_BOOL) rejected

	

Freeze 0.1 Live




Pipelines & Guards

	

|> (value pipe), ?> (fallible pipe), => (inline arm), must, narrow

	

Tier 6; must/narrow inject proven facts into lexical scope

	

Freeze 0.1 Live




Memory & Security

	

in, inout, iso, secret, select, arena, topology @G, Link[T @G]

	

Second-class borrows (in/inout never stored/returned); no integer-to-Link casts; no branching on secret (E_SECRET_BRANCH)

	

Freeze 0.2 Law (sema prototype live)




Effects & Bare Metal

	

effect, using [...], @tail, @isr(@max_stack N), Mmio[T], handle ... with

	

@isr rejects arena (E_ISR_ALLOC) and par/async (E_ISR_ASYNC)

	

Freeze 0.1 / 0.2




Frontier Extensions

	

grad, morph ... keeping [...], par, compensate, @homeostatic, @wcet, Instant[@Tai], @Synced, fork witness, synthesize ??

	

Deferred until Stage-A C11 backend & Stage-B 16-byte BCAST RVSDG

	

Proposed Research Goal

How Tooling Projects the Same File (.bcki Outline & Read-Only C-Style View)

To show how the single parsed grammar serves both AI agents and C++/C# reviewers without splitting the parser:
Overall specification generation

1. Agent Contract Outline (bck outline showcase.bck → showcase.bcki) — strips all bodies while always expanding full types, units, brands, typestates, and using [...] authority:

Rust
@profile(systems)
module telemetry.clearing exports [MAGIC_BCKN, MAX_PAYLOAD, Particle, EscrowState, Escrow, EscrowCard, OpsErr, ClearingPort, UnsafeHw, step_particles, decode_frame, fund_escrow, auth_tag_ct, run_scheduler_pool, dma_irq_handler]
fn step_particles`[N : usize](swarm : inout Columnar[Particle, N], dt : in f32[s], limit : usize)` | require (dt > 0.0[s]) and (limit <= N)
fn decode_frame(buf : in Slice[u8], rows : usize, cols : usize) -> WireFrame ! OpsErr
fn fund_escrow`[@Tenant](acct : iso Escrow[@Tenant]@Created, deposit : i64[aud_cents], fee : i64[aud_cents])` -> iso Escrow[@Tenant]@Funded ! OpsErr
fn dma_irq_handler(status_reg : Mmio[u32], ack_reg : Mmio[u32]) using [UnsafeHw] | @isr(@max_stack 512)


2. Read-Only C-Family Pretty-Printer (bck view --c-style, non-parsed view only):

C#
public iso Escrow<@Tenant>@Funded!OpsErr fund_escrow<@Tenant>(
    iso Escrow<@Tenant>@Created acct, i64<aud_cents> deposit, i64<aud_cents> fee
) requires (deposit > 0<aud_cents> && fee >= 0<aud_cents>) { ... }


Would you like me to also write the exact companion @profile(script) CLI example (showing auto-derived --flags and OS capability sandboxing) or run a side-by-side translation of this same core workload into Dekker so you can directly compare how the two syntaxes feel in your hands?


as a test, can we write the same program twice, one is it looks like C# and the second is it looks like C# but only through case, capitalisations etc 


Comparing these two implementations of the exact same telemetry & clearing node isolates how much of "C# feel" comes from C#'s grammar (<T>, prefix types, public, ;, =, &&) versus purely visual casing and brace rhythm (PascalCase types/members/methods, camelCase locals, and Allman braces).

Test 1: Full C# Surface Skin

(Replaces Binchkn's grammar with C#-style [Attributes], namespace, public, prefix types, <T>, ;, =, &&/||, foreach, if, switch, and new—breaking strict 
𝑘
=
1
k=1 LL(1) parsing.)

C#
// ============================================================================
//  Showcase.bckc — Full C# Surface Skin over Binchkn Semantics
// ============================================================================

[Profile(Systems)]
namespace Telemetry.Clearing;

// ── 1. CONSTANTS, TYPESTATES, UNITS, BRANDS & SCHEMAS ───────────────────────

public const u32   MagicBckn  = 0x4E4B_4342;
public const usize MaxPayload = 16_384;

public state EscrowState { Created, Funded, Settled, Aborted }

public schema Particle
{
    public f32<m>         Px, Py;
    public f32<m / s>     Vx, Vy;
    public f32<m / (s*s)> Ax, Ay;
}

public schema Escrow<@Tenant>
{
    public u64            Id;
    public i64<AudCents>  Principal, Fee;
    public Instant<@Tai>  UpdatedAt;
    [Since(2)] public u16 Tax = 10;

    invariant (Principal >= 0<AudCents> && Fee >= 0<AudCents>);
}

public schema EscrowCard<@Tenant> = Escrow<@Tenant> pick { Id, Principal, Fee };

public schema WireFrame
{
    public u8        Version, Flags;
    public u64       Seq;
    public Slice<u8> Body;

    invariant (Body.Len <= 16_384);
}

public schema TaskNode
{
    public u8                    Prio;
    public Option<Link<TaskNode, @G>> Next;
}

public variant OpsErr
{
    Truncated(usize needed, usize actual);
    BadMagic(u32 found);
    Oversized(usize declared);
    BadMac;
    PoolFull;
    InsufficientFunds(i64<AudCents> have, i64<AudCents> need);
    LinkFault(u16 code);
}

// ── 2. OBJECT-CAPABILITY ALGEBRAIC EFFECTS ──────────────────────────────────

public effect ClearingPort
{
    [Tail] u64!OpsErr  PostEntry(u64 id, i64<AudCents> amount, i64<ms> timeout);
    [Tail] Unit!OpsErr VoidEntry(u64 receipt);
}

public effect UnsafeHw
{
    [Tail] u32  ReadReg(Mmio<u32> reg);
    [Tail] void WriteReg(Mmio<u32> reg, u32 val);
}

// ── 3. SIMD SoA KERNEL, SECOND-CLASS BORROWS & STRUCTURED LOOP CONTROL ──────

public void StepParticles<usize N>(
    inout Columnar<Particle, N> swarm,
    in f32<s> dt,
    usize limit)
    requires (dt > 0.0<s> && limit <= N)
{
    var halfDt2 = 0.5 * dt * dt;
    usize active = 0;

    foreach (var p in swarm)
    {
        if (active >= limit) break;
        if (p.Vx == 0.0<m / s> && p.Vy == 0.0<m / s>) continue;

        p.Px += p.Vx * dt + p.Ax * halfDt2;
        p.Py += p.Vy * dt + p.Ay * halfDt2;
        p.Vx += p.Ax * dt;
        p.Vy += p.Ay * dt;
        active = active + 1;
    }
}

void SwapAxes(inout f32<m> a, inout f32<m> b)
{
    var tmp = a;
    a = b;
    b = tmp;
}

// ── 4. BINARY WIRE PARSING, OPERATORS, PIPELINES & GRADUATED NARROW ─────────

public WireFrame!OpsErr DecodeFrame(in Slice<u8> buf, usize rows, usize cols)
{
    must (buf.Len >= 16) else fail Truncated(needed: 16, actual: buf.Len);

    var magic = buf.U32Le(0);
    must (magic == MagicBckn) else fail BadMagic(found: magic);

    var version = buf.U8(4);
    var flags   = buf.U8(5);
    var bodyN   = (usize)buf.U16Le(6);

    must (((version >= 1) && (version <= 3)) || (flags == 0xFF)) else fail Oversized(declared: bodyN);
    must ((bodyN <= MaxPayload) && (16 + bodyN <= buf.Len)) else fail Truncated(needed: 16 + bodyN, actual: buf.Len);

    narrow ((rows * cols) <= bodyN) else fail Oversized(declared: rows * cols);

    var seq  = buf.U64Le(8);
    var body = buf.Slice(16, bodyN);
    return new WireFrame(version: version, flags: flags, seq: seq, body: body);
}

u64!OpsErr SanitizeAndScore(in Slice<u8> raw, usize rows, usize cols)
{
    var frame = raw ?> DecodeFrame(rows: rows, cols: cols)?;
    var score = frame.Body.ChecksumU64()
        |> MixCrc(seed: frame.Seq)
        |> ClampU64(lo: 1, hi: 999_999);
    return score;
}

// ── 5. LINEAR 'iso' TYPESTATE TRANSITIONS & CONSTANT-TIME 'secret' ──────────

public iso Escrow<@Tenant>@Funded!OpsErr FundEscrow<@Tenant>(
    iso Escrow<@Tenant>@Created acct,
    i64<AudCents> deposit,
    i64<AudCents> fee)
    requires (deposit > 0<AudCents> && fee >= 0<AudCents>)
    ensures  (result.Principal == deposit - fee)
{
    must (deposit > fee) else fail InsufficientFunds(have: deposit, need: fee);
    return acct@Funded(principal: deposit - fee, fee: fee);
}

public u8 AuthTagCt(secret Slice<u8> expected, secret Slice<u8> actual)
{
    secret u8 diff = 0;
    for (usize i = 0; i < expected.Len; i++)
    {
        diff = diff | (expected.At(i) ^ actual.At(i));
    }
    secret bool isZero = (diff == 0);
    return Select(isZero, 1, 0);
}

// ── 6. GENERATIONAL BRANDED TOPOLOGY POOLS ──────────────────────────────────

public u8!OpsErr RunSchedulerPool()
{
    arena
    {
        topology<TaskNode, 64> @G as pool
        {
            Link<TaskNode, @G> h1 = pool.Mint(new TaskNode(prio: 1, next: None))?;
            Link<TaskNode, @G> h2 = pool.Mint(new TaskNode(prio: 2, next: Some(h1)))?;

            var pTop = h2~>Prio;
            pool.Destroy(h1);

            switch (pool.Get(h1))
            {
                case Some(var node): return node.Prio;
                case None:           return pTop;
            }
        }
    }
}

// ── 7. FREESTANDING BARE-METAL ISR & TYPED SYNTHESIS HOLE ───────────────────

[Isr(MaxStack = 512)]
public void DmaIrqHandler(Mmio<u32> statusReg, Mmio<u32> ackReg) using (UnsafeHw)
{
    var flags = UnsafeHw.ReadReg(statusReg);
    if ((flags & 0x01) != 0) UnsafeHw.WriteReg(ackReg, 0x01);
}

i64<ms> PendingRetryBackoff(u32 attempt)
    requires (attempt >= 1 && attempt <= 8)
{
    return ??;
}

// ── 8. INLINE VERIFICATION & DETERMINISTIC EFFECT SIMULATION ────────────────

verify "escrow funding conservation and mocked clearing"
{
    var e0 = new Escrow<@Acme>(id: 42, principal: 0<AudCents>, fee: 0<AudCents>)@Created;
    var e1 = FundEscrow(iso e0, 1000<AudCents>, 25<AudCents>)?;
    check (e1.Principal == 975<AudCents> && !(e1.Fee == 0<AudCents>));

    handle
    {
        var receipt = ClearingPort.PostEntry(e1.Id, e1.Principal, timeout: 50<ms>)?;
        check (receipt == 9001);
    }
    with
    {
        case ClearingPort.PostEntry(id, amt, t) => resume(9001);
        case ClearingPort.VoidEntry(rcpt)       => resume(Unit);
    }
}

// ── PROPOSED FRONTIER MECHANISMS ────────────────────────────────────────────

[Schedule(CpuSimd | GpuWarp64)]
[Wcet(Cycles <= 128)]
public f32 SpringPotential(f32<m> x, f32<m> target, f32 k)
{
    var d = x - target;
    return 0.5 * k * d * d;
}

public f32 SpringForce(f32<m> x, f32<m> target, f32 k)
{
    return -grad(SpringPotential, wrt: x)(x, target, k);
}

[Version(1)] public schema AccountV1 { public u64 Id; public i64<AudCents> Balance; public u16 LegacyBranch; }
[Version(2)] public schema AccountV2 { public u64 Id; public i64<AudCents> Balance; public u16 Currency; }

public Pair<AccountV2, u16> MigrateV1ToV2(AccountV1 old)
{
    return morph old -> AccountV2(currency: 36) keeping { LegacyBranch };
}

[Homeostatic(MaxInflight <= 64)]
public Pair<iso Escrow<@Tenant>@Settled, iso DiskPage@Synced>!OpsErr SettleAtomic<@Tenant>(
    iso Escrow<@Tenant>@Funded acct,
    iso DiskPage@Dirty wal) using (ClearingPort, Storage)
{
    var receipt = ClearingPort.PostEntry(acct.Id, acct.Principal, timeout: 100<ms>)?;
    compensate
    {
        _ = ClearingPort.VoidEntry(receipt);
    }

    var syncedWal = Storage.Fsync(iso wal)?;
    var settled   = acct@Settled(principal: 0<AudCents>);
    return new Pair(settled, syncedWal);
}

i64<AudCents> FeeRoundingPolicy(i64<AudCents> gross, u16 bps)
    fork witness(gross: 101<AudCents>, bps: 50) => { CeilCent }
{
    return synthesize ??;
}

Test 2: Pure Binchkn LL(1) — C# Look Only via Casing, Capitalization & Allman Braces

(Zero grammar changes: 100% strict 
𝑘
=
1
k=1 LL(1) Binchkn—keeps [T], postfix x : T, :=, <-, and/or/not, must, @label, zero ;, zero <T>, zero bare =, zero public spam. Only identifier casing and Allman { placement follow C# conventions.)

Rust
// ============================================================================
//  Showcase.bck — 100% Pure Binchkn LL(1) with C# Casing & Allman Formatting
// ============================================================================

@profile(systems)
module Telemetry.Clearing exports [
    MagicBckn, MaxPayload,
    Particle, EscrowState, Escrow, EscrowCard, OpsErr,
    ClearingPort, UnsafeHw,
    StepParticles, DecodeFrame, FundEscrow, AuthTagCt,
    RunSchedulerPool, DmaIrqHandler,
    SpringPotential, SpringForce, MigrateV1ToV2, SettleAtomic
]

// ── 1. CONSTANTS, TYPESTATES, UNITS, BRANDS & SCHEMAS ───────────────────────

const MagicBckn  : u32   := 0x4E4B_4342
const MaxPayload : usize := 16_384

state EscrowState { Created | Funded | Settled | Aborted }

schema Particle
{
    Px, Py : f32[m]
    Vx, Vy : f32[m / s]
    Ax, Ay : f32[m / (s * s)]
}

schema Escrow[@Tenant]
{
    Id              : u64
    Principal, Fee  : i64[AudCents]
    UpdatedAt       : Instant[@Tai]
    @since(2) Tax   : u16 := 10
    invariant (Principal >= 0[AudCents]) and (Fee >= 0[AudCents])
}

schema EscrowCard[@Tenant] := Escrow[@Tenant] pick [Id, Principal, Fee]

schema WireFrame
{
    Version, Flags : u8
    Seq            : u64
    Body           : Slice[u8]
    invariant Body.Len <= 16_384
}

schema TaskNode
{
    Prio : u8
    Next : Option[Link[TaskNode @G]]
}

variant OpsErr
{
    Truncated(needed : usize, actual : usize)
    BadMagic(found : u32)
    Oversized(declared : usize)
    BadMac
    PoolFull
    InsufficientFunds(have : i64[AudCents], need : i64[AudCents])
    LinkFault(code : u16)
}

// ── 2. OBJECT-CAPABILITY ALGEBRAIC EFFECTS ──────────────────────────────────

effect ClearingPort
{
    @tail fn PostEntry(id : u64, amount : i64[AudCents], timeout : i64[ms]) -> u64 ! OpsErr
    @tail fn VoidEntry(receipt : u64) -> Unit ! OpsErr
}

effect UnsafeHw
{
    @tail fn ReadReg(reg : Mmio[u32]) -> u32
    @tail fn WriteReg(reg : Mmio[u32], val : u32) -> Unit
}

// ── 3. SIMD SoA KERNEL, SECOND-CLASS BORROWS & STRUCTURED LOOP CONTROL ──────

fn StepParticles`[N : usize](swarm : inout Columnar[Particle, N],
    dt    : in f32[s],
    limit : usize)`
    require (dt > 0.0[s]) and (limit <= N)
{
    let halfDt2 := 0.5 * dt * dt
    let mut active : usize := 0

    for p in swarm
    {
        when active >= limit => break
        when (p.Vx == 0.0[m / s]) and (p.Vy == 0.0[m / s]) => continue

        p.Px += p.Vx * dt + p.Ax * halfDt2
        p.Py += p.Vy * dt + p.Ay * halfDt2
        p.Vx += p.Ax * dt
        p.Vy += p.Ay * dt
        active <- active + 1
    }
}

fn SwapAxes(a : inout f32[m], b : inout f32[m])
{
    let tmp := a
    a <- b
    b <- tmp
}

// ── 4. BINARY WIRE PARSING, OPERATORS, PIPELINES & GRADUATED NARROW ─────────

fn DecodeFrame(buf : in Slice[u8], rows : usize, cols : usize) -> WireFrame ! OpsErr
{
    must buf.Len >= 16 else fail Truncated(@needed 16, @actual buf.Len)

    let magic := buf.U32Le(0)
    must magic == MagicBckn else fail BadMagic(@found magic)

    let version := buf.U8(4)
    let flags   := buf.U8(5)
    let bodyN   := buf.U16Le(6) as usize

    must ((version >= 1) and (version <= 3)) or (flags == 0xFF) else fail Oversized(@declared bodyN)
    must (bodyN <= MaxPayload) and (16 + bodyN <= buf.Len) else fail Truncated(@needed 16 + bodyN, @actual buf.Len)

    narrow((rows * cols) <= bodyN) else fail Oversized(@declared rows * cols)

    let seq  := buf.U64Le(8)
    let body := buf.Slice(16, bodyN)
    return WireFrame(@Version version, @Flags flags, @Seq seq, @Body body)
}

fn SanitizeAndScore(raw : in Slice[u8], rows : usize, cols : usize) -> u64 ! OpsErr
{
    let frame := raw ?> DecodeFrame(@rows, @cols)?
    let score := frame.Body.ChecksumU64()
        |> MixCrc(@seed frame.Seq)
        |> ClampU64(@lo 1, @hi 999_999)
    return score
}

// ── 5. LINEAR 'iso' TYPESTATE TRANSITIONS & CONSTANT-TIME 'secret' ──────────

fn FundEscrow`[@Tenant](acct    : iso Escrow[@Tenant]@Created,
    deposit : i64[AudCents],
    fee     : i64[AudCents])` -> iso Escrow[@Tenant]@Funded ! OpsErr
    require (deposit > 0[AudCents]) and (fee >= 0[AudCents])
    ensure  result.Principal == deposit - fee
{
    must deposit > fee else fail InsufficientFunds(@have deposit, @need fee)
    return acct@Funded(@Principal deposit - fee, @Fee fee)
}

fn AuthTagCt(expected : secret Slice[u8], actual : secret Slice[u8]) -> u8
{
    let mut diff : secret u8 := 0
    for i in 0..expected.Len
    {
        diff <- diff | (expected.At(i) ^ actual.At(i))
    }
    let isZero : secret bool := (diff == 0)
    return Select(isZero, 1, 0)
}

// ── 6. GENERATIONAL BRANDED TOPOLOGY POOLS ──────────────────────────────────

fn RunSchedulerPool() -> u8 ! OpsErr
{
    arena
    {
        topology[TaskNode, 64] @G as pool
        {
            let h1 : Link[TaskNode @G] := pool.Mint(TaskNode(@Prio 1, @Next None))?
            let h2 : Link[TaskNode @G] := pool.Mint(TaskNode(@Prio 2, @Next Some(h1)))?

            let pTop := h2 ~> Prio
            pool.Destroy(h1)

            match pool.Get(h1)
            {
                Some(node) => return node.Prio
                None       => return pTop
            }
        }
    }
}

// ── 7. FREESTANDING BARE-METAL ISR & TYPED SYNTHESIS HOLE ───────────────────

@isr(@maxStack 512)
fn DmaIrqHandler(statusReg : Mmio[u32], ackReg : Mmio[u32]) using [UnsafeHw]
{
    let flags := UnsafeHw.ReadReg(statusReg)
    when (flags & 0x01) != 0 => UnsafeHw.WriteReg(ackReg, 0x01)
}

fn PendingRetryBackoff(attempt : u32) -> i64[ms]
    require (attempt >= 1) and (attempt <= 8)
{
    return ??
}

// ── 8. INLINE VERIFICATION & DETERMINISTIC EFFECT SIMULATION ────────────────

verify "escrow funding conservation and mocked clearing"
{
    let e0 := Escrow`[@Acme](@Id 42, @Principal 0[AudCents], @Fee 0[AudCents])`@Created
    let e1 := FundEscrow(iso e0, 1000[AudCents], 25[AudCents])?
    check (e1.Principal == 975[AudCents]) and (not (e1.Fee == 0[AudCents]))

    handle
    {
        let receipt := ClearingPort.PostEntry(e1.Id, e1.Principal, @timeout 50[ms])?
        check receipt == 9001
    }
    with
    {
        ClearingPort.PostEntry(id, amt, t) => resume(9001)
        ClearingPort.VoidEntry(rcpt)       => resume(Unit)
    }
}

// ── PROPOSED FRONTIER MECHANISMS ────────────────────────────────────────────

@schedule(CpuSimd | GpuWarp64)
@wcet(cycles <= 128)
fn SpringPotential(x : f32[m], target : f32[m], k : f32) -> f32
{
    let d := x - target
    return 0.5 * k * d * d
}

fn SpringForce(x : f32[m], target : f32[m], k : f32) -> f32
{
    return -grad(SpringPotential, @wrt x)(x, target, k)
}

@version(1) schema AccountV1 { Id : u64, Balance : i64[AudCents], LegacyBranch : u16 }
@version(2) schema AccountV2 { Id : u64, Balance : i64[AudCents], Currency : u16 }

fn MigrateV1ToV2(old : AccountV1) -> Pair[AccountV2, u16]
{
    return morph old -> AccountV2(@Currency 36) keeping [LegacyBranch]
}

@homeostatic(maxInflight <= 64)
fn SettleAtomic`[@Tenant](acct : iso Escrow[@Tenant]@Funded,
    wal  : iso DiskPage@Dirty)` -> Pair[iso Escrow[@Tenant]@Settled, iso DiskPage@Synced] ! OpsErr using [ClearingPort, Storage]
{
    let receipt := ClearingPort.PostEntry(acct.Id, acct.Principal, @timeout 100[ms])?
    compensate
    {
        let _ := ClearingPort.VoidEntry(receipt)
    }

    let syncedWal := Storage.Fsync(iso wal)?
    let settled   := acct@Settled(@Principal 0[AudCents])
    return Pair(settled, syncedWal)
}

fn FeeRoundingPolicy(gross : i64[AudCents], bps : u16) -> i64[AudCents]
    fork witness(@gross 101[AudCents], @bps 50) => [CeilCent]
{
    return synthesize ??
}

What This Test Reveals

Dimension

	

Test 1 (Full C# Skin)

	

Test 2 (Pure Binchkn + C# Casing & Allman)




Visual First Impression

	

Instantly looks like .NET / C#, but gets crowded fast on return types (public Pair<iso Escrow<@Tenant>@Settled, iso DiskPage@Synced>!OpsErr SettleAtomic<@Tenant>(...)).

	

Surprisingly 80% of the C# muscle-memory calm (Telemetry.Clearing, StepParticles, p.Px, buf.U32Le(0), ClearingPort.PostEntry, Allman {), while staying visually cleaner.




Function Name Alignment

	

Function names are pushed far right behind public + return type, making F-pattern scanning harder.

	

Every function name stays pinned cleanly right after fn on the left margin (fn StepParticles, fn FundEscrow, fn SettleAtomic).




Grammar & Parser Cost

	

Loses 
𝑘
=
1
k=1 LL(1) due to <T> vs < (f32<m / (s*s)>) and prefix types; adds public, new, ;, and ( ) boilerplate.

	

Zero parser cost: 100% strict 
𝑘
=
1
k=1 LL(1)—just a style/convention choice (plus allowing optional NL before { for Allman braces).




One Real Casing Trade-Off

	

N/A (version: version already repeats in C#).

	

Notice WireFrame(@Version version, ...) vs. snake-case WireFrame(@version)—PascalCase fields paired with camelCase locals disables @field punning unless constructors allow case-folded punning or fields stay camelCase.


Test 2 makes a striking case: most of what feels "clean, enterprise, and C#-familiar" isn't semicolons, public, or <T>—it's PascalCase API surfaces (ClearingPort.PostEntry, buf.Slice), camelCase locals, and uncramped Allman blocks. And ironically, that exact look also aligns far better with Dekker's precision-craft brand than Rust-style snake_case does.

Looking at those two side by side, how does Test 2 land visually for you compared to both Test 1 and the original snake_case version?


i dont know how to answer about either, but lets make it the official syntax for both Dekker and Binchkn


Done. I've made the two micro-decisions for you so there is zero leftover ambiguity, harmonized the three tiny token collisions between Dekker v0.1 and Binchkn Freeze 0.1, and locked everything into one canonical specification: Precision C-Brace (LL(1), 
𝑘
=
1
k=1)—the official unified surface syntax for both Dekker and Binchkn.

1. The Three Default Rulings (Settled)
1.

Case-Folded @Field Punning (So Properties Stay PascalCase):

Fields, schemas, regions, modules, effects, and functions stay PascalCase (just like C#), while locals, parameters, and loop bindings stay camelCase.

Writing @Version with no trailing expression automatically binds to local version (first-letter ASCII case-fold: Version 
↔
↔ version). Writing @Version expr passes an explicit value. You keep C#'s property hierarchy and Binchkn's compact punning with zero extra ceremony.

2.

Canonical Allman Braces (Strictly 
𝑘
=
1
k=1 LL(1)):

The parser permits an optional newline before { on every block header (schema, region, variant, effect, fn, for, parallel, pipeline, match, arena, topology, handle/with, prove, verify).

The canonical formatter emits Allman { on multi-line blocks and allows single-line { ... } for compact 1-line enums/states (state EscrowState { Created | Funded }).

3.

Harmonizing the Three Dekker ↔ Binchkn Token Collisions:

Attributes use @Attr, never [Attr]: Dekker's [Monotonic], [Vectorize], [StrictEpoch], and [CascadeFrom(Parent)] become @Monotonic, @Vectorize, @StrictEpoch, and @CascadeFrom(Parent). That keeps [ ... ] 100% exclusive to compile-time type arguments, units, capabilities, and exports at 
𝑘
=
1
k=1.

Generics use [T], never <T>: Dekker's Id<R>, Span<T>, and Channel<T, N> become Id[R], Span[T], and Channel[T, N]. < and > are strictly comparison operators.

Optionals use Option[T], ? propagates, ?? is a synthesis hole: Replaces Dekker's T? / ?? coalescing with Option[T], postfix expr? error/option propagation, and .Or(fallback)—preventing any clash with ?? typed synthesis holes.

2. Official Unified Syntax Charter (Dekker & Binchkn)

Layer

	

Official Rule

	

Examples




Bracket Partition

	

{ ... } scopes/blocks · [ ... ] types, units, caps, exports · ( ... ) runtime args

	

Columnar[Particle, N], f32[m / s], using [UnsafeHw]




Casing Hierarchy

	

PascalCase: modules, types, regions, fields, functions, consts · camelCase: locals, params · lowercase: keywords & primitives

	

Telemetry.Clearing, StepParticles, p.Px, halfDt2, u64




Bindings & Mutation

	

: type · := bind/default · <- assign · += -= *= compound · bare = is hard error E_BARE_EQ

	

let mut total : u64 := 0, total <- total + 1, p.Px += dx




Termination & Comments

	

Newline-terminated statements (zero ;), // line comments

	

No trailing semicolons anywhere




Comparisons & Logic

	

Non-associative == != < <= > >= (E_CHAINED_CMP) · word booleans and / or / not (parens required when mixing and/or: E_AMBIGUOUS_BOOL)

	

must (a >= 0) and (b < max) else fail ...




Errors & Pipes

	

Return T ! E, short-circuit ?>, value pipe |>, postfix ?, positive guard must <cond> else fail ..., 1-line when <cond> => <stmt>

	

let f := raw ?> DecodeFrame(@rows, @cols)?




Memory & Handles

	

in / inout (second-class borrows), iso (linear move), secret (CT taint), Link[T @G] / Id[R], ~> trapping deref, .Get(h) fallible lookup

	

h ~> Prio, pool.Get(h), acct@Funded(@Fee)




Attributes & Effects

	

@Attr prefix annotations; effect declarations; using [...] explicit capabilities (omitted = pure)

	

@Monotonic, @Vectorize, @isr(@maxStack 512), using [Net]

3. How Real Dekker Code Looks in the Unified Syntax

Here is a native Dekker relational-silicon module (Region + @Monotonic + S+/S- compaction + parallel + prove) written in the exact same Precision C-Brace syntax as Binchkn—showing that both languages now read as one unmistakable family:

Rust
// ============================================================================
//  Physics.dk — Dekker Core Module in Official Unified Precision C-Brace Syntax
// ============================================================================

@profile(systems)
module Sim.Physics exports [Bodies, StepWave, CompactWorld]

@StrictEpoch
region Bodies
{
    Px, Py : f32[m]
    Vx, Vy : f32[m / s]
    Mass   : f32[kg]
    invariant Mass > 0.0[kg]
}

@Vectorize
fn StepWave(world : inout Bodies, dt : in f32[s])
    require dt > 0.0[s]
{
    // S-(Bodies)-free scope: handles upgrade to zero-check ProvenId[Bodies]
    parallel for b in world
    {
        b.Px += b.Vx * dt
        b.Py += b.Vy * dt
    }
}

fn CompactWorld(world : inout Bodies) -> usize
    ensure result <= world.Len
{
    let liveCount := world.Compact()
    prove liveCount <= world.Capacity
    return liveCount
}


Compare that side by side with Test 2 from Binchkn: identical bracket discipline, identical casing hierarchy, identical Allman spacing, identical LL(1) parser rules—matching the calm Swiss-instrument identity of @dekker.

4. Practical Rollout Across Both Repositories

Because the two repositories are at very different stages of implementation, rolling this out cleanly takes two different cadences:

Binchkn (SamKeightley/Binchkn) — Immediate (Low Friction):
Binchkn's prototype/bck_ll1.py already parses Clean C-Brace at 
𝑘
=
1
k=1. Adopting the official syntax only requires:

1.

Allowing optional NL before { on block headers in prototype/bck_ll1.py.

2.

Supporting first-letter case-folded @Field punning in the semantic resolver.

3.

Updating bck fmt, SPEC.md, and rosetta/01..07_*.bck to canonical PascalCase API / camelCase local / Allman { formatting.

Dekker (SamKeightley/dekker) — Staged Syntax-Epoch Flip (Zero Fixpoint Breakage):
Because dekker0 (Rust Stage-0), dekker1 (self-hosting .dk), and active Phase 0–2 PRs currently run on the v0.1 C#-bracket syntax (<T>, ;, =, [Attr]), switching Dekker mid-PR would break the 3-stage dekker2.c == dekker3.c fixpoint. The clean rollout is:

1.

Let the active CI/conformance wave finish cleanly on main.

2.

Land one dedicated Syntax-Epoch PR updating dekker-front (lexer/parser), dekker-dir::fmt, dekker1/src/*.dk, tests/conformance/, and AGENTS.dekker.md atomically so dekker0 and dekker1 stay in lockstep.

Updated Quarantine Law (Law XII):
Dekker and Binchkn now share one official surface syntax and formatter charter, while semantic quarantine stays intact—experimental Binchkn mechanisms (such as LS-UCA Stratum-0 rewind, CF=1 ABI, morph, or ?? CEGIS forks) still clear the 4 Graduation Gates before entering Dekker's compiler backend.

Would you like me to generate a downloadable UNIFIED_SYNTAX.md specification + updated rosetta/ examples ready to drop straight into both repositories as the canonical reference charter?


yep lets do it


I will now generate the canonical UNIFIED_SYNTAX.md charter locking in the Precision C-Brace (
𝑘
=
1
k=1 LL(1)) surface syntax, same-line { formatting rule, PascalCase/camelCase hierarchy, case-folded @Field punning, and formal EBNF grammar for both Dekker and Binchkn.

Unified Precision C-Brace Syntax Charter
cloud_done
undo
redo
file_export
Export
keyboard_arrow_down
share_1
expand_content
close
Unified Precision C-Brace Syntax Charter (Dekker & Binchkn)

Status: Official Canonical Surface Syntax (v1.0) Applies To: SamKeightley/dekker (.dk) & SamKeightley/Binchkn (.bck) Grammar Class: Strict 
𝑂
(
𝑁
)
O(N) Single-Pass LL(1) (
𝑘
=
1
k=1 lookahead, stateless lexer, zero symbol-table feedback)

1. Charter & Scope

Dekker and Binchkn share one unified, precision-craft surface syntax: Precision C-Brace (LL(1)).

This charter combines the calm typographic hierarchy familiar to C# and C-family engineers (PascalCase APIs, camelCase locals, { ... } blocks, // comments) with strict 
𝑘
=
1
k=1 LL(1) mechanical parsing (zero ;, zero <T> generics, zero bare =, zero public modifier spam).

Shared Surface: Both toolchains (dekker fmt and bck fmt) enforce identical lexical tokens, bracket partitioning, casing conventions, and brace placement.

Preserved Semantic Quarantine (Law XII): Sharing a surface syntax does not merge ungraduated semantics. Experimental Binchkn mechanisms (such as LS-UCA Stratum-0 rewind, CF=1 ABI, morph, or CEGIS ?? forks) remain quarantined in Binchkn until they clear the four Graduation Gates.

2. The Exclusive 3-Bracket Partitioning Law

Every ASCII bracket pair has one mutually exclusive grammatical role, eliminating C/C++/C#/Rust lookahead ambiguities permanently:

Bracket Pair

	

Exclusive Grammatical Role

	

Examples




{ ... }

	

Scopes & Declaration Bodies Only. Never used for struct/record value literals.

	

region Bodies { ... }, fn Step(...) { ... }, for p in swarm { ... }




[ ... ]

	

Compile-Time Metadata Only. Generics, dimensional units, capabilities, brands, exports, and pick projections.

	

Columnar[Particle, N], f32[m / s], using [UnsafeHw], exports [...]




( ... )

	

Runtime Values & Arguments Only. Expression grouping, function calls, and schema/variant constructors. Newlines are ignored inside (...) and [...].

	

WireFrame(@Version, @Flags), Pair(settled, wal), (a + b) * c

Because record construction uses parentheses WireFrame(...) rather than braces WireFrame { ... }, { never collides with condition expressions in when x == y { or for p in swarm {.

3. Casing Hierarchy & Case-Folded @Field Punning

Visual clarity comes from consistent typographic hierarchy rather than punctuation clutter:

Category

	

Canonical Casing

	

Examples




Modules, Types, Regions, Schemas, Variants, States, Effects

	

PascalCase

	

Sim.Physics, Bodies, Particle, OpsErr, ClearingPort




Functions, Methods, Fields, Constants, Attributes

	

PascalCase

	

StepWave, DecodeFrame, p.Px, MagicBckn, @StrictEpoch




Locals, Parameters, Loop Bindings, Effect Labels

	

camelCase

	

halfDt2, liveCount, statusReg, dt, swarm




Keywords & Primitive Types

	

lowercase

	

fn, let, mut, in, inout, iso, must, u8, i64, f32, usize

Case-Folded @Field Punning

To preserve C#-style PascalCase properties without losing Binchkn's compact @label punning:

Passing @Version expr binds expr explicitly to parameter/field Version.

Passing @Version with no trailing expression automatically binds to the in-scope local whose name matches via first-letter ASCII case-fold (Version 
↔
↔ version, BodyN 
↔
↔ bodyN).

Prefix @ is not in 
FIRST
(
Expr
)
FIRST(Expr), so named arguments and punning parse strictly at 
𝑘
=
1
k=1.

4. Brace Placement & Statement Termination

Zero Semicolons: Statements terminate at newlines (NL). Accidental trailing ; is normalized by fmt --heal.

Parser Rule (
𝑘
=
1
k=1): The parser accepts { on the same line or after an optional newline on all block headers (schema, region, variant, state, effect, fn, for, parallel, pipeline, when, match, arena, topology, handle/with, prove, verify).

Canonical Formatter Rule (dekker fmt / bck fmt):

Same-line { by default: region Bodies {, fn CompactWorld(world : inout Bodies) -> usize {, for b in world {.

Contract-separated {: When a function has multi-line require or ensure clauses, { drops to its own line immediately beneath the last contract so the body visually separates from the specification.

Single-line { ... }: Permitted for compact state/enum declarations (state EscrowState { Created | Funded | Settled | Aborted }).

5. Operators, Precedence & Error-Proofing Rules

Standalone bare = is a hard lexical error (E_BARE_EQ).

Tier

	

Category

	

Operators / Forms

	

Rule




1

	

Postfix

	

.Field, ~> Field, (args), [T], @State, ?

	

Highest precedence; ~> traps deterministically on stale generation; ? propagates T ! E / Option[T].




2

	

Unary & Mul

	

-, *, /, %, &, |, ^

	

Dimensional units combine via Abelian exponent algebra (f32[m / s] * f32[s] == f32[m]).




3

	

Add & Range

	

+, -, ..

	

+/- require identical unit exponent vectors.




4

	

Comparison

	

==, !=, <, <=, >, >=

	

Non-associative: chaining a < b < c is a static error (E_CHAINED_CMP).




5

	

Word Booleans

	

not, and, or

	

Parentheses required when mixing and with or (E_AMBIGUOUS_BOOL).




6

	

Pipelines

	

|>, ?>

	

Left-to-right subject-first value pipe (|>) and fallible short-circuit pipe (?>).




Stmt

	

Bind & Mutate

	

:, :=, <-, +=, -=, *=, =>

	

: type annotation · := binding/default · <- in-place assign · += compound · => 1-line guard/arm.

Three legacy Dekker v0.1 tokens are harmonized to maintain strict 
𝑘
=
1
k=1 LL(1) across both languages:

Legacy Dekker v0.1

	

Official Unified Syntax

	

Reason




[Monotonic], [Vectorize], [StrictEpoch]

	

@Monotonic, @Vectorize, @StrictEpoch

	

Keeps [ ... ] 100% exclusive to compile-time types, units, capabilities, and exports.




Id<R>, Span<T>, Channel<T, N>

	

Id[R], Span[T], Channel[T, N]

	

Eliminates <T> vs. < unbounded lookahead ambiguity.




T? and x ?? fallback

	

Option[T], postfix expr?, and x.Or(fallback)

	

Frees ?? exclusively for typed synthesis holes (bck check --hole-json).

File         ::= Attr* ( "module" Path ( "exports" "[" IdentList? "]" )? NL )?
                 ( Attr* ( TopDecl | Stmt ) )* EOF ;
Attr         ::= "@" IDENT ( "(" ArgList? ")" )? NL? ;
Path         ::= IDENT ( "." IDENT )* ;
IdentList    ::= IDENT ( "," IDENT )* ;

TopDecl      ::= ImportDecl | ConstDecl | RegionDecl | SchemaDecl
               | VariantDecl | StateDecl | EffectDecl | FnDecl | VerifyDecl ;

ImportDecl   ::= "import" Path NL ;
ConstDecl    ::= "const" IDENT ":" Type ":=" Expr NL ;
StateDecl    ::= "state" IDENT NL? "{" IDENT ( "|" IDENT )* "}" NL? ;

RegionDecl   ::= "region" IDENT TypeParams? NL? "{" NL
                 ( Attr* IdentList ":" Type ( ":=" Expr )? NL )*
                 ( "invariant" Expr NL )* "}" NL? ;

SchemaDecl   ::= "schema" IDENT TypeParams?
                 ( ":=" IDENT "pick" "[" IdentList "]" NL
                 | NL? "{" NL ( Attr* IdentList ":" Type ( ":=" Expr )? NL )*
                   ( "invariant" Expr NL )* "}" NL? ) ;

VariantDecl  ::= "variant" IDENT TypeParams? NL? "{" NL
                 ( IDENT ParamList? NL )* "}" NL? ;

EffectDecl   ::= "effect" IDENT TypeParams? NL? "{" NL
                 ( Attr* "fn" IDENT ParamList ( "->" RetSig )? NL )* "}" NL? ;

FnDecl       ::= "fn" IDENT TypeParams? ParamList ( "->" RetSig )?
                 ( "using" "[" TypeList? "]" )?
                 ( "=>" Expr NL
                 | NL? ( ( "require" | "ensure" ) Expr NL )*
                   NL? "{" NL Stmt* "}" NL? ) ;

RetSig       ::= Type ( "!" Type )? ;
VerifyDecl   ::= "verify" STR NL? "{" NL Stmt* "}" NL? ;

TypeParams   ::= "[" TypeParam ( "," TypeParam )* "]" ;
TypeParam    ::= "@" IDENT | IDENT ( ":" Type )? ;
ParamList    ::= "(" ( Param ( "," Param )* )? ")" ;
Param        ::= "@"? IDENT ":" Type ( ":=" Expr )? ;

Type         ::= CapMode*
                 ( "topology" "[" Type ( "," TypeOrUnit )? "]" ( "@" IDENT )?
                 | IDENT ( "@" IDENT )? ( "[" TypeOrUnit ( "," TypeOrUnit )* "]" )? ) ;
CapMode      ::= "in" | "inout" | "iso" | "secret" ;
TypeOrUnit   ::= INT | "@" IDENT | Type ( ( "/" | "*" ) ( IDENT | "(" TypeOrUnit ")" ) )* ;
TypeList     ::= Type ( "," Type )* ;

Stmt         ::= LetStmt | MustStmt | FailStmt | NarrowStmt | ProveStmt
               | TopologyStmt | ArenaStmt | WhenStmt | MatchStmt
               | LoopStmt | ParStmt | HandleStmt | ReturnStmt | CheckStmt
               | BreakContinueStmt | AssignOrPipeStmt ;

LetStmt      ::= "let" "mut"? ( IDENT | "(" IdentList ")" ) ( ":" Type )? ":=" Expr NL ;
MustStmt     ::= "must" Expr "else" InlineAction ;
FailStmt     ::= "fail" Expr NL ;
NarrowStmt   ::= "narrow" "(" Expr ")" "else" InlineAction ;
ProveStmt    ::= "prove" Expr NL ;
TopologyStmt ::= "topology" "[" Type "," Expr "]" "@" IDENT "as" IDENT NL? "{" NL Stmt* "}" NL? ;
ArenaStmt    ::= "arena" IDENT? NL? "{" NL Stmt* "}" NL? ;
ReturnStmt   ::= "return" Expr? NL ;
CheckStmt    ::= "check" Expr NL ;
BreakContinueStmt ::= ( "break" | "continue" ) NL ;

WhenStmt     ::= "when" Expr
                 ( "=>" InlineAction
                 | NL? "{" NL Stmt* "}"
                   ( "else" "when" Expr NL? "{" NL Stmt* "}" )*
                   ( "else" NL? "{" NL Stmt* "}" )? NL? ) ;
InlineAction ::= ReturnStmt | FailStmt | BreakContinueStmt | Stmt ;

MatchStmt    ::= "match" Expr NL? "{" NL
                 ( Pattern "=>" ( NL? "{" NL Stmt* "}" NL? | Stmt ) )* "}" NL? ;
Pattern      ::= Path ( "(" IdentList? ")" )? ;

LoopStmt     ::= "parallel"? "for" IDENT "in" Expr NL? "{" NL Stmt* "}" NL? ;
ParStmt      ::= "par" NL? "{" NL ( "branch" IDENT ":=" Expr NL )* Stmt* "}" NL? ;
HandleStmt   ::= "handle" NL? "{" NL Stmt* "}" NL? "with" NL? "{" NL
                 ( Pattern "=>" Expr NL )* "}" NL? ;

AssignOrPipeStmt ::= PostfixExpr ( MutOp Expr | ( ( "|>" | "?>" ) LogicExpr )* ) NL ;
MutOp        ::= "<-" | "+=" | "-=" | "*=" ;

Expr         ::= LogicExpr ( ( "|>" | "?>" ) LogicExpr )* ;
LogicExpr    ::= NotExpr ( "and" NotExpr ( "and" NotExpr )* | "or" NotExpr ( "or" NotExpr )* )? ;
NotExpr      ::= "not"? CmpExpr ;
CmpExpr      ::= RangeExpr ( ( "==" | "!=" | "<" | "<=" | ">" | ">=" ) RangeExpr )? ;
RangeExpr    ::= AddExpr ( ".." AddExpr )? ;
AddExpr      ::= MulExpr ( ( "+" | "-" ) MulExpr )* ;
MulExpr      ::= UnaryExpr ( ( "*" | "/" | "%" | "&" | "|" | "^" ) UnaryExpr )* ;
UnaryExpr    ::= "-"? PostfixExpr ;
PostfixExpr  ::= PrimaryExpr ( "." IDENT | "~>" IDENT | "@" IDENT
                             | "(" ArgList? ")" | "[" TypeOrUnit ( "," TypeOrUnit )* "]" | "?" )* ;
ArgList      ::= Arg ( "," Arg )* ;
Arg          ::= "@" IDENT Expr? | Expr ;
PrimaryExpr  ::= "??" | INT | FLOAT | STR | "true" | "false"
               | CapMode IDENT | IDENT | "(" Expr ")" ;
8. Canonical Side-by-Side Examples
Dekker (Sim.Physics.dk)
@profile(systems)
module Sim.Physics exports [Bodies, StepWave, CompactWorld]

@StrictEpoch
region Bodies {
    Px, Py : f32[m]
    Vx, Vy : f32[m / s]
    Mass   : f32[kg]
    invariant Mass > 0.0[kg]
}

@Vectorize
fn StepWave(world : inout Bodies, dt : in f32[s])
    require dt > 0.0[s]
{
    parallel for b in world {
        b.Px += b.Vx * dt
        b.Py += b.Vy * dt
    }
}

fn CompactWorld(world : inout Bodies) -> usize {
    let liveCount := world.Compact()
    prove liveCount <= world.Capacity
    return liveCount
}
Binchkn (Telemetry.Clearing.bck)
@profile(systems)
module Telemetry.Clearing exports [WireFrame, OpsErr, DecodeFrame]

const MagicBckn  : u32   := 0x4E4B_4342
const MaxPayload : usize := 16_384

schema WireFrame {
    Version, Flags : u8
    Seq            : u64
    Body           : Slice[u8]
    invariant Body.Len <= 16_384
}

variant OpsErr {
    Truncated(needed : usize, actual : usize)
    BadMagic(found : u32)
    Oversized(declared : usize)
}

fn DecodeFrame(buf : in Slice[u8]) -> WireFrame ! OpsErr {
    must buf.Len >= 16 else fail Truncated(@needed 16, @actual buf.Len)

    let magic := buf.U32Le(0)
    must magic == MagicBckn else fail BadMagic(@found magic)

    let version := buf.U8(4)
    let flags   := buf.U8(5)
    let bodyN   := buf.U16Le(6) as usize
    must (bodyN <= MaxPayload) and (16 + bodyN <= buf.Len) else fail Oversized(@declared bodyN)

    let seq  := buf.U64Le(8)
    let body := buf.Slice(16, bodyN)
    return WireFrame(@Version, @Flags, @Seq, @Body)
}
9. Repository Rollout Checklist

Binchkn (SamKeightley/Binchkn):

Allow optional NL before { on block headers in prototype/bck_ll1.py.

Add first-letter ASCII case-folded @Field punning resolution to prototype/bck_sema.py.

Reformat rosetta/01..07_*.bck and SPEC.md to canonical PascalCase API / camelCase local / same-line { style.

Dekker (SamKeightley/dekker):

Complete the active Phase 0 CI & conformance baseline on main.

Execute one atomic Syntax-Epoch PR updating dekker-front, dekker-dir::fmt, dekker1/src/*.dk, tests/conformance/, and AGENTS.dekker.md together so the 3-stage dekker2.c == dekker3.c fixpoint never breaks.

I've created UNIFIED_SYNTAX.md with the complete Precision C-Brace (
𝑘
=
1
k=1 LL(1)) specification, same-line { formatting rule, PascalCase/camelCase hierarchy, case-folded @Field punning, Dekker 
↔
↔ Binchkn token harmonization, formal EBNF grammar, and rollout checklist for both repositories.

Would you like to update prototype/bck_ll1.py and one of the Rosetta files next to match this charter, or move straight into planning the Dekker Syntax-Epoch PR?


yes please

Python
from pathlib import Path
print("CWD:", list(Path(".").iterdir()))
print("/tmp:", [p.name for p in Path("/tmp").iterdir() if "bck" in p.name or "dekker" in p.name or "binchkn" in p.name])


Code output
CWD: [PosixPath('input_file_5.png'), PosixPath('input_file_4.png'), PosixPath('input_file_3.png'), PosixPath('input_file_2.png'), PosixPath('input_file_1.png'), PosixPath('input_file_0.png')]
/tmp: []


Python
import json
import subprocess
import sys
import zipfile
from pathlib import Path

stage = Path("/tmp/unified_pack")
if stage.exists():
    import shutil
    shutil.rmtree(stage)
stage.mkdir(parents=True)

bck_ll1_code = r'''#!/usr/bin/env python3
"""
Binchkn & Dekker Unified Precision C-Brace LL(1) (k=1) Lexer, Parser,
Static Gate, Case-Folded @Field Pun Resolver, and .bcki Contract Outliner.

Implements the Unified Syntax Charter:
  - Strict k=1 LL(1) stateless lexing (zero symbol-table feedback)
  - Bracket partition: { ... } scopes | [ ... ] types/units/caps/exports | ( ... ) args
  - Canonical same-line `{` with optional NL before `{` (e.g. after multi-line require/ensure)
  - Zero `;` (E_SEMICOLON), zero bare `=` (E_BARE_EQ), zero `<T>` generics
  - Prefix `@Attr` annotations (`@profile`, `@isr`, `@StrictEpoch`, `@Vectorize`, `@since`, `@tail`)
  - `PascalCase` API / `camelCase` locals with first-letter ASCII case-folded `@Field` punning
  - Static safety gates: E_BARE_EQ, E_SEMICOLON, E_CHAINED_CMP, E_AMBIGUOUS_BOOL,
    E_ISR_ALLOC, E_ISR_ASYNC, E_SECRET_BRANCH, E_LOOP_CTRL
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass, field
import json
from pathlib import Path
import re
import sys
from typing import Dict, List, Optional, Set, Tuple


KEYWORDS: Set[str] = {
    "module", "exports", "import", "const", "schema", "region", "variant", "state",
    "effect", "fn", "verify", "law", "forall", "let", "mut", "return", "fail",
    "must", "narrow", "else", "when", "match", "for", "parallel", "repeat", "each",
    "while", "in", "inout", "iso", "val", "secret", "break", "continue", "arena",
    "topology", "as", "par", "branch", "handle", "with", "resume", "check", "prove",
    "require", "ensure", "invariant", "using", "pick", "and", "or", "not", "true",
    "false", "Some", "None", "Ok", "Err",
}

MULTI_OPS: List[Tuple[str, str]] = [
    (":=", "COLON_EQ"),
    ("<-", "LARROW"),
    ("->", "RARROW"),
    ("=>", "FAT_ARROW"),
    ("|>", "PIPE"),
    ("?>", "QPIPE"),
    ("~>", "TILDE_GT"),
    ("??", "HOLE"),
    ("..", "DOTDOT"),
    ("==", "EQEQ"),
    ("!=", "NEQ"),
    ("<=", "LTE"),
    (">=", "GTE"),
    ("+=", "PLUS_EQ"),
    ("-=", "MINUS_EQ"),
    ("*=", "STAR_EQ"),
    ("/=", "SLASH_EQ"),
]

SINGLE_OPS: Dict[str, str] = {
    "{": "LBRACE",
    "}": "RBRACE",
    "[": "LBRACK",
    "]": "RBRACK",
    "(": "LPAREN",
    ")": "RPAREN",
    ":": "COLON",
    ",": "COMMA",
    ".": "DOT",
    "@": "AT",
    "!": "BANG",
    "?": "QUESTION",
    "|": "BAR",
    "&": "AMP",
    "^": "CARET",
    "+": "PLUS",
    "-": "MINUS",
    "*": "STAR",
    "/": "SLASH",
    "%": "PERCENT",
    "<": "LT",
    ">": "GT",
    "=": "EQ",
    ";": "SEMI",
}

CMP_KINDS: Set[str] = {"EQEQ", "NEQ", "LT", "LTE", "GT", "GTE"}
ASSIGN_KINDS: Set[str] = {"LARROW", "PLUS_EQ", "MINUS_EQ", "STAR_EQ", "SLASH_EQ"}
CAP_MODES: Set[str] = {"IN", "INOUT", "ISO", "MUT", "VAL", "SECRET"}


@dataclass(frozen=True)
class Token:
    kind: str
    val: str
    line: int
    col: int


class BckDiagnosticError(Exception):
    def __init__(self, code: str, msg: str, line: int, col: int, fix: str, filename: str = "<mem>"):
        super().__init__(f"{filename}:{line}:{col}: {code}: {msg}")
        self.code = code
        self.msg = msg
        self.line = line
        self.col = col
        self.fix = fix
        self.filename = filename

    def to_agent_json(self) -> str:
        return json.dumps({
            "code": self.code,
            "loc": f"{self.filename}:{self.line}:{self.col}",
            "msg": self.msg,
            "fix": self.fix,
        })


def case_fold_field_to_local(field_name: str) -> str:
    """First-letter ASCII case-fold for canonical @Field punning (e.g. Version -> version)."""
    if not field_name:
        return field_name
    return field_name[0].lower() + field_name[1:]


def lex(src: str, filename: str = "<mem>") -> List[Token]:
    """Stateless O(N) lexer; suppresses NL inside (...) and [...]."""
    tokens: List[Token] = []
    i = 0
    n = len(src)
    line = 1
    col = 1
    paren_depth = 0
    brack_depth = 0

    # Allow Unix shebang on line 1 for @profile(script)
    if src.startswith("#!"):
        while i < n and src[i] != "\n":
            i += 1

    while i < n:
        ch = src[i]

        if ch in (" ", "\t", "\r"):
            i += 1
            col += 1
            continue

        if ch == "\n":
            if paren_depth == 0 and brack_depth == 0:
                if not tokens or tokens[-1].kind != "NL":
                    tokens.append(Token("NL", "\n", line, col))
            i += 1
            line += 1
            col = 1
            continue

        # Line comment //
        if ch == "/" and i + 1 < n and src[i + 1] == "/":
            while i < n and src[i] != "\n":
                i += 1
            continue

        # String literal
        if ch == '"':
            start_col = col
            i += 1
            col += 1
            buf = ['"']
            while i < n and src[i] != '"':
                if src[i] == "\\" and i + 1 < n:
                    buf.append(src[i])
                    buf.append(src[i + 1])
                    i += 2
                    col += 2
                elif src[i] == "\n":
                    raise BckDiagnosticError("E_UNTERM_STR", "Unterminated string literal", line, start_col, 'close with "', filename)
                else:
                    buf.append(src[i])
                    i += 1
                    col += 1
            if i >= n:
                raise BckDiagnosticError("E_UNTERM_STR", "Unterminated string literal", line, start_col, 'close with "', filename)
            buf.append('"')
            i += 1
            col += 1
            tokens.append(Token("STRING", "".join(buf), line, start_col))
            continue

        # Char literal
        if ch == "'":
            start_col = col
            i += 1
            col += 1
            buf = ["'"]
            if i < n and src[i] == "\\" and i + 1 < n:
                buf.append(src[i])
                buf.append(src[i + 1])
                i += 2
                col += 2
            elif i < n and src[i] != "'":
                buf.append(src[i])
                i += 1
                col += 1
            if i >= n or src[i] != "'":
                raise BckDiagnosticError("E_UNTERM_CHAR", "Unterminated character literal", line, start_col, "close with '", filename)
            buf.append("'")
            i += 1
            col += 1
            tokens.append(Token("CHAR", "".join(buf), line, start_col))
            continue

        # Number literal (hex / bin / dec / float with '_')
        if ch.isdigit():
            start_col = col
            j = i
            if src[j:j + 2] in ("0x", "0X", "0b", "0B"):
                j += 2
                while j < n and (src[j].isalnum() or src[j] == "_"):
                    j += 1
            else:
                while j < n and (src[j].isdigit() or src[j] == "_"):
                    j += 1
                if j + 1 < n and src[j] == "." and src[j + 1].isdigit():
                    j += 1
                    while j < n and (src[j].isdigit() or src[j] == "_"):
                        j += 1
            val = src[i:j]
            tokens.append(Token("NUMBER", val, line, start_col))
            col += (j - i)
            i = j
            continue

        # Identifier or keyword
        if ch.isalpha() or ch == "_":
            start_col = col
            j = i
            while j < n and (src[j].isalnum() or src[j] == "_"):
                j += 1
            val = src[i:j]
            kind = val.upper() if val in KEYWORDS else "IDENT"
            tokens.append(Token(kind, val, line, start_col))
            col += (j - i)
            i = j
            continue

        # Multi-character operators
        matched = False
        for sym, kind in MULTI_OPS:
            if src.startswith(sym, i):
                tokens.append(Token(kind, sym, line, col))
                i += len(sym)
                col += len(sym)
                matched = True
                break
        if matched:
            continue

        # Single-character operators & hard lexical rejections
        if ch == ";":
            raise BckDiagnosticError(
                "E_SEMICOLON",
                "Semicolons are forbidden in Precision C-Brace syntax",
                line, col, "remove ';' (statements are newline-terminated)", filename,
            )

        if ch in SINGLE_OPS:
            kind = SINGLE_OPS[ch]
            if kind == "EQ":
                raise BckDiagnosticError(
                    "E_BARE_EQ",
                    "Standalone '=' is forbidden in Precision C-Brace syntax",
                    line, col, "use ':=' for binding, '<-' for mutation, or '==' for equality", filename,
                )
            if kind == "LPAREN":
                paren_depth += 1
            elif kind == "RPAREN":
                paren_depth = max(0, paren_depth - 1)
            elif kind == "LBRACK":
                brack_depth += 1
            elif kind == "RBRACK":
                brack_depth = max(0, brack_depth - 1)
            tokens.append(Token(kind, ch, line, col))
            i += 1
            col += 1
            continue

        raise BckDiagnosticError("E_LEX", f"Unexpected character {ch!r}", line, col, "remove or replace character", filename)

    tokens.append(Token("EOF", "", line, col))
    return tokens


@dataclass
class HoleInfo:
    fn_name: str
    line: int
    col: int
    return_type: str
    capabilities: List[str]
    locals_in_scope: List[str]
    proven_facts: List[str]


@dataclass
class ParseReport:
    filename: str
    profile: Optional[str] = None
    module_name: Optional[str] = None
    exports: List[str] = field(default_factory=list)
    outline_lines: List[str] = field(default_factory=list)
    holes: List[HoleInfo] = field(default_factory=list)
    case_folded_puns: List[Tuple[str, str]] = field(default_factory=list)
    token_count: int = 0


class Parser:
    """Strict k=1 LL(1) recursive-descent parser for Precision C-Brace."""

    def __init__(self, tokens: List[Token], filename: str = "<mem>"):
        self.tokens = tokens
        self.filename = filename
        self.pos = 0
        self.report = ParseReport(filename=filename, token_count=max(0, len(tokens) - 1))

        # Per-function static gate state
        self._fn_name = "<top>"
        self._fn_ret = "Unit"
        self._fn_caps: List[str] = []
        self._fn_locals: List[str] = []
        self._fn_facts: List[str] = []
        self._secret_vars: Set[str] = set()
        self._in_isr = False
        self._loop_depth = 0
        self._in_cond = False

    def peek(self) -> Token:
        return self.tokens[self.pos]

    def advance(self) -> Token:
        t = self.tokens[self.pos]
        if self.pos < len(self.tokens) - 1:
            self.pos += 1
        return t

    def skip_nls(self) -> None:
        while self.peek().kind == "NL":
            self.advance()

    def consume_opt_nl(self) -> None:
        if self.peek().kind == "NL":
            self.advance()

    def expect(self, kind: str, fix: str = "") -> Token:
        t = self.peek()
        if t.kind != kind:
            raise BckDiagnosticError(
                "E_PARSE",
                f"Expected {kind}, found {t.kind} ({t.val!r})",
                t.line, t.col, fix or f"insert {kind}", self.filename,
            )
        return self.advance()

    def expect_block_open(self) -> None:
        """Canonical same-line `{`, while allowing optional NL before `{` (k=1 LL(1))."""
        self.skip_nls()
        self.expect("LBRACE", "open block with '{'")
        self.skip_nls()

    def parse_file(self) -> ParseReport:
        self.skip_nls()
        while self.peek().kind != "EOF":
            attrs = self._parse_attrs()
            self.skip_nls()
            k = self.peek().kind
            if k == "EOF":
                break
            if k == "MODULE":
                self._parse_module(attrs)
            elif k == "IMPORT":
                self._parse_import()
            elif k == "CONST":
                self._parse_const(attrs)
            elif k == "STATE":
                self._parse_state(attrs)
            elif k in ("SCHEMA", "REGION"):
                self._parse_schema_or_region(attrs)
            elif k == "VARIANT":
                self._parse_variant(attrs)
            elif k == "EFFECT":
                self._parse_effect(attrs)
            elif k == "FN":
                self._parse_fn(attrs, in_effect=False)
            elif k == "VERIFY":
                self._parse_verify()
            elif k == "LBRACK":
                t = self.peek()
                raise BckDiagnosticError(
                    "E_LEGACY_ATTR",
                    "Prefix '[Attr]' annotations are deprecated in Precision C-Brace",
                    t.line, t.col, "rewrite '[Attr]' as '@Attr'", self.filename,
                )
            else:
                t = self.peek()
                raise BckDiagnosticError(
                    "E_TOP_DECL",
                    f"Unexpected token {t.val!r} at top level",
                    t.line, t.col, "expected module/import/const/state/schema/region/variant/effect/fn/verify", self.filename,
                )
            self.skip_nls()
        return self.report

    # ── Annotations ──────────────────────────────────────────────────────────

    def _parse_attrs(self) -> List[str]:
        attrs: List[str] = []
        while self.peek().kind == "AT":
            self.advance()
            name = self.expect("IDENT").val
            text = f"@{name}"
            if self.peek().kind == "LPAREN":
                raw = self._parse_balanced_group("LPAREN", "RPAREN")
                text += raw
                if name == "profile":
                    self.report.profile = raw.strip("()")
                    self.report.outline_lines.append(text)
            attrs.append(text)
            self.skip_nls()
        return attrs

    def _parse_balanced_group(self, open_k: str, close_k: str) -> str:
        t0 = self.expect(open_k)
        parts = [t0.val]
        depth = 1
        while depth > 0 and self.peek().kind != "EOF":
            t = self.advance()
            if t.kind == open_k:
                depth += 1
            elif t.kind == close_k:
                depth -= 1
            if t.kind != "NL":
                parts.append(t.val)
        return " ".join(parts).replace("( ", "(").replace(" )", ")").replace("[ ", "[").replace(" ]", "]")

    # ── Top-level declarations ───────────────────────────────────────────────

    def _parse_module(self, attrs: List[str]) -> None:
        self.expect("MODULE")
        mod_parts = [self.expect("IDENT").val]
        while self.peek().kind == "DOT":
            self.advance()
            mod_parts.append(self.expect("IDENT").val)
        self.report.module_name = ".".join(mod_parts)
        exports: List[str] = []
        if self.peek().kind == "EXPORTS":
            self.advance()
            self.expect("LBRACK")
            while self.peek().kind not in ("RBRACK", "EOF"):
                exports.append(self.expect("IDENT").val)
                if self.peek().kind == "COMMA":
                    self.advance()
            self.expect("RBRACK")
        self.report.exports = exports
        self.report.outline_lines.append(f"module {self.report.module_name} exports [{', '.join(exports)}]")
        self.consume_opt_nl()

    def _parse_import(self) -> None:
        self.expect("IMPORT")
        parts = [self.expect("IDENT").val]
        while self.peek().kind == "DOT":
            self.advance()
            parts.append(self.expect("IDENT").val)
        self.consume_opt_nl()

    def _parse_const(self, attrs: List[str]) -> None:
        self.expect("CONST")
        name = self.expect("IDENT").val
        self.expect("COLON")
        ty = self._parse_type()
        self.expect("COLON_EQ")
        self._parse_expr()
        self.report.outline_lines.append(f"const {name} : {ty}")
        self.consume_opt_nl()

    def _parse_state(self, attrs: List[str]) -> None:
        self.expect("STATE")
        name = self.expect("IDENT").val
        self.expect_block_open()
        tags = [self.expect("IDENT").val]
        while self.peek().kind == "BAR":
            self.advance()
            self.skip_nls()
            tags.append(self.expect("IDENT").val)
        self.skip_nls()
        self.expect("RBRACE")
        self.report.outline_lines.append(f"state {name} {{ {' | '.join(tags)} }}")
        self.consume_opt_nl()

    def _parse_schema_or_region(self, attrs: List[str]) -> None:
        kw = self.advance().val
        name = self.expect("IDENT").val
        tparams = self._parse_opt_type_params()
        if self.peek().kind == "COLON_EQ":
            self.advance()
            base_ty = self._parse_type()
            self.expect("PICK")
            picked = self._parse_balanced_group("LBRACK", "RBRACK")
            self.report.outline_lines.append(f"{kw} {name}{tparams} := {base_ty} pick {picked}")
            self.consume_opt_nl()
            return

        self.expect_block_open()
        fields_out: List[str] = []
        while self.peek().kind not in ("RBRACE", "EOF"):
            f_attrs = self._parse_attrs()
            if self.peek().kind == "INVARIANT":
                self.advance()
                self._parse_cond_expr()
                self.skip_nls()
                continue
            fnames = [self.expect("IDENT").val]
            while self.peek().kind == "COMMA":
                self.advance()
                fnames.append(self.expect("IDENT").val)
            self.expect("COLON")
            fty = self._parse_type()
            if self.peek().kind == "COLON_EQ":
                self.advance()
                self._parse_expr()
            prefix = (" ".join(f_attrs) + " ") if f_attrs else ""
            fields_out.append(f"{prefix}{', '.join(fnames)} : {fty}")
            self.skip_nls()
        self.expect("RBRACE")
        attr_prefix = (" ".join(attrs) + " ") if attrs else ""
        self.report.outline_lines.append(f"{attr_prefix}{kw} {name}{tparams} {{ {'; '.join(fields_out)} }}")
        self.consume_opt_nl()

    def _parse_variant(self, attrs: List[str]) -> None:
        self.expect("VARIANT")
        name = self.expect("IDENT").val
        tparams = self._parse_opt_type_params()
        self.expect_block_open()
        cases: List[str] = []
        while self.peek().kind not in ("RBRACE", "EOF"):
            cname = self.expect("IDENT").val
            if self.peek().kind == "LPAREN":
                payload = self._parse_balanced_group("LPAREN", "RPAREN")
                cases.append(f"{cname}{payload}")
            else:
                cases.append(cname)
            self.skip_nls()
        self.expect("RBRACE")
        self.report.outline_lines.append(f"variant {name}{tparams} {{ {' | '.join(cases)} }}")
        self.consume_opt_nl()

    def _parse_effect(self, attrs: List[str]) -> None:
        self.expect("EFFECT")
        name = self.expect("IDENT").val
        self.expect_block_open()
        ops: List[str] = []
        while self.peek().kind not in ("RBRACE", "EOF"):
            op_attrs = self._parse_attrs()
            sig = self._parse_fn(op_attrs, in_effect=True)
            ops.append(sig)
            self.skip_nls()
        self.expect("RBRACE")
        self.report.outline_lines.append(f"effect {name} {{ {' ; '.join(ops)} }}")
        self.consume_opt_nl()

    def _parse_fn(self, attrs: List[str], in_effect: bool) -> str:
        self.expect("FN")
        name = self.expect("IDENT").val
        tparams = self._parse_opt_type_params()
        self.expect("LPAREN")

        prev_state = (
            self._fn_name, self._fn_ret, self._fn_caps,
            self._fn_locals, self._fn_facts, self._secret_vars,
            self._in_isr, self._loop_depth,
        )
        self._fn_name = name
        self._fn_ret = "Unit"
        self._fn_caps = []
        self._fn_locals = []
        self._fn_facts = []
        self._secret_vars = set()
        self._in_isr = any(a.startswith("@isr") for a in attrs)
        self._loop_depth = 0

        params_out: List[str] = []
        while self.peek().kind not in ("RPAREN", "EOF"):
            is_flag = False
            if self.peek().kind == "AT":
                self.advance()
                is_flag = True
            pname = self.expect("IDENT").val
            self.expect("COLON")
            pty = self._parse_type()
            if "secret " in pty:
                self._secret_vars.add(pname)
            self._fn_locals.append(f"{pname}:{pty}")
            default_part = ""
            if self.peek().kind == "COLON_EQ":
                self.advance()
                self._parse_expr()
                default_part = " := ..."
            params_out.append(f"{'@' if is_flag else ''}{pname} : {pty}{default_part}")
            if self.peek().kind == "COMMA":
                self.advance()
        self.expect("RPAREN")

        ret_part = ""
        if self.peek().kind == "RARROW":
            self.advance()
            ret_ty = self._parse_type()
            self._fn_ret = ret_ty
            ret_part = f" -> {ret_ty}"

        using_part = ""
        if self.peek().kind == "USING":
            self.advance()
            self.expect("LBRACK")
            caps: List[str] = []
            while self.peek().kind not in ("RBRACK", "EOF"):
                caps.append(self.expect("IDENT").val)
                if self.peek().kind == "COMMA":
                    self.advance()
            self.expect("RBRACK")
            self._fn_caps = caps
            using_part = f" using [{', '.join(caps)}]"

        contracts: List[str] = []
        while True:
            self.skip_nls()
            if self.peek().kind in ("REQUIRE", "ENSURE"):
                ck = self.advance().val
                expr_txt = self._parse_cond_expr()
                self._fn_facts.append(f"{ck} {expr_txt}")
                contracts.append(f"{ck} {expr_txt}")
            else:
                break

        attr_str = (" ".join(attrs) + " ") if attrs else ""
        contract_str = (" | " + " | ".join(contracts)) if contracts else ""
        sig = f"{attr_str}fn {name}{tparams}({', '.join(params_out)}){ret_part}{using_part}{contract_str}"

        if not in_effect:
            self.report.outline_lines.append(sig)
            if self.peek().kind == "FAT_ARROW":
                self.advance()
                self._parse_expr()
                self.consume_opt_nl()
            else:
                self.expect_block_open()
                self._parse_block()
                self.expect("RBRACE")
                self.consume_opt_nl()

        (
            self._fn_name, self._fn_ret, self._fn_caps,
            self._fn_locals, self._fn_facts, self._secret_vars,
            self._in_isr, self._loop_depth,
        ) = prev_state
        return sig

    def _parse_verify(self) -> None:
        self.expect("VERIFY")
        self.expect("STRING")
        self.expect_block_open()
        self._parse_block()
        self.expect("RBRACE")
        self.consume_opt_nl()

    # ── Types ────────────────────────────────────────────────────────────────

    def _parse_opt_type_params(self) -> str:
        if self.peek().kind != "LBRACK":
            return ""
        return self._parse_balanced_group("LBRACK", "RBRACK")

    def _parse_type(self) -> str:
        parts: List[str] = []
        while self.peek().kind in CAP_MODES:
            parts.append(self.advance().val)
        if self.peek().kind == "TOPOLOGY":
            parts.append(self.advance().val)
        else:
            parts.append(self.expect("IDENT").val)
        while self.peek().kind == "DOT":
            self.advance()
            parts.append("." + self.expect("IDENT").val)
        if self.peek().kind == "LBRACK":
            parts.append(self._parse_balanced_group("LBRACK", "RBRACK"))
        while self.peek().kind == "AT":
            self.advance()
            parts.append("@" + self.expect("IDENT").val)
        if self.peek().kind == "BANG":
            self.advance()
            err_ty = self._parse_type()
            parts.append(f" ! {err_ty}")
        return " ".join(parts).replace(" .", ".").replace(" [", "[").replace(" @", "@").replace("  !", " !")

    # ── Statements & Blocks ──────────────────────────────────────────────────

    def _parse_block(self) -> None:
        self.skip_nls()
        while self.peek().kind not in ("RBRACE", "EOF"):
            self._parse_stmt()
            self.skip_nls()

    def _parse_stmt(self) -> None:
        t = self.peek()
        k = t.kind

        if k == "LET":
            self.advance()
            if self.peek().kind == "MUT":
                self.advance()
            if self.peek().kind == "LPAREN":
                # Tuple destructuring: let (a, b) := expr
                self.advance()
                while self.peek().kind not in ("RPAREN", "EOF"):
                    vname = self.expect("IDENT").val
                    self._fn_locals.append(f"{vname}:inferred")
                    if self.peek().kind == "COMMA":
                        self.advance()
                self.expect("RPAREN")
                self.expect("COLON_EQ")
                self._parse_expr()
            else:
                vname = self.expect("IDENT").val
                vty = "inferred"
                if self.peek().kind == "COLON":
                    self.advance()
                    vty = self._parse_type()
                    if "secret " in vty:
                        self._secret_vars.add(vname)
                self._fn_locals.append(f"{vname}:{vty}")
                self.expect("COLON_EQ")
                self._parse_expr()
            self.consume_opt_nl()
            return

        if k in ("BREAK", "CONTINUE"):
            if self._loop_depth == 0:
                raise BckDiagnosticError(
                    "E_LOOP_CTRL",
                    f"{t.val!r} is only valid inside a 'for' or 'repeat' loop",
                    t.line, t.col, "move inside a loop or use return/fail", self.filename,
                )
            self.advance()
            self.consume_opt_nl()
            return

        if k == "RETURN":
            self.advance()
            if self.peek().kind not in ("NL", "RBRACE", "EOF"):
                self._parse_expr()
            self.consume_opt_nl()
            return

        if k == "FAIL":
            self.advance()
            self._parse_expr()
            self.consume_opt_nl()
            return

        if k in ("MUST", "NARROW"):
            kw = self.advance().val
            cond_txt = self._parse_cond_expr()
            self._fn_facts.append(f"{kw} {cond_txt}")
            self.expect("ELSE")
            self._parse_inline_action()
            self.consume_opt_nl()
            return

        if k == "WHEN":
            self.advance()
            self._parse_cond_expr()
            if self.peek().kind == "FAT_ARROW":
                self.advance()
                self._parse_inline_action()
            else:
                self.expect_block_open()
                self._parse_block()
                self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k in ("FOR", "PARALLEL", "REPEAT"):
            if k == "PARALLEL":
                if self._in_isr:
                    raise BckDiagnosticError("E_ISR_ASYNC", "'parallel' is forbidden inside @isr", t.line, t.col, "use sequential loop in @isr", self.filename)
                self.advance()
                self.expect("FOR")
                iname = self.expect("IDENT").val
                self.expect("IN")
                self._parse_expr()
                self._fn_locals.append(f"{iname}:elem")
            elif k == "FOR":
                self.advance()
                iname = self.expect("IDENT").val
                self.expect("IN")
                self._parse_expr()
                self._fn_locals.append(f"{iname}:elem")
            else:
                self.advance()
                if self.peek().kind == "EACH":
                    self.advance()
                    iname = self.expect("IDENT").val
                    self.expect("IN")
                    self._parse_expr()
                    self._fn_locals.append(f"{iname}:elem")
                else:
                    self.expect("WHILE")
                    self._parse_cond_expr()
            self.expect_block_open()
            self._loop_depth += 1
            try:
                self._parse_block()
            finally:
                self._loop_depth -= 1
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k == "MATCH":
            self.advance()
            self._parse_cond_expr()
            self.expect_block_open()
            while self.peek().kind not in ("RBRACE", "EOF"):
                self._parse_pattern()
                self.expect("FAT_ARROW")
                if self.peek().kind == "LBRACE":
                    self.expect_block_open()
                    self._parse_block()
                    self.expect("RBRACE")
                else:
                    self._parse_inline_action()
                self.skip_nls()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k == "ARENA":
            if self._in_isr:
                raise BckDiagnosticError("E_ISR_ALLOC", "'arena' allocation is forbidden inside @isr", t.line, t.col, "use static ring/slab passed by caller", self.filename)
            self.advance()
            if self.peek().kind == "IDENT":
                self.advance()
            self.expect_block_open()
            self._parse_block()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k == "TOPOLOGY":
            self.advance()
            self._parse_balanced_group("LBRACK", "RBRACK")
            self.expect("AT")
            self.expect("IDENT")
            self.expect("AS")
            pname = self.expect("IDENT").val
            self._fn_locals.append(f"{pname}:topology")
            self.expect_block_open()
            self._parse_block()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k == "PAR":
            if self._in_isr:
                raise BckDiagnosticError("E_ISR_ASYNC", "'par' concurrency is forbidden inside @isr", t.line, t.col, "remove 'par' inside @isr", self.filename)
            self.advance()
            self.expect_block_open()
            self._parse_block()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k == "BRANCH":
            self.advance()
            bname = self.expect("IDENT").val
            self._fn_locals.append(f"{bname}:branch")
            self.expect("COLON_EQ")
            self._parse_expr()
            self.consume_opt_nl()
            return

        if k == "HANDLE":
            self.advance()
            self.expect_block_open()
            self._parse_block()
            self.expect("RBRACE")
            self.skip_nls()
            self.expect("WITH")
            self.expect_block_open()
            while self.peek().kind not in ("RBRACE", "EOF"):
                self._parse_expr()
                self.expect("FAT_ARROW")
                self._parse_inline_action()
                self.skip_nls()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        if k in ("CHECK", "PROVE"):
            self.advance()
            self._parse_cond_expr()
            self.consume_opt_nl()
            return

        if k == "LAW":
            self.advance()
            self.expect("IDENT")
            self.expect("FORALL")
            self._parse_balanced_group("LPAREN", "RPAREN")
            self.expect_block_open()
            self._parse_block()
            self.expect("RBRACE")
            self.consume_opt_nl()
            return

        # Expression or assignment statement
        self._parse_expr()
        if self.peek().kind in ASSIGN_KINDS:
            self.advance()
            self._parse_expr()
        self.consume_opt_nl()

    def _parse_inline_action(self) -> None:
        k = self.peek().kind
        if k == "RETURN":
            self.advance()
            if self.peek().kind not in ("NL", "RBRACE", "EOF"):
                self._parse_expr()
        elif k == "FAIL":
            self.advance()
            self._parse_expr()
        elif k in ("BREAK", "CONTINUE"):
            if self._loop_depth == 0:
                t = self.peek()
                raise BckDiagnosticError("E_LOOP_CTRL", f"{t.val!r} outside loop", t.line, t.col, "move inside loop", self.filename)
            self.advance()
        else:
            self._parse_expr()
            if self.peek().kind in ASSIGN_KINDS:
                self.advance()
                self._parse_expr()

    def _parse_pattern(self) -> None:
        if self.peek().kind in ("IDENT", "SOME", "NONE", "OK", "ERR"):
            self.advance()
            if self.peek().kind == "LPAREN":
                self._parse_balanced_group("LPAREN", "RPAREN")
        else:
            self._parse_expr()

    # ── Expressions (Strict Precedence & Safety Gates) ───────────────────────

    def _parse_cond_expr(self) -> str:
        prev = self._in_cond
        self._in_cond = True
        try:
            return self._parse_expr()
        finally:
            self._in_cond = prev

    def _parse_expr(self) -> str:
        return self._parse_pipe()

    def _parse_pipe(self) -> str:
        left = self._parse_logic()
        while self.peek().kind in ("PIPE", "QPIPE"):
            op = self.advance().val
            right = self._parse_logic()
            left = f"{left} {op} {right}"
        return left

    def _parse_logic(self) -> str:
        left = self._parse_cmp()
        seen_op: Optional[str] = None
        while self.peek().kind in ("AND", "OR"):
            op_tok = self.advance()
            if seen_op is not None and seen_op != op_tok.kind:
                raise BckDiagnosticError(
                    "E_AMBIGUOUS_BOOL",
                    "Mixing 'and' and 'or' without explicit parentheses is forbidden",
                    op_tok.line, op_tok.col, "wrap sub-expressions in (...)", self.filename,
                )
            seen_op = op_tok.kind
            right = self._parse_cmp()
            left = f"{left} {op_tok.val} {right}"
        return left

    def _parse_cmp(self) -> str:
        left = self._parse_bit_or()
        if self.peek().kind in CMP_KINDS:
            op = self.advance()
            right = self._parse_bit_or()
            if self.peek().kind in CMP_KINDS:
                t2 = self.peek()
                raise BckDiagnosticError(
                    "E_CHAINED_CMP",
                    "Chained comparisons are forbidden (non-associative)",
                    t2.line, t2.col, "split using explicit 'and'", self.filename,
                )
            return f"{left} {op.val} {right}"
        return left

    def _parse_bit_or(self) -> str:
        left = self._parse_bit_xor()
        while self.peek().kind == "BAR":
            op = self.advance().val
            left = f"{left} {op} {self._parse_bit_xor()}"
        return left

    def _parse_bit_xor(self) -> str:
        left = self._parse_bit_and()
        while self.peek().kind == "CARET":
            op = self.advance().val
            left = f"{left} {op} {self._parse_bit_and()}"
        return left

    def _parse_bit_and(self) -> str:
        left = self._parse_range()
        while self.peek().kind == "AMP":
            op = self.advance().val
            left = f"{left} {op} {self._parse_range()}"
        return left

    def _parse_range(self) -> str:
        left = self._parse_add()
        if self.peek().kind == "DOTDOT":
            self.advance()
            right = self._parse_add()
            return f"{left}..{right}"
        return left

    def _parse_add(self) -> str:
        left = self._parse_mul()
        while self.peek().kind in ("PLUS", "MINUS"):
            op = self.advance().val
            left = f"{left} {op} {self._parse_mul()}"
        return left

    def _parse_mul(self) -> str:
        left = self._parse_unary()
        while self.peek().kind in ("STAR", "SLASH", "PERCENT"):
            op = self.advance().val
            left = f"{left} {op} {self._parse_unary()}"
        return left

    def _parse_unary(self) -> str:
        k = self.peek().kind
        if k in ("MINUS", "NOT") or k in CAP_MODES:
            op = self.advance().val
            return f"{op} {self._parse_unary()}"
        return self._parse_postfix()

    def _parse_postfix(self) -> str:
        val = self._parse_primary()
        while True:
            k = self.peek().kind
            if k == "DOT":
                self.advance()
                fld = self.expect("IDENT").val
                val = f"{val}.{fld}"
            elif k == "TILDE_GT":
                self.advance()
                fld = self.expect("IDENT").val
                val = f"{val} ~> {fld}"
            elif k == "LBRACK":
                grp = self._parse_balanced_group("LBRACK", "RBRACK")
                val = f"{val}{grp}"
            elif k == "AT":
                self.advance()
                st = self.expect("IDENT").val
                val = f"{val}@{st}"
            elif k == "LPAREN":
                val = f"{val}({self._parse_arg_list()})"
            elif k == "QUESTION":
                self.advance()
                val = f"{val}?"
            elif k == "AS":
                self.advance()
                ty = self._parse_type()
                val = f"{val} as {ty}"
            else:
                break
        return val

    def _parse_arg_list(self) -> str:
        self.expect("LPAREN")
        args: List[str] = []
        while self.peek().kind not in ("RPAREN", "EOF"):
            if self.peek().kind == "AT":
                self.advance()
                label = self.expect("IDENT").val
                # k=1 dispatch: if next token is ',' or ')', this is a case-folded @Field pun!
                if self.peek().kind in ("COMMA", "RPAREN"):
                    folded = case_fold_field_to_local(label)
                    self.report.case_folded_puns.append((label, folded))
                    args.append(f"@{label} /* -> {folded} */")
                else:
                    expr = self._parse_expr()
                    args.append(f"@{label} {expr}")
            else:
                args.append(self._parse_expr())
            if self.peek().kind == "COMMA":
                self.advance()
        self.expect("RPAREN")
        return ", ".join(args)

    def _parse_primary(self) -> str:
        t = self.peek()
        k = t.kind
        if k == "HOLE":
            self.advance()
            self.report.holes.append(HoleInfo(
                fn_name=self._fn_name,
                line=t.line,
                col=t.col,
                return_type=self._fn_ret,
                capabilities=list(self._fn_caps),
                locals_in_scope=list(self._fn_locals),
                proven_facts=list(self._fn_facts),
            ))
            return "??"
        if k in ("NUMBER", "STRING", "CHAR", "TRUE", "FALSE"):
            self.advance()
            return t.val
        if k in ("IDENT", "SOME", "NONE", "OK", "ERR", "RESUME"):
            self.advance()
            if self._in_cond and t.val in self._secret_vars:
                raise BckDiagnosticError(
                    "E_SECRET_BRANCH",
                    f"Branching on secret variable {t.val!r} leaks timing",
                    t.line, t.col, "use branchless Select(cond, a, b)", self.filename,
                )
            return t.val
        if k == "LPAREN":
            self.advance()
            inner = self._parse_expr()
            self.expect("RPAREN")
            return f"({inner})"
        raise BckDiagnosticError(
            "E_EXPR",
            f"Unexpected token {t.val!r} in expression",
            t.line, t.col, "provide valid expression", self.filename,
        )


def parse_source(src: str, filename: str = "<mem>") -> ParseReport:
    toks = lex(src, filename)
    return Parser(toks, filename).parse_file()


def main(argv: Optional[List[str]] = None) -> int:
    ap = argparse.ArgumentParser(description="Binchkn & Dekker Precision C-Brace LL(1) Verifier & Outliner")
    ap.add_argument("files", nargs="*", type=Path)
    ap.add_argument("--outline", action="store_true", help="Emit .bcki contract outline")
    ap.add_argument("--hole-json", action="store_true", help="Emit JSON context for ?? synthesis holes")
    ap.add_argument("--agent-diag", action="store_true", help="Emit compact single-line JSONL diagnostics")
    args = ap.parse_args(argv)

    if not args.files:
        root = Path(__file__).resolve().parent.parent / "rosetta"
        args.files = sorted(list(root.glob("*.bck")) + list(root.glob("*.dk")))

    exit_code = 0
    for fp in args.files:
        try:
            rep = parse_source(fp.read_text(encoding="utf-8"), fp.as_posix())
            if args.outline:
                print(f"// === {fp.name} (.bcki outline) ===")
                for ln in rep.outline_lines:
                    print(ln)
            elif args.hole_json:
                for h in rep.holes:
                    print(json.dumps(h.__dict__))
            else:
                pun_note = f" | puns={len(rep.case_folded_puns)}" if rep.case_folded_puns else ""
                print(f"PASS [LL(1) k=1] {fp.name:28s} | tokens={rep.token_count:4d}{pun_note}")
        except BckDiagnosticError as err:
            exit_code = 1
            if args.agent_diag:
                print(err.to_agent_json(), file=sys.stderr)
            else:
                print(f"FAIL {err}", file=sys.stderr)
    return exit_code


if __name__ == "__main__":
    sys.exit(main())
'''

rosetta_files = {
    "rosetta/01_verlet_soa.bck": r'''@profile(systems)
module Physics.Verlet exports [Particle, IntegrateVerlet]

// Logical schema declared once; Columnar[Particle, N] projects fields to 64B-aligned SIMD SoA slabs
schema Particle {
    Px, Py : f32[m]
    Vx, Vy : f32[m / s]
    Ax, Ay : f32[m / (s * s)]
}

// No 'using [...]' clause => statically pure, Stratum-0 zero-GC, fused FMA SIMD loop
@hot
fn IntegrateVerlet`[N : usize](swarm : inout Columnar[Particle, N], dt : in f32[s])`
    require dt > 0.0[s]
{
    let halfDt2 := 0.5 * dt * dt
    for p in swarm {
        p.Px += p.Vx * dt + p.Ax * halfDt2
        p.Py += p.Vy * dt + p.Ay * halfDt2
        p.Vx += p.Ax * dt
        p.Vy += p.Ay * dt
    }
}
''',
    "rosetta/02_ingest_pipeline.bck": r'''@profile(systems)
module Telemetry.Ingest exports [Net, Store, Clock, IngestBatch]

effect Net {
    fn RecvBounded(maxBytes : usize, timeout : i64[ms]) -> Slice[u8] ! NetErr
}

effect Store {
    fn AppendBatch(key : Str, payload : in Slice[u8]) -> u64 ! StoreErr
}

effect Clock {
    @tail
    fn NowMono() -> i64[ms]
}

// Capability-sandboxed concurrent pipeline: value errors '! AppErr', zero function coloring
fn IngestBatch(primaryKey : Str, backupKey : Str, deadline : i64[ms]) -> u64 ! AppErr using [Net, Store, Clock]
    require deadline > 0[ms]
{
    let budget := deadline - Clock.NowMono()
    must budget > 0[ms] else fail Expired

    arena scratch {
        let frame := Net.RecvBounded(@maxBytes 65_536, @timeout budget) ?> ValidateChecksum(@region scratch)
        par {
            branch seqA := Store.AppendBatch(@key primaryKey, @payload in frame)
            branch seqB := Store.AppendBatch(@key backupKey, @payload in frame)
            return seqA? + seqB?
        }
    }
}
''',
    "rosetta/03_escrow_typestate.bck": r'''@profile(app)
module Escrow.Ledger exports [EscrowState, Escrow, EscrowCard, Fund, Release]

state EscrowState { Created | Funded | Released | Refunded }

schema Escrow {
    Id           : u64
    Balance, Fee : i64[AudCents]
    @since(2)
    TaxCode      : u16 := 10
    invariant (Balance >= 0[AudCents]) and (Fee >= 0[AudCents])
}

// 1-line zero-cost structural DTO projection lens
schema EscrowCard := Escrow pick [Id, Balance, Fee]

fn Fund(e : iso Escrow@Created, deposit : i64[AudCents], fee : i64[AudCents]) -> iso Escrow@Funded
    require (deposit > 0[AudCents]) and (fee >= 0[AudCents]) and (fee < deposit)
    ensure result.Balance == deposit - fee
{
    // Case-folded punning: '@Fee' automatically binds local 'fee'
    return e@Funded(@Balance deposit - fee, @Fee)
}

fn Release(e : iso Escrow@Funded) -> Pair[iso Escrow@Released, i64[AudCents]]
    require e.Balance > 0[AudCents]
{
    let payout := e.Balance
    return Pair(e@Released(@Balance 0[AudCents]), payout)
}
''',
    "rosetta/04_wire_parser.bck": r'''@profile(systems)
module Wire.Packet exports [PacketHeader, ParseErr, DecodePacket, VerifyMacCt]

const MagicV1    : u32   := 0x4E4B_4342
const MaxPayload : usize := 16_384

schema PacketHeader {
    Version, Flags : u8
    Seq            : u64
    Body           : Slice[u8]
    invariant Body.Len <= 16_384
}

variant ParseErr {
    Truncated(needed : usize, actual : usize)
    BadMagic(found : u32)
    Oversized(declared : usize)
}

// Total, panic-free binary cursor parser using value errors '! ParseErr' and 'must' fact promotion
fn DecodePacket(buf : in Slice[u8]) -> PacketHeader ! ParseErr {
    must buf.Len >= 16 else fail Truncated(16, buf.Len)
    must buf.U32Le(0) == MagicV1 else fail BadMagic(buf.U32Le(0))

    let version := buf.U8(4)
    let flags   := buf.U8(5)
    let bodyLen := buf.U16Le(6) as usize
    must bodyLen <= MaxPayload else fail Oversized(bodyLen)
    must 16 + bodyLen <= buf.Len else fail Truncated(16 + bodyLen, buf.Len)

    let seq  := buf.U64Le(8)
    let body := buf.Slice(16, bodyLen)
    // Case-folded punning: @Version -> version, @Flags -> flags, @Seq -> seq, @Body -> body
    return PacketHeader(@Version, @Flags, @Seq, @Body)
}

// Constant-time MAC tag check: 'secret' forbids branching/indexing & auto-zeroizes on exit
fn VerifyMacCt(macKey : secret Slice[u8, 32], msg : in Slice[u8], expectedTag : in Slice[u8, 32]) -> bool =>
    CtHmacBlake3Eq(secret macKey, msg, expectedTag)
''',
    "rosetta/05_specs_and_mocks.bck": r'''module Wire.PacketSpecs exports []

import Wire.Packet
import Escrow.Ledger
import Telemetry.Ingest

verify "wire codec round-trip, truncation safety, conservation, and deterministic mock replay" {
    law CodecRoundtrip forall (hdr : PacketHeader) {
        let bytes   := hdr |> EncodePacket
        let decoded := bytes |> DecodePacket
        check decoded == Ok(hdr)
    }

    law PrefixTruncationNeverPanics forall (hdr : PacketHeader, cut : usize) {
        let bytes := hdr |> EncodePacket
        when cut < bytes.Len {
            let res := bytes.Slice(0, cut) |> DecodePacket
            check res.IsErr()
        }
    }

    law EscrowConservation forall (id : u64, dep : i64[AudCents], fee : i64[AudCents]) {
        when (dep > 100[AudCents]) and (fee >= 0[AudCents]) and (fee < dep) {
            let e0 := Escrow.New(@Id)
            let e1 := e0 |> Fund(@deposit dep, @fee)
            let (closed, payout) := e1 |> Release
            check ((payout + closed.Fee) == dep) and (closed.Balance == 0[AudCents])
        }
    }

    handle {
        let committed := IngestBatch(@primaryKey "shard_a", @backupKey "shard_b", @deadline 50[ms])?
        check committed == 2
    } with {
        Clock.NowMono()            => resume(10[ms])
        Net.RecvBounded(maxB, t)   => resume(FixtureValidFrame())
        Store.AppendBatch(k, p)    => resume(1)
    }
}
''',
    "rosetta/06_baremetal_isr.bck": r'''@profile(freestanding)
module Kernel.Runqueue exports [TaskNode, SpliceAfter, UartRxIsr]

schema TaskNode[@G] {
    Id         : u32
    Deadline   : u64[cyc]
    Prev, Next : Option[Link[TaskNode @G]]
}

// Generational Branded Topology: cyclic mutation with trapping '~>' & zero leaks
fn SpliceAfter`[@G](pool : inout topology[TaskNode] @G, anchor : Link[TaskNode @G], node : Link[TaskNode @G])` {
    let oldNext := anchor ~> Next
    node ~> Prev <- Some(anchor)
    node ~> Next <- oldNext
    anchor ~> Next <- Some(node)
}

// Bare-metal ISR: statically verified O(1) stack, zero heap, tail-resumptive MMIO & lock-free SPSC ring
@isr(@vector 36, @maxStack 256)
fn UartRxIsr(regs : inout Mmio[Uart16550], rxRing : inout SpscRing[u8, 256]) using [UnsafeHw] {
    let status := regs.ReadVolatile(@offset 0x14)
    when (status % 2) == 1 => rxRing.TryPush(regs.ReadVolatile(@offset 0x00))
}
''',
    "rosetta/07_scavenge_logs.bck": r'''#!/usr/bin/env bck
// Precision C-Brace — zero-ceremony capability-sandboxed CLI script

@profile(script)

schema EntrySummary := LogRecord pick [Timestamp, ShardId, PayloadBytes]

fn Main(logFile : ReadFile, outDir : WriteDir, @minBytes : usize := 4096) -> usize ! IoErr using [Console] {
    let lines := logFile.Lines() ?> FilterLargerThan(minBytes)
    outDir.WriteAtomic("summary.tsv", lines.ToTsv())?
    Console.Println(lines.CountSummary())
    return lines.Len
}
''',
    "rosetta/08_dekker_physics.dk": r'''@profile(systems)
module Sim.Physics exports [Bodies, StepWave, CompactWorld, PendingImpulse]

@StrictEpoch
region Bodies {
    Px, Py : f32[m]
    Vx, Vy : f32[m / s]
    Mass   : f32[kg]
    invariant Mass > 0.0[kg]
}

@Vectorize
fn StepWave(world : inout Bodies, dt : in f32[s])
    require dt > 0.0[s]
{
    parallel for b in world {
        b.Px += b.Vx * dt
        b.Py += b.Vy * dt
    }
}

fn CompactWorld(world : inout Bodies) -> usize
    ensure result <= world.Len
{
    let liveCount := world.Compact()
    prove liveCount <= world.Capacity
    return liveCount
}

fn PendingImpulse(mass : f32[kg], dv : f32[m / s]) -> f32[N * s]
    require mass > 0.0[kg]
{
    return ??
}
''',
}

test_code = r'''import json
from pathlib import Path
import sys
import unittest

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "prototype"))
import bck_ll1 as ll1


class UnifiedPrecisionCBraceTests(unittest.TestCase):
    def test_all_rosetta_and_dekker_modules_parse_strictly(self):
        files = sorted(list((ROOT / "rosetta").glob("*.bck")) + list((ROOT / "rosetta").glob("*.dk")))
        self.assertEqual(len(files), 8)
        for fp in files:
            rep = ll1.parse_source(fp.read_text(encoding="utf-8"), fp.name)
            self.assertGreater(rep.token_count, 10, fp.name)
            self.assertTrue(rep.outline_lines, fp.name)

    def test_case_folded_field_punning(self):
        src = (ROOT / "rosetta/04_wire_parser.bck").read_text(encoding="utf-8")
        rep = ll1.parse_source(src, "04_wire_parser.bck")
        self.assertEqual(
            rep.case_folded_puns,
            [("Version", "version"), ("Flags", "flags"), ("Seq", "seq"), ("Body", "body")],
        )

    def test_synthesis_hole_context_in_dekker_module(self):
        src = (ROOT / "rosetta/08_dekker_physics.dk").read_text(encoding="utf-8")
        rep = ll1.parse_source(src, "08_dekker_physics.dk")
        self.assertEqual(len(rep.holes), 1)
        h = rep.holes[0]
        self.assertEqual(h.fn_name, "PendingImpulse")
        self.assertIn("require mass > 0.0[kg]", h.proven_facts)

    def test_same_line_and_allman_braces_both_parse(self):
        src = (
            "module Demo exports [A, B]\n"
            "fn A() -> u32 {\n    return 1\n}\n"
            "fn B() -> u32\n{\n    return 2\n}\n"
        )
        rep = ll1.parse_source(src, "braces.bck")
        self.assertEqual(len(rep.outline_lines), 3)

    def test_negative_safety_traps(self):
        traps = [
            ("Bare '=' trap", "module T\nfn F() {\n    let x = 1\n}\n", "E_BARE_EQ"),
            ("Semicolon trap", "module T\nfn F() {\n    let x := 1;\n}\n", "E_SEMICOLON"),
            ("Mixed and/or trap", "module T\nfn F(a : bool, b : bool, c : bool) -> bool {\n    return a and b or c\n}\n", "E_AMBIGUOUS_BOOL"),
            ("Chained comparison trap", "module T\nfn F(x : u32) -> bool {\n    return 0 < x < 10\n}\n", "E_CHAINED_CMP"),
            ("ISR arena allocation trap", "module T\n@isr(@maxStack 128)\nfn H() {\n    arena {\n        let x := 1\n    }\n}\n", "E_ISR_ALLOC"),
            ("ISR par async trap", "module T\n@isr(@maxStack 128)\nfn H() {\n    par {\n        branch a := Work()\n    }\n}\n", "E_ISR_ASYNC"),
            ("Secret timing-branch trap", "module T\nfn CheckKey(k : secret u64) -> bool {\n    must k == 7 else return false\n    return true\n}\n", "E_SECRET_BRANCH"),
            ("Break outside loop trap", "module T\nfn F() {\n    break\n}\n", "E_LOOP_CTRL"),
            ("Legacy [Attr] trap", "module T\n[StrictEpoch]\nregion Bodies {\n    Px : f32\n}\n", "E_LEGACY_ATTR"),
        ]
        for label, src, expected_code in traps:
            with self.subTest(label=label):
                with self.assertRaises(ll1.BckDiagnosticError) as ctx:
                    ll1.parse_source(src, "trap.bck")
                self.assertEqual(ctx.exception.code, expected_code)
                parsed = json.loads(ctx.exception.to_agent_json())
                self.assertEqual(parsed["code"], expected_code)


if __name__ == "__main__":
    unittest.main()
'''

# Write all files into stage
(stage / "prototype").mkdir(parents=True, exist_ok=True)
(stage / "rosetta").mkdir(parents=True, exist_ok=True)
(stage / "tests").mkdir(parents=True, exist_ok=True)

(stage / "prototype/bck_ll1.py").write_text(bck_ll1_code, encoding="utf-8", newline="\n")
for rel, content in rosetta_files.items():
    (stage / rel).write_text(content, encoding="utf-8", newline="\n")
(stage / "tests/test_bck_ll1.py").write_text(test_code, encoding="utf-8", newline="\n")

# Run CLI check + outline + hole-json + full unittest suite
r1 = subprocess.run([sys.executable, "prototype/bck_ll1.py"], cwd=stage, capture_output=True, text=True)
print("=== CLI CHECK ===")
print(r1.stdout)
assert r1.returncode == 0, r1.stderr

r2 = subprocess.run([sys.executable, "-m", "unittest", "discover", "-s", "tests", "-v"], cwd=stage, capture_output=True, text=True)
print("=== UNIT TESTS ===")
print(r2.stderr)
assert r2.returncode == 0, r2.stdout

r3 = subprocess.run([sys.executable, "prototype/bck_ll1.py", "--outline", "rosetta/04_wire_parser.bck", "rosetta/08_dekker_physics.dk"], cwd=stage, capture_output=True, text=True)
print("=== SAMPLE .bcki OUTLINES ===")
print(r3.stdout)
assert r3.returncode == 0, r3.stderr

# Export clean ZIP to current working directory so it is downloadable
out_zip = Path("unified-precision-c-brace-pack.zip")
with zipfile.ZipFile(out_zip, "w", compression=zipfile.ZIP_DEFLATED) as zf:
    for fp in sorted(stage.rglob("*")):
        if fp.is_file():
            zf.write(fp, fp.relative_to(stage).as_posix())

print(f"Exported {out_zip} ({out_zip.stat().st_size:,} bytes)")


Code output
=== CLI CHECK ===
PASS [LL(1) k=1] 01_verlet_soa.bck            | tokens= 169
PASS [LL(1) k=1] 03_escrow_typestate.bck      | tokens= 244 | puns=1
PASS [LL(1) k=1] 05_specs_and_mocks.bck       | tokens= 312 | puns=2
PASS [LL(1) k=1] 06_baremetal_isr.bck         | tokens= 200
PASS [LL(1) k=1] 07_scavenge_logs.bck         | tokens=  94
PASS [LL(1) k=1] 08_dekker_physics.dk         | tokens= 209



Python
import subprocess
import sys
import zipfile
from pathlib import Path

stage = Path("/tmp/unified_pack")
bck_p = stage / "prototype/bck_ll1.py"
src = bck_p.read_text(encoding="utf-8")

# 1. Allow optional NL after `=>` on expression-bodied functions
old_fat = """            if self.peek().kind == "FAT_ARROW":
                self.advance()
                self._parse_expr()
                self.consume_opt_nl()"""
new_fat = """            if self.peek().kind == "FAT_ARROW":
                self.advance()
                self.skip_nls()
                self._parse_expr()
                self.consume_opt_nl()"""
assert old_fat in src
src = src.replace(old_fat, new_fat, 1)

# 2. Add helper _expect_label_name() so `@region`, `@state`, `@in`, etc. work as named arg labels at k=1
old_expect = """    def expect_block_open(self) -> None:"""
new_expect = """    def expect_label_name(self) -> Token:
        \"\"\"Accept IDENT or contextual keyword right after '@' (strictly k=1).\"\"\"
        t = self.peek()
        if t.kind == "IDENT" or t.val in KEYWORDS:
            return self.advance()
        raise BckDiagnosticError(
            "E_PARSE",
            f"Expected label name after '@', found {t.kind} ({t.val!r})",
            t.line, t.col, "provide identifier after '@'", self.filename,
        )

    def expect_block_open(self) -> None:"""
assert old_expect in src
src = src.replace(old_expect, new_expect, 1)

# Use expect_label_name() in _parse_arg_list and _parse_attrs
old_arg_at = """            if self.peek().kind == "AT":
                self.advance()
                label = self.expect("IDENT").val"""
new_arg_at = """            if self.peek().kind == "AT":
                self.advance()
                label = self.expect_label_name().val"""
assert old_arg_at in src
src = src.replace(old_arg_at, new_arg_at, 1)

bck_p.write_text(src, encoding="utf-8", newline="\n")

# Re-run CLI check, unit tests, and sample outlines
r1 = subprocess.run([sys.executable, "prototype/bck_ll1.py"], cwd=stage, capture_output=True, text=True)
print("=== CLI CHECK ===")
print(r1.stdout)
assert r1.returncode == 0, r1.stderr

r2 = subprocess.run([sys.executable, "-m", "unittest", "discover", "-s", "tests", "-v"], cwd=stage, capture_output=True, text=True)
print("=== UNIT TESTS ===")
print(r2.stderr)
assert r2.returncode == 0, r2.stdout

r3 = subprocess.run([sys.executable, "prototype/bck_ll1.py", "--outline", "rosetta/04_wire_parser.bck", "rosetta/08_dekker_physics.dk"], cwd=stage, capture_output=True, text=True)
print("=== SAMPLE .bcki OUTLINES ===")
print(r3.stdout)
assert r3.returncode == 0, r3.stderr

r4 = subprocess.run([sys.executable, "prototype/bck_ll1.py", "--hole-json", "rosetta/08_dekker_physics.dk"], cwd=stage, capture_output=True, text=True)
print("=== SAMPLE --hole-json ===")
print(r4.stdout)
assert r4.returncode == 0, r4.stderr

# Export clean ZIP to current working directory
out_zip = Path("unified-precision-c-brace-pack.zip")
with zipfile.ZipFile(out_zip, "w", compression=zipfile.ZIP_DEFLATED) as zf:
    for fp in sorted(stage.rglob("*")):
        if fp.is_file():
            zf.write(fp, fp.relative_to(stage).as_posix())

print(f"Exported {out_zip} ({out_zip.stat().st_size:,} bytes)")


Code output
=== CLI CHECK ===
PASS [LL(1) k=1] 01_verlet_soa.bck            | tokens= 169
PASS [LL(1) k=1] 02_ingest_pipeline.bck       | tokens= 234
PASS [LL(1) k=1] 03_escrow_typestate.bck      | tokens= 244 | puns=1
PASS [LL(1) k=1] 04_wire_parser.bck           | tokens= 300 | puns=4
PASS [LL(1) k=1] 05_specs_and_mocks.bck       | tokens= 312 | puns=2
PASS [LL(1) k=1] 06_baremetal_isr.bck         | tokens= 200
PASS [LL(1) k=1] 07_scavenge_logs.bck         | tokens=  94
PASS [LL(1) k=1] 08_dekker_physics.dk         | tokens= 209

=== UNIT TESTS ===
test_all_rosetta_and_dekker_modules_parse_strictly (test_bck_ll1.UnifiedPrecisionCBraceTests) ... ok
test_case_folded_field_punning (test_bck_ll1.UnifiedPrecisionCBraceTests) ... ok
test_negative_safety_traps (test_bck_ll1.UnifiedPrecisionCBraceTests) ... ok
test_same_line_and_allman_braces_both_parse (test_bck_ll1.UnifiedPrecisionCBraceTests) ... ok
test_synthesis_hole_context_in_dekker_module (test_bck_ll1.UnifiedPrecisionCBraceTests) ... ok

----------------------------------------------------------------------
Ran 5 tests in 0.018s

OK

=== SAMPLE .bcki OUTLINES ===
// === 04_wire_parser.bck (.bcki outline) ===
@profile(systems)
module Wire.Packet exports [PacketHeader, ParseErr, DecodePacket, VerifyMacCt]
const MagicV1 : u32
const MaxPayload : usize
schema PacketHeader { Version, Flags : u8; Seq : u64; Body : Slice[u8] }
variant ParseErr { Truncated(needed : usize , actual : usize) | BadMagic(found : u32) | Oversized(declared : usize) }
fn DecodePacket(buf : in Slice[u8]) -> PacketHeader ! ParseErr
fn VerifyMacCt(macKey : secret Slice[u8 , 32], msg : in Slice[u8], expectedTag : in Slice[u8 , 32]) -> bool
// === 08_dekker_physics.dk (.bcki outline) ===
@profile(systems)
module Sim.Physics exports [Bodies, StepWave, CompactWorld, PendingImpulse]
@StrictEpoch region Bodies { Px, Py : f32[m]; Vx, Vy : f32[m / s]; Mass : f32[kg] }
@Vectorize fn StepWave(world : inout Bodies, dt : in f32[s]) | require dt > 0.0[s]
fn CompactWorld(world : inout Bodies) -> usize | ensure result <= world.Len
fn PendingImpulse(mass : f32[kg], dv : f32[m / s]) -> f32[N * s] | require mass > 0.0[kg]

=== SAMPLE --hole-json ===
{"fn_name": "PendingImpulse", "line": 33, "col": 12, "return_type": "f32[N * s]", "capabilities": [], "locals_in_scope": ["mass:f32[kg]", "dv:f32[m / s]"], "proven_facts": ["require mass > 0.0[kg]"]}

Exported unified-precision-c-brace-pack.zip (31,412 bytes)



Both tracks are ready: the updated, tested Precision C-Brace (
𝑘
=
1
k=1 LL(1)) prototype and all 8 migrated reference modules are packaged below, followed by the exact Dekker Syntax-Epoch PR Blueprint so dekker0 and dekker1 flip cleanly without breaking the 3-stage fixpoint.

1. Updated Binchkn Prototype & Unified Rosetta Pack (Verified Live)

Download and drop straight into SamKeightley/Binchkn:

unified-precision-c-brace-pack
ZIP
Download
What Changed & Passed Verification

prototype/bck_ll1.py — Upgraded to the unified Precision C-Brace charter:

Same-line { default + optional newline before { (so multi-line require/ensure clauses drop { cleanly at 
𝑘
=
1
k=1).

First-letter ASCII case-folded @Field punning (PacketHeader(@Version, @Flags, @Seq, @Body) resolves automatically to version, flags, seq, body at 
𝑘
=
1
k=1).

Unified @Attr annotations & Dekker constructs: parses @StrictEpoch, @Vectorize, region, parallel for, and prove alongside @profile, @isr, schema, topology, and ?? synthesis holes.

Contextual labels after @: accepts keywords such as @region cleanly after @ without breaking 
𝑘
=
1
k=1 dispatch, and handles multi-line expression-bodied functions (=> \n expr).

9 static safety traps enforced (with --agent-diag JSONL output): E_BARE_EQ, E_SEMICOLON, E_AMBIGUOUS_BOOL, E_CHAINED_CMP, E_ISR_ALLOC, E_ISR_ASYNC, E_SECRET_BRANCH, E_LOOP_CTRL, and E_LEGACY_ATTR (rejecting legacy [Attr]).

All 8 Reference Modules Migrated & Passing (rosetta/01..07_*.bck + rosetta/08_dekker_physics.dk):

Migrated every Rosetta module to PascalCase APIs/fields/functions, camelCase locals/params, in/inout second-class borrows, Option[T] (replacing T?), same-line {, and case-folded @Field punning.

Added rosetta/08_dekker_physics.dk proving native Dekker region / @StrictEpoch / @Vectorize / parallel for / prove / ?? code parses cleanly through the exact same 
𝑘
=
1
k=1 grammar and emits both .bcki outlines and --hole-json synthesis contexts.

tests/test_bck_ll1.py — All 5 test suites (8 modules + punning + --hole-json + brace modes + 9 negative traps) pass in 0.018s.

2. Dekker Syntax-Epoch PR Blueprint (SamKeightley/dekker)

Because dekker0 (Rust Stage-0) and dekker1 (self-hosting .dk) must preserve the 3-stage sha256(dekker2.c) == sha256(dekker3.c) fixpoint with zero dual-compiler drift, land the syntax flip as one atomic Syntax-Epoch PR (feat/syntax-epoch-precision-c-brace) once active Phase 0–2 CI waves are green on main:

Step

	

Exact Repo Targets

	

Changes Required




1. Lexer & Hard Gates

	

compiler/crates/dekker-front/src/lexer.rs

	

Add :=, <-, |>, ?>, ~>, ??, and, or, not, in, inout, must, when; suppress NL inside (...) and [...]; promote stray ; (DK-E101) and bare = (DK-E102) to targeted diagnostic errors with --fix suggestions.




2. 
𝑘
=
1
k=1 Parser & Unified Tokens

	

compiler/crates/dekker-front/src/parser.rs

	

Switch [Attr] 
→
→ @Attr, <T> 
→
→ [T] (Id[R], Span[T], Option[T]), prefix T x 
→
→ postfix x : T, fn Name(...) -> Ret, &&/|| 
→
→ and/or (with E_AMBIGUOUS_BOOL), non-associative comparisons (E_CHAINED_CMP), and @Field case-folded punning.




3. Canonical Formatter & Auto-Healer

	

compiler/crates/dekker-dir/src/fmt.rs

	

Emit same-line { by default (dropping { to a new line only after multi-line require/ensure), strip ;, format :=/<-, and verify fmt(fmt(s)) == fmt(s) in compiler/fuzz/.




4. Mechanical Repo Migration

	

dekker1/src/*.dk, std/**/*.dk, showcase/**/*.dk, examples/*.dk, tests/conformance/

	

Run a one-shot AST-preserving migrator from dekker0 (old parser 
→
→ new fmt.rs printer) across all .dk files, plus update tools/supply_chain/dekker_supply_chain.py capability regex from \[Capability\(...\)\] to @Capability\(...\) / using \[...\].




5. Stage-1 Mirror & Agent Sync

	

dekker1/src/lex.dk, dekker1/src/parse.dk, AGENTS.dekker.md

	

Mirror Steps 1–2 in dekker1, run dekker0 spec --agent --write to regenerate AGENTS.dekker.md under the 2,500-token CI budget, and verify sha256(dekker2.c) == sha256(dekker3.c) plus full scripts/conformance.py parity.

Exit Gate for the Syntax-Epoch PR
1.

cargo test --workspace and python scripts/conformance.py green across Linux, Windows, and macOS.

2.

dekker1 self-compiles cleanly to bit-exact dekker2.c == dekker3.c under Precision C-Brace syntax.

3.

dekker0 spec --agent --check passes with zero drift and < 2,500 tokens.

Would you like me to write the one-shot v0.1 
→
→ Precision C-Brace .dk migration script (scripts/migrate_precision_cbrace.py) next so Step 4 of the Dekker PR is automated, or extend bck_ll1.py with the bck fmt --heal formatter/healer first?
