# 11: model catalog and download

First part of M2. Ownership: new crate `crates/ldict-models/`, its entry in the workspace. No protocol message, no change to daemon and CLI: the connection is a later spec.

## To do

- Embedded catalog of the four models of `PLAN.md`: id, name, URL with pinned commit, size, SHA-256, license, languages, minimum backend. Values verified at the source; starting point `spikes/runtime/scripts/fetch-data.sh`.
- Local store in a directory given by the caller: listing with status (absent, partial, present), path of a model, removal.
- Blocking download with progress via callback and cancellation: `.part` file, resume with `Range`, handling of 416 and of servers that ignore `Range`, disk space checked first, hash over the whole file, atomic rename. A single writer per id, also across processes; lock released if the process dies.
- Base URL replaceable only from code, for tests. HTTPS only in production, redirects to HTTP rejected, connection and stall timeouts.
- No async; small and widespread HTTP client, with TLS that works on macOS and Windows without installations.

## Tests

- Scripted local HTTP server. Property of `TEST-PLAN.md`: for every interruption and resume point, either the final file has the right hash or it does not exist.
- `concurrent_pull_same_id_single_writer`, `hash_mismatch_leaves_no_final_file`, connection closed halfway, 416, disk full (simulated), cancellation, `.part` longer than the file, server that changes content between one resume and the next.
- Real test on demand, skipped by default: download a model from the catalog.

## Done when

Checks of `specs/README.md` green on Windows, on-demand CI green on the three systems, the four URLs verified with size and hash declared by the source.
