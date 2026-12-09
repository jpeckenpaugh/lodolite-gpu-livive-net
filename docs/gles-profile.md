# Lodolite GLES profile — M0 to M4

Status: **M0–M4 accepted by the PM after independent review and merged to
`main`.** This document is the PM dispatch contract for the
OpenGL ES capability initiative. It is
intentionally a *capability profile*, not an ES 3.2 conformance claim. "3.2.6" is
a revision of the 3.2 specification; the feature set was frozen in 2015. We adopt
the workload-driven subset below. The row-by-row ES 3.2 core gap analysis at
commit `d599520` is in [gles-es32-matrix.md](gles-es32-matrix.md).

## Objective

Add a deterministic, snapshot-restorable OpenGL ES-style pipeline to Lodolite
that can run the existing 2D workloads at parity, then extend it with compute and
debug capability only where a named workload needs them.

## Non-goals

- No conformance test suite, no `GLES 3.2` profile string.
- No geometry shaders, no tessellation, no ASTC/ETC2, no cube-map arrays,
  no multiview, no transform feedback, no occlusion queries.
- No desktop GL, Vulkan, or WebGPU API surface.
- Indexed draws (element buffers) and non-triangle primitive modes (points,
  lines, strips/fans) are deferred; M0 assembles `Mode::Triangles` only.
- No changes to `poc/quant`, `poc/raster`, `poc/wasm`, `tools/`, `fixtures/`,
  the pinned submodules, or the accepted `PROJECT.md` records.

## Capability tiers

| Tier | Content | Browser path |
|---|---|---|
| M0 | ES 3.0-style 2D pipeline: VAO/VBO, instancing + divisor, 2D/array textures, sRGB, FBO + MRT, blend, stencil, scissor, snapshot. MRT limit: every attachment receives the same shaded colour; per-attachment outputs are deferred | WebGL2-equivalent |
| M1 | Measurement and admission: draw/cycle/byte counters, Checkers parity, fair render/readback timing | WebGL2-equivalent |
| M1b | Second named workload: 2D UI composite exercising FBO, texture arrays, sRGB, blend and stencil; cached-vs-redraw measurement | WebGL2-equivalent |
| M2 | ES 3.1 compute: two built-in workloads (`Convolve3x3`, `Normalize`), workgroups, SSBO read/write, image store, and a defined no-op public `barrier` | Native / WebGPU track |
| M3 | ES 3.2 debug output: synchronous messages, groups, labels, cumulative error flag; snapshot-stable | WebGL2-equivalent subset |
| M4 | Restricted GLSL ES 3.00 front end: lexer/parser/typechecker/IR, `create_program_from_source`, deterministic diagnostics; built-ins unchanged | WebGL2-equivalent subset |

## Crate layout and ownership

```
poc/gles/                 new crate, `lodolite-gles`, zero external deps
  Cargo.toml
  src/lib.rs              Context, handles, public API, snapshot
  src/object.rs           buffer, texture, VAO, framebuffer objects
  src/program.rs          stage programs / small IR / built-ins
  src/pipeline.rs         vertex fetch, primitive assembly, draw
  src/raster.rs           triangle raster, depth/stencil/blend/scissor
  src/texture.rs          sampling, sRGB, array layers, filtering
  src/framebuffer.rs      attachments, clear, read_pixels
  src/compute.rs          M2 compute dispatch and built-in workloads
  src/debug.rs            M3 debug wrapper
  src/glsl/               M4 lexer, parser, typed AST, IR, interpreter
  tests/m0.rs             M0 unit/integration gates
  tests/m1.rs             M1 measurement gates
  tests/m1b.rs            M1b second-workload gates
  tests/m2.rs             M2 compute gates
  tests/m3.rs             M3 debug gates
  tests/glsl.rs           M4 GLSL front-end gates
  tests/checkers.rs       parity with fixtures/checkers-replay.json
  tests/spin_smoke.rs     3D spin smoke and frame/snapshot gates
  tests/gem_spin.rs       gem spin regression gates
  tests/common/           shared Checkers, SHA-256 and UI-scene helpers
  examples/checkers_parity.rs
  examples/checkers_bench.rs
  examples/ui_composite.rs
  examples/compute_reference.rs
  examples/spin_smoke.rs
  examples/model_spin.rs
  examples/gem_spin.rs
```

The crate uses `#![no_std]` plus `extern crate alloc` (like `lodolite-quant`),
forbids `unsafe`, and has no external dependencies so `--locked --offline`
continues to work.

## Determinism contract

Every feature must define, and test, these properties:

1. **Fixed tick semantics.** A draw is a pure state transition; no host threads,
   wall-clock, atomics, or unordered iteration.
2. **Defined float behavior.** f32 arithmetic with round-to-nearest; no implicit
   FMA contraction; sRGB conversion uses the exact piecewise formula.
3. **Snapshot/restore.** `Context::snapshot`/`restore` round-trip all object
   state, bound state, framebuffer pixels, and counters. A restored context
   produces byte-identical output for the remaining command stream.
