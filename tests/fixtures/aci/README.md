# ACI fixtures

A live attestation report from `https://api.redpill.ai` (the RedPill / Phala private AI gateway,
release `gateway-stable-2026-12-02-2`) and Intel's TDX collateral for its quote, captured with
`CEDAR_CAPTURE_ACI=1 cargo test --lib aci::verify::tests::capture_fixture -- --nocapture`.

- `report.json`: the report exactly as served for the nonce in `capture.json`.
- `collateral.json`: Intel's collateral (PCK chain, CRLs, TCB info, QE identity) from
  `api.trustedservices.intel.com`, fetched at `captured_at`.
- `capture.json`: the origin, the nonce cedar sent, and the capture time.

`src/aci/verify.rs` verifies the report offline at `captured_at`, so the test is deterministic,
and checks that each tampered variant is refused. Intel's collateral expires after about a month;
the test verifies at the capture time, so it keeps passing.
