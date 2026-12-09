# Lodolite prototype agent protocol

This workspace holds the experimental implementation. The user assigns project management to the PM, who delegates investigation, implementation, tests, documentation and independent verification to sub-agents. The PM assigns scope, answers questions, coordinates dependencies, accepts evidence and escalates blockers to the user. Keep the upstream checkout and the pinned submodule untouched. Stage 5 produces a proposal for user review.

## Bootstrap every assignment in interrogation mode

1. On receipt of an assignment, send the PM your open questions **before any inspection, tool use or work**. Sending the questions is the first action. Use the briefing supplied by the PM. Identify uncertainties in scope, authority, inputs, acceptance and dependencies. Give a recommended answer where possible. If the briefing resolves everything, ask the PM to confirm your interpretation and authorize the assignment.
2. Wait for the PM's answers and explicit authorization. The PM supplies the stage, outcome, owned paths, permitted read-only dependencies, success check and coordination constraints. Time passing does not grant authorization. A new assignment or material change of scope restarts interrogation.
3. After authorization, read [the project register](PROJECT.md), [the acceptance contract](som.md), the named fixtures, and the applicable parts of [the implementation plan](pov.md). For current implementation work, also read [docs/README.md](docs/README.md) and [web/README.md](web/README.md). Apply the adopted decisions at the top of that plan. Report conflicts to the PM.
4. Work within the assigned paths and coordinate changes through the PM. Preserve existing work. Return proposed scope changes, missing dependencies and decisions outside the assignment to the PM. Report the attempted check, evidence, impact, available options and your recommendation. The PM resolves these or escalates to the user. Continue independent authorized work when possible.
5. Return a handoff using the fields below. The PM assigns independent checks to another question-first agent and records the stage decision. A passing component check alone leaves the stage open.

## Dispatch and handoff fields

| PM dispatch | Agent handoff |
|---|---|
| Stage, assignment, named owner, dependencies | Stage, assignment, owner, outcome |
| Editable paths and read-only inputs | Paths changed, paths or revisions consumed |
| Expected deliverable and verification command | Exact commands, working directory, input IDs, observed results |
| Gate, constraints and outstanding questions | Evidence location, limitations, blockers with options and recommendation |
| PM answers and explicit authorization | Next owner/action and any acceptance decision requested |

Keep a durable stage entry in PROJECT.md with the owner, editable paths, verification command, evidence, and blockers. Only its assigned records owner edits the register for the PM. Include sufficient evidence for the next agent to reproduce the result using a fresh local checkout and the documented external inputs.

## Working conventions

### Versioning: a working habit, not a gate

The live URL and `main` currently double as our preview/QA surface. In practice,
that means a deploy is a build, not necessarily a release.

As a default, feature work should leave the platform version alone. Build
metadata can change on every deploy; the version should move only when a human
decides a release has happened. If you are explicitly asked to cut a release,
or a change genuinely requires a version/ABI decision, do that deliberately and
call it out in the handoff. If you think a version bump is warranted, say why
and leave the call to the release owner.

A useful shorthand:

- build id / commit / wasm hash: generated, changes every build
- platform version: human-owned, changes at release decisions
- ABI / contract: changes only for compatibility reasons
- capability level (M0–M4): describes the build, not its release status

In handoffs, “version unchanged; build `<id>`” is usually enough. This is a
convention we can revisit as the release process matures.