4. **Exact pixel oracle.** Frame outputs are compared by SHA-256 over tightly
   packed RGBA8, row-major, top-left origin.
5. **Telemetry.** Counters for draws, vertices, fragments, primitive tests,
   texture samples, bytes written, and simulated cycles.

## M0 API sketch

Handles are opaque `u32` ids. Object tables are fixed-capacity or `Vec` backed;
the public API must return `Result<_, Error>` and never panic on bad handles.

```rust
pub struct Context { /* state machine */ }

impl Context {
    pub fn new(width: u32, height: u32) -> Result<Self, Error>;

    // Buffers and vertex input
    pub fn create_buffer(&mut self) -> BufferId;
    pub fn buffer_data(&mut self, id: BufferId, data: &[u8], usage: Usage);
    pub fn create_vao(&mut self) -> VaoId;
    pub fn vertex_attrib(&mut self, vao: VaoId, index: u32, buffer: BufferId,
                         size: u32, stride: u32, offset: u32, divisor: u32);

    // Textures: RGBA8, RGBA8_SRGB, R16F, RGBA16F (at least RGBA8/SRGB in M0)
    pub fn create_texture_2d(&mut self, w: u32, h: u32, fmt: Format) -> TextureId;
    pub fn create_texture_2d_array(&mut self, w: u32, h: u32, layers: u32,
                                   fmt: Format) -> TextureId;
    pub fn texture_sub_image(&mut self, tex: TextureId, level: u32, layer: u32,
                             x: u32, y: u32, w: u32, h: u32, data: &[u8]);
    pub fn sampler(&mut self, tex: TextureId, min: Filter, mag: Filter,
                   wrap: Wrap);

    // Framebuffers and render targets
    pub fn create_framebuffer(&mut self) -> FramebufferId;
    pub fn framebuffer_texture_2d(&mut self, fbo: FramebufferId,
                                  attachment: Attachment, tex: TextureId,
                                  level: u32, layer: u32);

    // Programs: parameterized built-ins for M0; IR/GLSL subset later
    pub fn create_program(&mut self, program: BuiltinProgram) -> ProgramId;
    pub fn use_program(&mut self, program: ProgramId);
    pub fn uniform_mat4(&mut self, name: Uniform, value: &[f32; 16]);
    pub fn uniform_vec4(&mut self, name: Uniform, value: [f32; 4]);

    // Draw and readback
    pub fn draw_arrays(&mut self, mode: Mode, first: u32, count: u32);
    pub fn draw_arrays_instanced(&mut self, mode: Mode, first: u32, count: u32,
                                 instances: u32);
    pub fn clear(&mut self, mask: ClearMask, color: [f32; 4], depth: f32,
                 stencil: u8);
    pub fn read_pixels(&self, x: u32, y: u32, w: u32, h: u32,
                       out: &mut [u8]) -> Result<(), Error>;

    pub fn snapshot(&self) -> Vec<u8>;
    pub fn restore(&mut self, bytes: &[u8]) -> Result<(), Error>;
    pub fn counters(&self) -> Counters;
}
```

`BuiltinProgram` for M0 must cover at least: `Solid`, `Textured`, `Sprite`
(procedural circle + discard), and `Blit`. A small documented IR or stage trait
is acceptable in place of a GLSL parser; the parser is explicitly deferred.

## M0 acceptance

1. Unit tests: instancing equals a repeated non-instanced draw; FBO
   render-to-texture round-trip; array-layer selection; sRGB round-trip;
   blend, stencil and scissor pixel tests; snapshot/restore reproduction.
2. Checkers parity: render the fixture at ticks 0, 20, 40 and 600 from a single
   command stream, using instanced board squares and a procedural sprite.
   SHA-256 must equal:
   - initial `6c76c346c5d4cd8d096b0f9bbc1ea565673764351b2c8f01c67b570f7f1ebe85`
   - first_move `3836c92916ea3033f7de6bc6a5d0143a9f2440dc42961fedb291e30a16dd8f31`
   - second_move `0ae34bf74b49ec117c6b40c698e6dc686889c3e3ab17516b92001d60950667a3`
3. Commands from the workspace root:
   ```
   cargo test -p lodolite-gles --locked --offline
   cargo run --release -p lodolite-gles --example checkers_parity
   ```
   Both exit 0.

## M1 acceptance

- Port the Checkers workload through the GLES path and report draw calls,
  vertices, fragments, simulated cycles, bytes written, and host time against
  the existing `fill`/`blit` path.
- Time `render_ns`, `readback_ns` and `hash_ns` separately; compare render only.
  Full-frame readback is verification overhead, not render cost.
- A machine-readable report at `reports/gles-m1.json` with the exact command,
  toolchain, input fixture digests, observed hashes and counter deltas.
- Report the draw-call win explicitly. Do not claim a host-time win when the
  general pipeline is slower than the fixed 2D path.

