# Operator UX pass evidence · 2026-12-09

Review evidence for the Tests/Device/Quickstart/About UX pass. Not a CI gate and
not acceptance by itself; see `PROJECT.md` for the register entry.

- **Implementation:** commits `d9e9049`, `284e3b2`, `632a0b7` on `main`.
- **Viewports:** `390×844` (phone), `834×1194` (portrait iPad), `1194×834`
  (landscape iPad). Chrome 158 headless via CDP `Emulation.setDeviceMetricsOverride`.
- **Driver:** the run used a temporary Node/CDP harness. It now lives in the
  repo as [`tools/ux-verify/`](../../tools/ux-verify/) and is runnable without
  path edits: `sh tools/ux-verify/run.sh`. The extended harness reports 149
  assertions and prints `PASS: 149 passed, 0 failed`.
- **Results:** `results.json` is the raw assertion output from the original run;
  the run reported `ALL CHECKS PASSED`. The PM independently re-ran the same
  harness and the committed smoke gate (`node web/wasm/smoke.mjs`, 5,785
  assertions) before accepting the pass.
- **On-demand follow-up:** `62006e9`, `d0101b1`, `d5e6ae0`, `8d8751f` moved the
  Quickstart "Reading a result" rows behind an `(i)` dialog and put Test facts,
  counters and provenance inside the evidence disclosure. The PM re-ran the
  extended harness (149 assertions) over that work. The `quickstart-*-phone` and
  `tests-{closed,open}-phone` screenshots in this folder are the follow-up
  states; `tools/ux-verify/drive.mjs` is the extended harness.
- **Deliberately not covered:** a real hash mismatch against tampered goldens
  (fixtures are protected) and the 390 px Quickstart guide captures, which were
  frozen for this pass. The committed guide is visually older than the new
  layout; regenerate it once through `web/quickstart.sh`.
