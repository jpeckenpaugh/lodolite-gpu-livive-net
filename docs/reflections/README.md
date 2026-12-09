# Reflections

**Status: non-canonical, lossy context notes.** This folder is not a stage
register, an audit, or acceptance evidence. It exists to preserve the method and
failure modes that the commits, tests and manifests cannot teach.

If a reflection conflicts with a pushed commit, a test, a golden frame, a
manifest pin, or [`../PROJECT.md`](../PROJECT.md), believe those instead.

## How to read

Read the canonical docs first:

1. [`../README.md`](../README.md) — documentation index and current state.
2. [`../PROJECT.md`](../PROJECT.md) — stage register and evidence.
3. [`../WEB_PANEL.md`](../WEB_PANEL.md) · [`../MODEL_SPIN.md`](../MODEL_SPIN.md)
   — the current implementation.
4. [`../../web/README.md`](../../web/README.md) — build/ABI/golden/PDF details.
5. [`../COMPONENT_NAMES.md`](../COMPONENT_NAMES.md) — panel/host/device/manifest
   vocabulary.

Then read a reflection for **why** the work took the shape it did, what went
wrong, and what the next PM should avoid. Do not use it to establish that
something works.

## Entries

| Date | Account | Written from | Focus |
|---|---|---|---|
| 2026-12-09 | [`2026-12-09-lodolite-gpu-profile-panel-model-spin.md`](2026-12-09-lodolite-gpu-profile-panel-model-spin.md) | Primary/PM context after the GLES profile, web panel, four model spins, transparent alpha and docs pass | Method, coordination failures, versioning, golden masters, asset ablation, docs/PDF cadence |

## Rules for adding an entry

- One account per **context boundary or material initiative**, not per task.
- Date the file and keep older accounts immutable; correct them in a new entry.
- Stay under roughly 250 lines. Link artifacts; do not restate counts or hashes
  that already live in `PROJECT.md`, manifests or reports.
- State provenance (model, harness, operator, workspace, branch).
- Include **what became ground**, **what remained air**, **what I got wrong**,
  and **what the next PM should do**.
- Keep the trust order explicit. Narrative is last.
- Add the entry to the table above.
- Do not add this folder to the canonical “Read first” table in
  [`../README.md`](../README.md). A separate “Narrative” pointer is enough.

## Trust order

1. pushed commits and tags;
2. tests, eval output, golden frames and manifests;
3. `PROJECT.md`, `docs/README.md`, `web/README.md`;
4. component names and interface docs;
5. research notes and this reflection chain;
6. the model narrative last.

The chat disappears. The repository does not. The reflection is useful only if
it sends the next reader back to the artifacts that can still be checked.
