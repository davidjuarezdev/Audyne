# 0003. Qobuz is the first service

- Status: Accepted (decided by David, 2026-11-11; backfilled 2026-12-07)
- Date: 2026-11-11
- Requirements: R-10 to R-23, R-30
- Related: [Architecture plan](https://claude.ai/artifact/3iHkWZ5RVhgoePEcJzjmCF), "Goals and constraints"

## Context

Phase 1 builds the CLI MVP against one service only, so the core, the plugin contract,
tagging and the download database are proven on a single real service before more are
added. The first draft of the plan left the choice between Tidal and Qobuz open. David
chose Qobuz, where he holds a Studio account.

Qobuz was also the riskiest candidate at the time: its web player had moved to encrypted,
segmented "qbz-1" streams, and one client reported the old `track/getFileUrl` endpoint
returning HTTP 410 from late August 2026, while another used it successfully in October.

## Options considered

1. **Qobuz first.** David's choice and account; hi-res FLAC up to 24/192. Riskier
   because of the stream change, which the Phase 0 probe was designed to settle.
2. **Tidal first.** The fork already had a recent Tidal implementation (DASH manifests),
   and DASH is a well-known format.

## Decision

We will build Qobuz as the first and only service of Phase 1. Other services wait until
Gate B passes.

## Consequences

- Phase 0 started with a probe of both Qobuz stream routes (PR #2), which settled the risk:
  see [0004](0004-qobuz-legacy-first-qbz1-fallback.md).
- Phase 1 is sized at two to three weeks because the encrypted qbz-1 path may be required.
- The plugin contract must already cover encrypted, segmented downloads, which also suits
  Tidal (DASH) and Deezer (Blowfish) later.
- Best Rust reference: qobine's `qobuz-client` crate (GPL-3.0). Porting from it makes
  Audyne GPL-3.0, which is fine for a personal tool.
