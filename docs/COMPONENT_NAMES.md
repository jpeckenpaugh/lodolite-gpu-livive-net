# Lodolite GPU component names

Lodolite GPU is a software GPU running inside the browser tab that also shows its
control panel. From the deployment view, the whole tab is the frontend. From a
call-stack view, the Wasm GPU is the backend to its JavaScript caller. The same
artifact is both; the words are perspective-dependent. The device itself does not
move.

These are **documentation identifiers**, not runtime APIs. Use them in issues,
statements of work and handoffs so “frontend”, “backend”, “UI” and “renderer”
resolve to the same thing.

```text
operator
  ↓
lodolite.gpu.panel        DOM, views, controls, preview presentation
  ↓
lodolite.gpu.host         boot, ABI checks, orchestration, host timing, comparison
  ↕
lodolite.gpu.harness/1    manifest: capabilities, build facts, test/sequence pins
  ↕
lodolite.gpu.device       Wasm GPU: committed wasm + web/wasm + poc/gles
  ↕
fixtures / goldens        expected frames and hashes
```

## Components

| Component identifier | Short name | What the name denotes |
|---|---|---|
| `lodolite.gpu.panel` | Control panel | The interface the operator sees and touches. It presents Device, Tests, Quickstart and About, accepts workload/model selections, and displays frames, verification results and instruments. Start in `index.html`, `web/panel.css`, and the UI sections of `web/panel.js`. |
| `lodolite.gpu.host` | JavaScript host | The in-browser hypervisor. It reads `web/manifest.json`, instantiates the Wasm module, checks its ABI and exports, invokes workloads, compares output with the pinned fixtures, and owns host wall-clock timing. Start in `web/panel.js`. |
| `lodolite.gpu.device` | Wasm GPU | The running instance of the software GPU, delivered as `web/lodolite_gpu_web.wasm`. It renders the workload and exposes frames, hashes and statistics through its ABI. It is built from `web/wasm/src/lib.rs` and the `poc/gles` renderer. |

`lodolite.gpu.harness/1` is a **boundary, not a component**: it is the manifest
contract in `web/manifest.json` — schema, capabilities, build facts, test
definitions and expected sequence pins. The host reads it; the device does not
depend on it at runtime.

The table lists where to start reading, not exclusive file ownership.
`web/panel.js` deliberately contains both panel and host responsibilities; the
responsibility, not the file path, identifies the component.

## Follow one Checkers run

The operator taps **Run Checkers parity** on the **control panel**. The
**JavaScript host** calls `gpu_run_checkers` for each of three board states. The
**Wasm GPU** renders each frame. The **JavaScript host** compares the full-frame
hashes against the pins in the **manifest contract**. The **control panel** shows
the board preview and the verdict.

That gives four distinct readings of “change the Checkers result”:

| The request means… | The change belongs to… |
|---|---|
| Move/format the PASS badge beside the preview | `lodolite.gpu.panel` |
| Change comparison, playback or host timing | `lodolite.gpu.host` |
| Change the expected hash/test pin | `lodolite.gpu.harness/1` |
| Change which pixels the draw produces | `lodolite.gpu.device` |

Two of those changes can touch the same JavaScript file. The responsibility
identifies the component even there.

## Wording for a handoff

> On the Lodolite GPU control panel (`lodolite.gpu.panel`), show the Checkers
> verification result beside the board preview on the Tests screen.

Use the identifier on first mention and the short name thereafter. **Device
screen** names a view in the control panel. **Wasm GPU** names the device that
view reports on. When “frontend” or “backend” appears in a request, resolve it
to the intended component or components — and say “backend in the call-stack
sense”, not a remote service — before carrying it into the scope of work.

## Where to read next

- [Control panel markup](../index.html)
- [Panel and host source](../web/panel.js)
- [Wasm GPU ABI and registry](../web/wasm/src/lib.rs)
- [Manifest contract](../web/manifest.json)
- [Web build notes](../web/README.md)
- [Documentation index](README.md)
- [Quickstart and verification walkthrough](../web/quickstart.pdf)
