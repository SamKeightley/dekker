# Flagship Showcase #1: Verified Financial Order-Matching Engine (`P8.5a` / `R096`)

A deterministic, zero-`malloc`, multi-module limit order book and settlement engine demonstrating Dekker's core pillars working together:

- **`[Static, Tmr]` Settlement Ledger (`TraderAccounts[256]`):** Triple-Modular-Redundant majority-voted cash and share balances.
- **SoA Limit Order Book (`RestingOrders[1_024]` & `TradeTape[1_024]`):** Price-time priority matching with explicit `T ! MatchErr` error propagation and price-improvement escrow refunds.
- **Fused Relational Queries:** `BestBidPrice` and `BestAskPrice` use zero-allocation `query(orders) |> where(...) |> max/min(...)`.
- **Kahn Lock-Free Telemetry Pipeline:** `EpochTelemetry` runs `UpdateVolumeTelemetry` (writes `TradeVolume`) and `UpdateRiskTelemetry` (writes `RiskScore`) concurrently in Wave 0 with zero locks.
- **Zero Ambient Authority:** `[ModulePolicy]` forbids `Net`, `Fs`, and `Ffi` while enforcing `Deterministic = true` and `NoDynamicGrowth = true`.

## Build, Verify & Run
```sh
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- fmt --check showcase/order_matching/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- prove showcase/order_matching/dekker.toml
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- run showcase/order_matching/dekker.toml
```

## Export as a Verified C / Rust / C++ / C# Library
```sh
cargo run --manifest-path compiler/Cargo.toml --bin dekker0 -- build showcase/order_matching/dekker.toml \
  --emit=c-lib -o build/orderbook.c --header build/orderbook.h --proofs build/orderbook.proofs.json
python3 tools/bindgen/dekker_bindgen.py --header build/orderbook.h --proofs build/orderbook.proofs.json \
  --lib orderbook --lang rust -o build/orderbook.rs
```
