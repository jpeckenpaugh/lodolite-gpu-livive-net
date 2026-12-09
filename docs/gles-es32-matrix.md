# Lodolite GLES — OpenGL ES 3.2 core capability gap matrix

Status: **capability gap analysis, not a conformance claim.** This document
describes what the `lodolite-gles` crate in `poc/gles` implements against the
OpenGL ES 3.2 core feature set, and where it is deliberately narrower. The crate
is not an ES 3.2 implementation: it has no conformance suite, no profile string
and no GL entry-point surface. Treat every “Implemented” below as “implemented
for the Lodolite workloads and covered by at least one named test”, not as
“conformant”.

- Date: 2026-12-09
- Commit described: `d599520` for the feature rows; the evidence-gap tests and
  row-status updates are on `main` after `317c9fa`. The capability boot contract
  in the Web exposure section was enforced in `75ad263` (`main`).
- Method: statuses were derived by reading `poc/gles/src`, `poc/gles/tests` and
  the named docs at this commit. The evidence-gap tests were run with
  `cargo test --workspace --locked --offline`; the cited tests are named below.
- Profile and contracts: [gles-profile.md](gles-profile.md),
  [gles-glsl.md](gles-glsl.md), [../web/manifest.json](../web/manifest.json)
- Related plan: [gles-m1-m3-plan.md](gles-m1-m3-plan.md)

## How to read the statuses

| Status | Definition |
|---|---|
| **Implemented** | Code exists and at least one named test exercises it. |
| **Partial** | Code exists but with a documented limit (format, precision, stage, target, no test, etc.); the limit is named in Notes. |
| **Deferred** | Admitted in the profile/plan but not built. This document also uses it for ES 3.2 features the profile neither admits nor excludes: they are unbuilt and would need the admission gate before work starts. |
| **Out of scope** | A deliberate non-goal in [gles-profile.md](gles-profile.md) or the paired [gles-glsl.md](gles-glsl.md) limits. |
| **Unverified** | Code appears to exist but no test proves it; Notes says what would prove it. |