## M1b acceptance (second workload)

- A named 2D UI-composite workload, `poc/gles/examples/ui_composite.rs`, that
  renders a static card and clipped portal into an sRGB FBO with a texture-array
  strip and alpha blending, caches that layer, and composites it each frame with
  a dynamic element on top.
- Compare cached vs full-redraw strategies. Exact frame parity is required
  because both use the same command stream. Report draws, vertices, fragments,
  samples, bytes and cycles.
- Feature oracles: FBO round-trip, array-layer selection, sRGB encode/decode,
  blend result, stencil clip. A +/-1 tolerance is permitted only where the
  `no_std` sRGB transfer approximation can differ by one byte; document it.
- `reports/gles-m1b.json` is generated from the actual run.
- The debug-profile parity test is computationally heavy (~56 s at 1280x720);
  routine runs should use the release example. Record this in the report notes.

## M2 acceptance

- `poc/gles/src/compute.rs`: deterministic workgroup dispatch, SSBO read/write,
  image store, and a defined no-op public `barrier` (two built-in workloads;
  no general kernel compiler). No unordered atomics in v1.
- One real workload: image preprocessing (resize/colour conversion/normalize)
  or a 3x3 convolution, with an exact integer reference and a snapshot test.
- Counters for workgroups, invocations, reads/writes, cycles.
- Native-only; browser path documented as WebGPU or native, not WebGL2.

## M3 acceptance

- `poc/gles/src/debug.rs`: a `DebugContext` wrapper (the core `Context` stays
  logging-free) with synchronous messages (source, type, id, severity, message),
  groups, labels and deterministic ordering.
- Invalid-handle, unsupported-format and incomplete-framebuffer paths emit
  exactly one message and set a cumulative `has_error`/`error_count` flag; a
  valid draw emits none. The reachable `Error::UnsupportedFormat` and
  `Error::IncompleteFramebuffer` diagnostics are tested. `Error::UnsupportedMode`
  is not constructible through the public API because `Mode` has a single
  variant (`Triangles`); that exact path remains unverified, consistent with the
  matrix. The flag survives ring eviction and snapshot/restore.
- A replay test that asserts the exact ordered message log before and after a
  snapshot/restore, and that malformed snapshots are rejected without panic.

## M4 acceptance (GLSL front end)

- `poc/gles/src/glsl/`: lexer, parser, typed AST, IR compiler and interpreter
  for the documented subset in [gles-glsl.md](gles-glsl.md). `#version 300 es`,
  precision declarations, `in`/`out`/`uniform`/`const`, `float`/`int`/`bool`,
  `vec2/3/4`, `mat4`, `sampler2D`, constructors, swizzles, arithmetic,
  comparisons, `if`/`else`, assignment, `return`, `discard`, `texture()`,
  `mat4 * vec4` and scalar broadcasting.
- `Context::create_program_from_source(vertex, fragment)` returns
  `Result<ProgramId, GlslError>` with stage/line/column diagnostics. Built-in
  programs and their snapshot layout are unchanged; GLSL programs store source
  and uniforms and recompile on restore.
- `tests/glsl.rs`: compile-error cases, solid/textured/discard programs
  matching the built-ins exactly, uniform upload, snapshot/restore, and a full
  Checkers port that reproduces all three fixture hashes.
- Out of scope: user functions, loops, arrays, structs, `switch`, `&&`/`||`,
  ternary, compound/swizzle assignment, non-`mat4` matrices, integer/bool
  vectors, MRT, derivatives/math built-ins, a general preprocessor.
- No performance claim: the interpreter allocates a local-value vector per
  stage execution; a benchmark against the built-ins is a later slice.

## Admission gate

Before adding any further ES feature, record: the named workload, the measured
baseline bottleneck, the deterministic oracle, the snapshot test, the tick-cost
model, and the verification command. Adoption requires either a measured win or
a named workload that cannot be expressed without the feature plus an exact
pixel/reference oracle. If neither exists, mark it deferred and remove it.

## Recorded caveats

- The `no_std` sRGB transfer uses a locally implemented `powf`; feature oracles
  allow +/-1 at 8-bit quantisation boundaries. Cached-vs-direct composite parity
  is exact.
- M2 compute state currently lives in a reserved internal buffer because the
  module could not edit `Context`. The handle is documented as internal; a
  first-class `ComputeState` field is a future cleanup.
- M3 is a wrapper, not a `Context` field. Calls made through `context_mut()` are
  intentionally unlogged.
- GLES render time is slower than the fixed `fill`/`blit` path on the Checkers
  workload (tracked reports: roughly 4.75–4.85x render-only across runs;
  host-dependent and previously measured as high as ~12x). The measured win is
  draw-call count, not host time.
- Compute is native/WebGPU only; it is not a WebGL2 capability.
- M4 GLSL is an IR interpreter, not a JIT or a conformance compiler. It
  allocates a local-value vector per stage execution; no performance claim is
  made against the built-in programs.
