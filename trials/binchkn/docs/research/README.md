# Research notes

These files record conversation analysis and a language-feature thought
experiment. They are **not** the freeze 0.1 contract.

## Authority

1. [`../../SPEC.md`](../../SPEC.md), [`../../spec/`](../../spec/), and
   [`../../grammar/binchkn.ebnf`](../../grammar/binchkn.ebnf) remain
   normative for freeze 0.1.
2. [`../00-FREEZE-RECONCILIATION.md`](../00-FREEZE-RECONCILIATION.md)
   remains the map between freeze 0.1 and the v2.2 monographs.
3. The notes in this folder do **not** change freeze 0.1. They do not
   graduate a feature, alter the grammar, or freeze either laboratory.
4. Binchkn freeze 0.1 is treated here as a written snapshot. The user
   asked that neither Binchkn nor Dekker be treated as frozen until each
   language is defined enough to lock.

## Contents

| File | Role |
| --- | --- |
| [`01-CONVERSATION-RECORD.md`](./01-CONVERSATION-RECORD.md) | What was discussed, and the stance decisions |
| [`02-DEKKER-AND-BINCHKN-IDEA-TRANSFER.md`](./02-DEKKER-AND-BINCHKN-IDEA-TRANSFER.md) | Idea transfer both ways, under quarantine |
| [`03-MEMORY-MODELS.md`](./03-MEMORY-MODELS.md) | Memory comparison; neither lab globally superior |
| [`04-THEORY-SYNTHESIS.md`](./04-THEORY-SYNTHESIS.md) | Best-of-both merge, limits, syntax verdict, ideal sketch |
| [`05-LANGUAGE-FEATURE-CENSUS.md`](./05-LANGUAGE-FEATURE-CENSUS.md) | 200-language thought experiment, methods, counts |
| [`06-GAP-ANALYSIS.md`](./06-GAP-ANALYSIS.md) | Gaps in Binchkn, Dekker, the combined sketch, and the field |
| [`07-IDEA-SEEDS.md`](./07-IDEA-SEEDS.md) | Data-backed design prompts from the denser census |
| [`08-GOALS-AND-MOUNTAINS.md`](./08-GOALS-AND-MOUNTAINS.md) | Numeric and supremacy ambitions kept as goals, with the climb for each |

## Data and scripts

Reproducible lists and the evidence table live in [`data/`](./data/).
Stdlib scripts:

- [`build_lists.py`](./build_lists.py) — TIOBE December 2026 plus PLDB newest-100
- [`build_census.py`](./build_census.py) — evidence-labelled feature table
- [`tally_census.py`](./tally_census.py) — counts; unknown values stay out of percentages
- [`idea_stats.py`](./idea_stats.py) — cluster and co-occurrence counts for idea seeds
- [`coverage_report.py`](./coverage_report.py) — coverage by unique set, TIOBE, and newest
- [`write_sources.py`](./write_sources.py) — sidecar source table

Dekker was read at `D:\-dev\dekker` as a research source. Nothing in this
folder imports Dekker code or couples the laboratories.

## Date

Notes written 2026-12-27. Goal ledger added 2026-12-28.