Browser path values are the profile’s intended mapping, not a claim that the
panel exposes the feature: `WebGL2-equiv` (M0/M1/M3 workload classes),
`WebGPU-only` (compute), or `none`. See [Web exposure](#web-exposure).

## Summary

| Status | Rows |
|---|---:|
| Implemented | 29 |
| Partial | 9 |
| Deferred | 16 |
| Out of scope | 10 |
| Unverified | 0 |
| **Total** | **64** |

## Matrix

### Context and state

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| Context creation and object handles | Create a drawing context; object names are opaque and invalid use reports an error | Implemented | `poc/gles/src/lib.rs:52-105`, `poc/gles/src/lib.rs:602-638` | `poc/gles/tests/m0.rs` `bad_handles_return_errors` | none | Rust typed handles and `Result`, not GL `GLuint`/`glGetError`; handles are context-local |
| Default framebuffer | RGBA8 colour plus depth and stencil storage | Implemented | `poc/gles/src/lib.rs:602-637`, `poc/gles/src/object.rs:121-129` | `poc/gles/tests/m0.rs` `fbo_round_trip` | WebGL2-equiv | Depth/stencil are implicit vectors per framebuffer, never textures |
| Viewport transform | Map NDC to a viewport rectangle | Implemented | `poc/gles/src/lib.rs:870-876`, `poc/gles/src/program.rs:135-156` | `poc/gles/tests/m0.rs` `instancing_equals_repeated_draw` | WebGL2-equiv | No viewport index or per-viewport state |
| Colour write mask | Mask individual colour channels on writes | Implemented | `poc/gles/src/lib.rs:964-966`, `poc/gles/src/pipeline.rs:639-649` | `poc/gles/tests/m0.rs` `color_mask_leaves_masked_channels_unwritten` | WebGL2-equiv | Masked channels retain their prior contents while unmasked channels are written; the UI workload also uses this as setup |
| Clip-space clipping | Clip primitives against the clip volume and guard band | Partial | `poc/gles/src/pipeline.rs:300-349` | `poc/gles/tests/spin_smoke.rs` `depth_test_keeps_near_face_over_far_face` | WebGL2-equiv | Rejects `w == 0` and clamps raster bounds to the viewport; no near/far or x/y plane clipping |
| General GL state queries (`glGet*`, `glIsEnabled`) | Query object and pipeline state through the GL API | Out of scope | `docs/gles-profile.md:16-18` | — | none | The crate exposes typed getters (for example `dimensions`, `counters`), not a GL query surface |

### Buffers, VAOs and vertex fetch

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| Buffer objects | Create buffers and upload data | Implemented | `poc/gles/src/lib.rs:652-670` | `poc/gles/tests/m0.rs` `instancing_equals_repeated_draw` | WebGL2-equiv | Upload replaces the whole buffer; `Usage` is metadata only |
| Buffer sub-data, copy, map, persistent map | Partial updates and host-visible mapping | Deferred | `poc/gles/src/lib.rs:661-670` | — | WebGL2-equiv | Only whole-buffer `buffer_data` exists |
| Vertex array objects | Bind attribute layout per VAO | Implemented | `poc/gles/src/lib.rs:672-704`, `poc/gles/src/pipeline.rs:54-89` | `poc/gles/tests/m0.rs` `instancing_equals_repeated_draw` | WebGL2-equiv | 16 attribute slots; components are read as little-endian `f32` |
| Instanced attributes and divisor | Advance an attribute per instance | Implemented | `poc/gles/src/pipeline.rs:68` | `poc/gles/tests/m0.rs` `instancing_equals_repeated_draw` | WebGL2-equiv | Divisor is a plain `u32`; zero means per-vertex |
| Integer, normalized and packed vertex formats | Upload and convert non-float attribute formats | Deferred | `poc/gles/src/pipeline.rs:70-87` | — | WebGL2-equiv | Fetch always interprets four-byte lanes as `f32` |
| Indexed draws and element buffers | Draw from an index buffer | Deferred | `poc/gles/src/pipeline.rs:261` | — | WebGL2-equiv | Documented M0 simplification in `poc/gles/src/lib.rs:11-12`; the profile’s non-goals do not list it |
| Other primitive modes, base instance/vertex, indirect draws | Points, lines, strips/fans, `DrawArraysInstancedBaseInstance`, indirect | Deferred | `poc/gles/src/pipeline.rs:110-112`, `poc/gles/src/pipeline.rs:261` | — | WebGL2-equiv | Only `Mode::Triangles` exists and is drawn as independent triangles |

### Programs and uniforms

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| Built-in program objects | Select fixed vertex/fragment behaviour | Implemented | `poc/gles/src/lib.rs:230-246`, `poc/gles/src/lib.rs:854-866` | `poc/gles/tests/m0.rs` `fbo_round_trip`; `poc/gles/tests/glsl.rs` `textured_glsl_matches_builtin_exactly` | WebGL2-equiv | Four programs: `Solid`, `Textured`, `Sprite`, `Blit` |
| Program creation from GLSL source | Compile and link a vertex/fragment pair | Implemented | `poc/gles/src/glsl/mod.rs:37-113` | `poc/gles/tests/glsl.rs` `solid_glsl_matches_builtin_exactly` | WebGL2-equiv | Restricted ES 3.00 subset; see the GLSL rows |
| Uniform upload | Set matrices, vectors and scalars by name or fixed slot | Implemented | `poc/gles/src/program.rs:63-113`, `poc/gles/src/glsl/mod.rs:49-101` | `poc/gles/tests/glsl.rs` `uniform_upload_changes_output_and_rejects_unknown_names` | WebGL2-equiv | Old slot API is mapped onto GLSL names |
| Separate shader objects, uniform blocks, program pipelines | Mix stages independently and share uniform blocks | Deferred | `poc/gles/src/glsl/mod.rs:191-216` | — | WebGL2-equiv | One linked program per draw; uniforms are a per-program table |

### GLSL language

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| GLSL ES 3.00 subset | Declarations, precision, scalar/vector/mat4 types, constructors, swizzles, arithmetic, `if`/`else`, `return`, `discard` | Implemented | `poc/gles/src/glsl/mod.rs:104-113`, `docs/gles-glsl.md:25-78` | `poc/gles/tests/glsl.rs` `constants_swizzles_and_constructors_execute`, `sprite_discard_uses_exact_pixel_oracle` | WebGL2-equiv | Interpreter over a small IR, not a bytecode compiler |
| Stage interface | Fixed attributes, at most two varyings, `gl_Position`, one fragment output | Implemented | `docs/gles-glsl.md:82-118`, `poc/gles/src/glsl/mod.rs:132-169` | `poc/gles/tests/glsl.rs` `varying_type_mismatch_is_a_link_error`, `solid_glsl_matches_builtin_exactly` | WebGL2-equiv | Attribute names are fixed; varyings match by name and exact type |
| Full GLSL ES 3.20 language | Loops, functions, arrays, structs, `switch`, logical AND/OR, integer/bool vectors, non-`mat4` matrices, derivatives and math built-ins, `gl_FragCoord` | Out of scope | `docs/gles-glsl.md:214-234` | `poc/gles/tests/glsl.rs` `compile_errors_are_deterministic_and_positioned` (loop rejected) | none | Deliberate subset; unsupported syntax is a positioned diagnostic |
| MRT fragment outputs | Write different values to each colour attachment from a shader | Out of scope | `docs/gles-glsl.md:225-226` | `poc/gles/tests/m0.rs` `mrt_attachments_and_fbo_snapshot` (built-in path) | WebGL2-equiv | A single output is replicated to every attachment |

### Textures and formats

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| RGBA8 and RGBA8_SRGB 2D / 2D-array textures | Create, upload and sample 8-bit colour textures and array layers | Implemented | `poc/gles/src/lib.rs:124-129`, `poc/gles/src/lib.rs:716-731` | `poc/gles/tests/m0.rs` `array_layer_selection`, `srgb_round_trip` | WebGL2-equiv | Two formats only; array layers selected by a uniform |
| Mipmaps and levels above zero | Allocate mip chains, generate/filter mip levels | Partial | `poc/gles/src/lib.rs:13`, `poc/gles/src/lib.rs:745-747` | `poc/gles/tests/m0.rs` `fbo_round_trip` (level 0) | WebGL2-equiv | Level 0 only; no `generateMipmap`; `min` filter is recorded but unused |
| R16F / RGBA16F | Half-float colour formats | Deferred | `poc/gles/src/lib.rs:19` | — | WebGL2-equiv | Profile API sketch mentions them; crate note defers them |
| Compressed formats (ASTC/ETC2) | Compressed texture storage | Out of scope | `docs/gles-profile.md:19` | — | none | Named non-goal |
| 3D textures and cube maps | Volume and cube sampling targets | Deferred | `poc/gles/src/lib.rs:124-129` | — | WebGL2-equiv | Only 2D and 2D-array targets exist |
| Wrap modes | Clamp, repeat, mirror and border addressing | Partial | `poc/gles/src/lib.rs:182-185`, `poc/gles/src/texture.rs:130-143` | `poc/gles/tests/m0.rs` `array_layer_selection`, `repeat_wrap_samples_u_and_v_outside_unit_range` | WebGL2-equiv | Clamp-to-edge and repeat only; repeat is tested with UVs outside [0,1]; no mirrored or border modes |
| Filtering and LOD | Nearest/linear minification and magnification, LOD selection, anisotropy | Partial | `poc/gles/src/texture.rs:156-215` | `poc/gles/tests/m1b.rs` `texture_array_layers_render_distinct_content` | WebGL2-equiv | UVs always use the `mag` filter; no derivatives, LOD bias or anisotropy |
| Integer/float texture sampling, `textureLod`/`textureGrad` | Sample non-normalized formats and explicit LOD | Deferred | `docs/gles-glsl.md:216-227` | — | WebGL2-equiv | GLSL exposes only `texture(sampler2D, vec2)` on unit 0 |

### Framebuffers and MRT

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| Framebuffer objects with four colour attachments | Render to textures; attach array layers | Implemented | `poc/gles/src/lib.rs:206-222`, `poc/gles/src/lib.rs:788-837` | `poc/gles/tests/m0.rs` `mrt_attachments_and_fbo_snapshot` | WebGL2-equiv | Attachments are 2D textures; each backing texture may be attached once |
| Multiple render targets with distinct outputs | Write per-attachment shader results | Partial | `poc/gles/src/pipeline.rs:146-233`, `poc/gles/src/pipeline.rs:587-651` | `poc/gles/tests/m0.rs` `mrt_attachments_and_fbo_snapshot` | WebGL2-equiv | The same shaded colour is written to every attachment; no draw-buffer selection |
| Depth/stencil texture attachments, blit, invalidate | Sample depth/stencil, resolve or copy framebuffers | Deferred | `poc/gles/src/lib.rs:18`, `poc/gles/src/lib.rs:788-850` | — | WebGL2-equiv | Depth/stencil live in implicit arrays; no blit path |
| Framebuffer completeness and invariants | Reject incomplete or inconsistent attachments | Implemented | `poc/gles/src/lib.rs:794-837` | `poc/gles/tests/m0.rs` `framebuffer_size_mismatch_is_incomplete_without_panic` | WebGL2-equiv | A differently sized attachment returns `IncompleteFramebuffer` without panic and leaves the framebuffer usable for matching attachments |
| Read pixels | Read back colour attachment 0 as tightly packed RGBA8 | Implemented | `poc/gles/src/framebuffer.rs:87-214` | `poc/gles/tests/m0.rs` `fbo_round_trip` | WebGL2-equiv | RGBA8 only, attachment 0 only, no pack state or format conversion |
| Clear with colour/depth/stencil masks | Clear selected buffers to supplied values | Implemented | `poc/gles/src/framebuffer.rs:6-85` | `poc/gles/tests/m0.rs` `blend_pixel_test` | WebGL2-equiv | Scissor is not applied to clears, unlike ES |
| Per-attachment clear and draw-buffer selection | Clear or target individual attachments | Deferred | `poc/gles/src/framebuffer.rs:44-71` | — | WebGL2-equiv | A colour clear writes every attached texture |

### Rasterization and culling

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| Triangle rasterization | Fill triangles with a top-left rule | Implemented | `poc/gles/src/pipeline.rs:315-452`, `poc/gles/src/raster.rs:19-23` | `poc/gles/tests/checkers.rs` `checkers_frame_hashes_match_fixture` | WebGL2-equiv | Epsilon-biased top-left rule; no multisampling |
| Perspective-correct interpolation | Interpolate varyings with a 1/w correction | Partial | `poc/gles/src/pipeline.rs:38-52`, `poc/gles/src/pipeline.rs:459-474` | `poc/gles/tests/spin_smoke.rs` `spin_sequence_is_deterministic_and_pinned` | WebGL2-equiv | Screen-space linear interpolation; w = 1 2D workloads are unaffected, 3D colour varyings are flat enough for the shipped spins |
| Back-face culling and front-face state | Discard back faces; declare winding | Deferred | `poc/gles/src/pipeline.rs:326-329` | — | WebGL2-equiv | Both windings are rasterised; negative area is swapped, never culled |
| Line/point/polygon rasterization, multisampling, sample shading | Non-triangle primitives and anti-aliasing | Deferred | `poc/gles/src/pipeline.rs:110-112`, `web/README.md:112` | — | WebGL2-equiv | Triangles only; web README records no MSAA |

### Depth, stencil, scissor and blending

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| Depth test and depth write | Compare against the depth buffer and optionally write | Implemented | `poc/gles/src/lib.rs:932-942`, `poc/gles/src/pipeline.rs:548-575` | `poc/gles/tests/spin_smoke.rs` `depth_test_keeps_near_face_over_far_face` | WebGL2-equiv | All eight compare functions; depth buffer is implicit per framebuffer |
| Depth bias, range, clamp, `gl_FragDepth` | Polygon offset, depth range and shader depth output | Deferred | `poc/gles/src/lib.rs:932-942` | — | WebGL2-equiv | Only enable/func/write state exists |
| Stencil test, operations and masks | Front-face stencil compare, ops, value/write masks | Implemented | `poc/gles/src/lib.rs:944-962`, `poc/gles/src/pipeline.rs:527-585` | `poc/gles/tests/m0.rs` `stencil_pixel_test` | WebGL2-equiv | Eight compare functions and eight stencil ops |
| Two-sided stencil | Separate front and back stencil state | Deferred | `poc/gles/src/lib.rs:948-958` | — | WebGL2-equiv | One stencil state; no back-face ops |
| Scissor test | Clip rasterization to a rectangle | Implemented | `poc/gles/src/lib.rs:878-888`, `poc/gles/src/pipeline.rs:341-346` | `poc/gles/tests/m0.rs` `scissor_pixel_test` | WebGL2-equiv | Raster bounds only; `clear` ignores the scissor box |
| Blend factors and equations | Source/destination factors and add/subtract equations | Implemented | `poc/gles/src/lib.rs:890-930`, `poc/gles/src/raster.rs:64-121` | `poc/gles/tests/m0.rs` `blend_pixel_test` | WebGL2-equiv | Fourteen factors, three equations |
| Separate alpha equations and constant blend colour | Independent RGB/alpha state and `blendColor` | Implemented | `poc/gles/src/lib.rs:901-930` | `poc/gles/tests/m0.rs` `separate_blend_equations_and_constant_color_pixel_oracle` | WebGL2-equiv | A deterministic pixel oracle exercises `blend_func_separate`, `blend_equation_separate` and `blend_color` with constant-colour factors and a distinct alpha equation |
| Dual-source and per-target blending | `SRC1_*` factors and per-attachment blend state | Deferred | `poc/gles/src/raster.rs:64-101` | — | WebGL2-equiv | Not in the factor enum; one blend state for all attachments |

### Compute

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| Workgroup dispatch, SSBO bindings and phase barrier | Deterministic dispatch over storage buffers with defined ordering | Partial | `poc/gles/src/compute.rs:306-460`, `poc/gles/src/compute.rs:470-500` | `poc/gles/tests/m2.rs` `convolve3x3_matches_integer_scalar_reference`, `barrier_publishes_complete_row_partials_before_phase_one` | WebGPU-only | Two built-in workloads only; fixed 8x8x1 local size, 8 binding slots; barrier is a defined no-op outside a dispatch |
| Image store | Store compute results to an image | Partial | `poc/gles/src/compute.rs:537`, `poc/gles/src/compute.rs:815-850` | `poc/gles/tests/m2.rs` `normalize_matches_u8_scalar_reference_and_stores_image` | WebGPU-only | RGBA8 only; no image load/store in the graphics pipeline |
| General compute shaders and user kernels | Compile arbitrary compute shaders | Out of scope | `poc/gles/src/compute.rs:1-7` | `poc/gles/tests/m2.rs` `convolve3x3_matches_integer_scalar_reference` | WebGPU-only | Small enum of built-in workloads instead of a compiler |
| Atomics, indirect dispatch, unordered writes | GPU concurrency primitives | Out of scope | `poc/gles/src/compute.rs:5` | — | WebGPU-only | Deliberate determinism limit |
| Snapshot between dispatches | Round-trip compute state and counters | Implemented | `poc/gles/src/compute.rs:29-37`, `poc/gles/src/lib.rs:973-1140` | `poc/gles/tests/m2.rs` `snapshot_between_dispatches_reproduces_output_and_counters` | none | Snapshotting mid-dispatch is not expressible through the API |

### Debug output

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| Synchronous debug messages | Emit source/type/id/severity/text with stable ids | Implemented | `poc/gles/src/debug.rs:158-213`, `poc/gles/src/debug.rs:259-271` | `poc/gles/tests/m3.rs` `invalid_handle_appends_exactly_one_message` | WebGL2-equiv | Only `DebugContext::call` logs; `context_mut()` calls are intentionally unlogged |
| Debug groups and object labels | Push/pop groups and label live objects | Implemented | `poc/gles/src/debug.rs:305-327` | `poc/gles/tests/m3.rs` `groups_and_labels_survive_snapshot_round_trip` | WebGL2-equiv | Labels survive snapshot/restore |
| Cumulative error flag, count and ring overflow | Track errors across ring eviction and restore | Implemented | `poc/gles/src/debug.rs:196-215`, `poc/gles/src/debug.rs:329` | `poc/gles/tests/m3.rs` `error_flag_and_count_survive_overflow_and_restore` | WebGL2-equiv | 256-entry ring, oldest evicted first |
| Bad-enum and incomplete-FBO diagnostics | The M3 acceptance contract names these paths | Partial | `poc/gles/src/debug.rs:158-213` | `poc/gles/tests/m3.rs` `unsupported_format_appends_exact_message_and_survives_restore`, `incomplete_framebuffer_appends_exact_message_and_survives_restore` | WebGL2-equiv | `UnsupportedFormat` (the reachable bad-enum/format path) and `IncompleteFramebuffer` each append exactly one stable message and preserve the cumulative error state across snapshot/restore. `UnsupportedMode` cannot be constructed through the public API because `Mode` has only `Triangles`; that exact path remains unverified |

### Queries, sync, fences and remaining core areas

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| Occlusion queries | Count samples passing the depth test | Out of scope | `docs/gles-profile.md:20` | — | none | Named non-goal |
| Timer/pipeline-statistics queries, sync objects/fences, conditional render, finish/flush | Asynchronous query and synchronization surface | Deferred | `docs/gles-profile.md:20`, `poc/gles/src/lib.rs:646` | — | WebGL2-equiv | The pipeline is synchronous; only custom counters exist |
| Transform feedback | Capture transformed vertices into buffers | Out of scope | `docs/gles-profile.md:20` | — | none | Named non-goal |
| Geometry shading and tessellation | Geometry and tessellation stages | Out of scope | `docs/gles-profile.md:19` | — | none | Named non-goal |
| Multiview, cube-map arrays, cross-context sharing | View/array variants and shared objects | Out of scope | `docs/gles-profile.md:19-20`, `poc/gles/src/lib.rs:52-56` | — | none | Handles are valid only in the creating context |

### Other

| ES 3.2 feature | Requirement (one line) | Status | Implementation (path:line) | Test / evidence | Browser path | Notes |
|---|---|---|---|---|---|---|
| Snapshot and restore | Serialise state and pixels; reproduce the remaining stream byte-for-byte | Implemented | `poc/gles/src/lib.rs:968-1504` | `poc/gles/tests/m0.rs` `snapshot_restore_reproduces_command_stream`, `poc/gles/tests/spin_smoke.rs` `snapshot_after_frame_25_reproduces_frame_26` | none | Custom `LGLE` format, not an ES feature |
| Deterministic counters | Draw, vertex, fragment, sample, byte and cycle telemetry | Implemented | `poc/gles/src/lib.rs:491-503`, `poc/gles/src/pipeline.rs:253-255` | `poc/gles/tests/m1.rs` `gles_counters_are_stable_across_repeated_runs` | none | Simulated cycle model; not wall-clock |

## Web exposure

The panel does not surface the GLES API. There is no wasm export for creating
contexts, binding buffers, compiling shaders or restoring snapshots. The host
can only run the fixed workloads that the bridge embeds.

`web/manifest.json:25-33` declares the capability flags:

| Flag | Value | Meaning in this build |
|---|---|---|
| `reference` | `true` | 128×128 reference frame (`gpu_run_reference`) |
| `checkers` | `true` | three Checkers parity frames (`gpu_run_checkers`) |
| `gemSpin` | `true` | gem model spin (legacy alias path) |
| `modelSpin` | `true` | four 50-frame model spins (`gpu_run_spin`) |
| `compute` | `false` | M2 compute is native/WebGPU only; no wasm export |
| `glsl` | `false` | no source-compilation entry point in the bridge |
| `snapshot` | `false` | no snapshot/restore export |

The wasm exports listed in `web/README.md:50-57` confirm this: they are
`gpu_run_reference`, `gpu_run_checkers`, `gpu_run_spin`/`gpu_run_gem`, the
spin-model/frame metadata and frame/hash/stats pointers. There is no
`gpu_create_context`, `gpu_create_program_from_source`, `gpu_dispatch` or
`gpu_snapshot`.

These flags gate boot rather than decorate the manifest. `web/panel.js`
requires the object to be present with boolean known flags and checks both
directions before it renders any test card or reveals the panel:

- every declared test must map to an enabled capability (`reference` →
  `reference`, `checkers` → `checkers`, `model-spin`/`kind: "spin"` →
  `modelSpin`); otherwise boot refuses with `CAPABILITY_MISMATCH`;
- every `true` flag must have a panel handler and its exports. `reference`,
  `checkers`, `gemSpin` and `modelSpin` do; `compute`, `glsl` and `snapshot`
  have no handler, so a `true` value refuses boot with
  `CAPABILITY_UNSUPPORTED` instead of being ignored;
- a missing or non-boolean known flag refuses boot with `CAPABILITY_INVALID`.

The recovery panel names the offending test or flag. Unknown flags are
ignored, and the flags add no ABI surface.

What the native crate supports but the browser does not expose:

- The GLSL subset (`create_program_from_source`) is used internally by the spin
  workloads in `web/wasm/src/lib.rs` but there is no caller-facing compile API.
- Compute (`compute.rs`), the debug wrapper (`debug.rs`) and snapshot/restore
  have no wasm exports. Their manifest flags (`compute`, `snapshot`) are
  `false`; `glsl` is also `false` because there is no caller-facing compile
  API. A `true` value for any of the three refuses boot.
- The panel’s 3D cards exercise depth testing, sRGB/alpha and the GLSL spin
  shader indirectly; the ES-style API itself stays behind the fixed exports.

## Open gaps

Ordered by what blocks the next plausible workload, not by ES chapter order.
The admission gate is quoted from `docs/gles-profile.md:220` ([profile](gles-profile.md)):

> Before adding any further ES feature, record: the named workload, the measured
> baseline bottleneck, the deterministic oracle, the snapshot test, the tick-cost
> model, and the verification command. Adoption requires either a measured win or
> a named workload that cannot be expressed without the feature plus an exact
> pixel/reference oracle. If neither exists, mark it deferred and remove it.

1. **Perspective-correct interpolation** (`poc/gles/src/pipeline.rs:38-52`). Any 3D workload
   with non-flat varyings will be visibly wrong. This is the highest-risk
   correctness gap and needs a named 3D workload plus a reference oracle.
2. **Back-face culling** (`poc/gles/src/pipeline.rs:326-329`). The 3D spins draw every face.
   Culling is a measured-win candidate; it must not change the pinned hashes
   unless the reference frames are re-baselined deliberately.
3. **Indexed draws and non-triangle primitives** (`poc/gles/src/pipeline.rs:110-112`). A
   general mesh or UI workload will want element buffers and strips. Today the
   profile does not name them in its non-goals, so this should be admitted or
   excluded explicitly.
4. **Texture formats and mipmaps** (`poc/gles/src/lib.rs:19`, `poc/gles/src/lib.rs:745-747`). Half-float
   render targets and mip chains are the obvious next quality step; both are
   already named as deferred in the crate docs.
5. **Depth/stencil textures and framebuffer blit** (`poc/gles/src/lib.rs:18`). Needed for
   shadow-style or post-process workloads and for copying between FBOs.
6. **Debug coverage** (`poc/gles/src/debug.rs:158-213`). The reachable
   `UnsupportedFormat` and `IncompleteFramebuffer` diagnostics are now tested.
   The exact `UnsupportedMode` path is not constructible because `Mode` has one
   variant; adding a rejected mode only to test the message would grow the API
   without a workload.
7. **Browser exposure** (`web/manifest.json:25-33`). If any of the above ships
   in the panel, the bridge needs the new export and the panel needs its
   capability handler before the manifest flag can be set `true`; a `true`
   flag without a handler already refuses boot with `CAPABILITY_UNSUPPORTED`,
   and a declared test with its flag `false` refuses boot with
   `CAPABILITY_MISMATCH`.

## Discrepancies found between docs and code

- `docs/gles-profile.md:40-52` omits `src/glsl/` and the later test files; its
  test list stops at `m0.rs`/`checkers.rs`, while the crate now also has `m1.rs`,
  `m1b.rs`, `m2.rs`, `m3.rs`, `glsl.rs`, `spin_smoke.rs` and `gem_spin.rs`.
- The profile’s M0 tier says “FBO + MRT” (`docs/gles-profile.md:29`) without the
  crate’s documented limit that every attachment receives the same shaded colour
  (`poc/gles/src/lib.rs:16-17`).
- The profile’s non-goals (`docs/gles-profile.md:16-23`) do not mention indexed
  draws or non-triangle primitive modes, but the crate documents them as out of
  scope for M0 (`poc/gles/src/lib.rs:11-12`).
- M3 acceptance (`docs/gles-profile.md:190-197`) requires bad-enum and
  incomplete-framebuffer diagnostics. `tests/m3.rs` now covers the reachable
  unsupported-format path and the incomplete-FBO path; the exact
  `UnsupportedMode` path is not constructible because `Mode` has one variant.
- `docs/gles-profile.md:32` says M2 includes “SSBO read/write, image store,
  barriers”; the implementation is two built-in workloads with a no-op public
  `barrier` (`poc/gles/src/compute.rs:470`), which is consistent with the
  recorded caveats but narrower than the tier wording suggests.
- `docs/README.md` describes the live web panel but does not record that its
  manifest capability flags are enforced at boot; this document records the
  contract under [Web exposure](#web-exposure).
