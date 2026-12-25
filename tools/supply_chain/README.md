# Dekker Supply-Chain & Verified Registry Tooling (`P6.5a`, `P8.3c`)

Zero-dependency Python 3 tooling enforcing Dekker's supply-chain security guarantees (`#63`, `#72`):

1. **Deterministic `dekker.lock` (`lock`):** Walks `dekker.toml` and all local dependencies, hashes normalized manifests + `.dk` modules (SHA-256), rejects build scripts (`DK-E712`), enforces transitive capability ceilings (`DK-E702`) and required policies (`DK-E704`), and supports `--check` for CI drift detection.
2. **SLSA v1.0 / in-toto v1 Provenance Attestations (`attest`):** Combines `dekker.proofs.json`, the deterministic lock graph, and the compiled binary/object artifact digest into a standard `https://in-toto.io/Statement/v1` + `https://slsa.dev/provenance/v1` attestation JSON bundle.
3. **Capability-Verified Registry Indexer (`registry-index`):** Audits a directory of Dekker packages and outputs a deterministic `dekker.registry/1.0` index partitioning verified packages from rejected packages.

## Quickstart
```sh
# 1. Generate or verify deterministic dekker.lock
python3 tools/supply_chain/dekker_supply_chain.py lock std/math_dekker/verify/dekker.toml -o std/math_dekker/verify/dekker.lock
python3 tools/supply_chain/dekker_supply_chain.py lock std/math_dekker/verify/dekker.toml --check

# 2. Emit SLSA v1.0 / in-toto v1 provenance from dekker.proofs.json
python3 tools/supply_chain/dekker_supply_chain.py attest \
  --manifest showcase/order_matching/dekker.toml \
  --proofs build/orderbook.proofs.json \
  --artifact build/orderbook.o \
  -o build/orderbook.intoto.json

# 3. Build a verified package registry index
python3 tools/supply_chain/dekker_supply_chain.py registry-index std/ -o registry-index.json

# 4. Run unit tests
python3 -m unittest discover -s tools/supply_chain -p 'test_*.py' -v
```
