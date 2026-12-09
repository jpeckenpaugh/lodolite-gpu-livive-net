# Lodolite GLES — restricted GLSL ES 3.00 front end (M4)

Status: **vertical slice implemented on `feature/gles-glsl`.** This is a
capability profile, not a conformance claim. The subset was chosen so the
Lodolite 2D workloads can be expressed in shader source while the pipeline
stays deterministic and snapshot-safe. Constructs outside the grammar below
are rejected with a deterministic line/column diagnostic.

Entry point:

```rust
let program = ctx.create_program_from_source(vertex_src, fragment_src)?;
ctx.use_program(program)?;
ctx.set_uniform_mat4("u_mvp", &projection)?;
ctx.set_uniform_vec4("u_color", [1.0, 0.5, 0.25, 1.0])?;
ctx.draw_arrays(Mode::Triangles, 0, 6)?;
```

`create_program_from_source` returns `Result<ProgramId, GlslError>`. Compile
errors implement `Display` as `vertex shader 3:5: <message>` and carry
`stage`, `line`, `column` and `message` fields.

## Grammar subset

```
translation_unit := [ "#version 300 es" ] { declaration } EOF

declaration := precision_decl
             | "uniform" type declarator { "," declarator } ";"
             | "const" type declarator "=" expression { "," ... } ";"
             | ("in" | "out") type declarator { "," declarator } ";"
             | "void" "main" "(" ")" block

precision_decl := ("highp" | "mediump" | "lowp") type ";"

type := "float" | "int" | "bool"
      | "vec2" | "vec3" | "vec4"
      | "mat4" | "sampler2D"

statement := block
           | "const"? type declarator { "," declarator } ";"
           | IDENT "=" expression ";"
           | "if" "(" expression ")" statement [ "else" statement ]
           | "return" ";"
           | "discard" ";"

declarator := IDENT [ "=" expression ]

expression := comparison
comparison := additive { ("<"|"<="|">"|">="|"=="|"!=") additive }
additive   := multiplicative { ("+"|"-") multiplicative }
multiplicative := unary { ("*"|"/") unary }
unary      := ("-"|"!"|"+") unary | postfix
postfix    := primary { "." swizzle }
primary    := FLOAT | INT | "true" | "false"
            | IDENT
            | "(" expression ")"
            | type "(" [ expression { "," expression } ] ")"
            | "texture" "(" expression "," expression ")"
```

Notes:

- `#version 300 es` is optional but, if present, must be the first token on the
  first line. Any other `#` directive is an error.
- `precision` statements are parsed and ignored; the profile always evaluates
  in f32. They may appear at global scope in either stage.
- `//` and `/* ... */` comments are skipped.
- `if`/`else` bodies may be a block or a single statement.
- Swizzles accept 1–4 selectors from either `xyzw` or `rgba` (not mixed).
  Every selector must be in range for the source vector; `vec2(...).z`,
  `vec2(...).zz`, `vec3(...).w` and over-long selectors are compile errors with
  a source position.
- Boolean expressions are built from comparisons and unary `!`. Logical
  `&&`/`||` are **not** implemented.
- There is no assignment expression, only an assignment statement. Only a
  bare identifier (local, `gl_Position`, a `varying` or the fragment output)
  may be assigned; swizzle assignment is not supported.

## Stage interface

### Vertex inputs (fixed names)

Attributes bind by name, not by declaration order:

| Name | Attribute location | Accepted types |
|---|---|---|
| `a_pos` | 0 | `vec2`, `vec3`, `vec4` |
| `a_uv` | 1 | `vec2` |
| `a_offset` | 2 | `vec2`, `vec3` |
| `a_color` | 3 | `vec3`, `vec4` |

Declare only the inputs you use. Unknown names are compile errors.

### Varyings

- Vertex declares `out` varyings; fragment declares matching `in` varyings.
- Matching is by name and exact type; mismatches are link errors.
- `float`, `vec2`, `vec3` and `vec4` are supported.
- At most **two** varyings are supported, because the pipeline interpolates two
  `vec4` slots. Unused components are zero-filled.
- Varying interpolation is the pipeline's existing barycentric interpolation.

### Vertex position

`gl_Position` is an implicit `vec4` output. A vertex shader must assign it at
least once (checked syntactically) or compilation fails. It is clip space; the
pipeline performs perspective division and the viewport transform exactly as
for built-in programs.

### Fragment output and discard

- A fragment shader declares exactly one `out vec4`; the first declared output
  is the colour. Assigning it at least once is required.
- `texture(sampler, vec2)` samples texture unit 0 with the existing sampler
  state (nearest/linear, wrap, sRGB decode) and the program layer.
- `discard` skips the fragment before depth, stencil and colour writes,
  matching the built-in `Sprite` path.

## Uniforms

Uniforms are declared with `uniform` in the stage that uses them. A name used in
both stages must be declared in both stages with the same type; linking merges
them into one program-wide slot. Values start at zero (a `mat4` starts as all
zeros, not identity).

Upload by name on the currently bound GLSL program:

```rust
set_uniform_f32 / set_uniform_i32 / set_uniform_bool
set_uniform_vec2 / set_uniform_vec3 / set_uniform_vec4
set_uniform_mat4
```

An unknown name or a type mismatch returns `Error::InvalidParameter`. The old
slot API is also mapped for GLSL programs so existing draw code works:

| `Uniform` slot | GLSL name |
|---|---|
| `Mvp` | `u_mvp` |
| `TextureMatrix` | `u_tex_matrix` |
| `Color` | `u_color` |
| `Layer` | program layer (not a shader uniform) |

If the named uniform is not declared the slot upload is a no-op, mirroring the
built-in API's treatment of inapplicable slots.

Only texture unit 0 is sampled. A `sampler2D` uniform is a name only; its value
is not uploaded. Declaring a sampler in the fragment stage makes the draw
require a bound texture on unit 0.

## IR

Both stages compile to a small explicit tree, not GLSL bytecode:

```text
IrExpr := Const(value)
        | Attribute(location, declared-type)
        | Varying(index, declared-type)
        | Uniform(index)
        | Local(index)
        | Sample { sampler, coord }
        | Unary(op, expr)
        | Binary(op, left, right)
        | MatMulVec(mat4, vec4)
        | Swizzle(expr, selector)
        | Construct(type, [expr])

IrStmt := StoreLocal(index, expr)
        | StorePosition(expr)
        | StoreVarying(index, expr)
        | StoreOutput(expr)
        | If(cond, [stmt], [stmt])
        | Discard
        | Return
```

The compiler resolves names to slots and inserts explicit conversions:
`float(int)`, `int(float)`, scalar/vector broadcasts and vector constructors all
appear in the IR. There are no hidden promotions at execution time. Linking
rewrites stage-local uniform and varying indices to program-wide indices.

Local slots are initialised to the zero value of their declared type: `float`
`0.0`, `int` `0`, `bool` `false`, `vecN` an all-zero vector and `mat4` an
all-zero matrix (not identity). Global `const` declarations are constant-folded
at compile time and stored into local slots in a prelude. Local `const`
declarations are also constant-folded. Local names share one function scope;
shadowing a local, interface variable or uniform is rejected.

## Determinism rules

- Arithmetic is `f32` with explicit operations in source order. The interpreter
  never fuses multiply-add; `a * b + c` is two operations, as written.
- `mat4 * vec4` uses the same row expression order as the built-in pipeline
  (`m[0]*v.x + m[4]*v.y + m[8]*v.z + m[12]*v.w`, ...), so identical inputs
  produce identical bits.
- Texture sampling reuses exactly one sampler implementation and increments the
  ordinary `texture_samples` counter.
- Integer arithmetic is wrapping (`i32`). Integer division by zero is defined
  as `0`; floating-point division follows IEEE-754. `int(float)` truncates
  toward zero and saturates at the `i32` bounds rather than trapping.
  NaN/Infinity literals are rejected and non-finite `gl_Position.w` is rejected
  at draw time.
- Execution order is fixed: vertices in draw order, fragments in raster order,
  statements in source order, `if` selects one branch. No threads, timers,
  randomness or iteration over unordered containers.
- Programs are immutable after compilation; the only mutable state is the
  uniform table and program layer. There is no per-draw hidden state.
- Snapshot stores the two source strings and uniform values and recompiles on
  restore. Compilation is deterministic, so restored programs execute
  identically; snapshot portability across compiler versions is not guaranteed.
  Sampler uniforms carry no state and are not serialised.

## Limitations / deferred

- Only `void main()`. No user functions, no parameters, no recursion.
- No loops (`for`, `while`, `do`), no `switch`, no arrays, no structs, no
  matrices other than `mat4`, no `ivec*`/`bvec*`, no `samplerCube`, no
  `sampler2DArray`.
- No preprocessor beyond the optional `#version` line.
- No `&&`, `||`, `?:`, `++`, `--`, compound assignment or swizzle assignment.
- No `gl_FragCoord`, `gl_FrontFacing`, derivatives, `sin`/`cos`/`pow`/`floor`
  built-ins. `int(x)` truncates toward zero, which equals `floor` for the
  non-negative sprite coordinates.
- No multiple render targets; the single fragment output goes to every attached
  colour buffer, as with built-ins.
- Vector comparisons (`lessThan`, `bvec`) are absent.
- `uniform` initialisers, non-`const` globals and global mutable state are
  rejected.
- The front end is an interpreter. It is substantially slower per vertex and
  fragment than a built-in path, and it allocates one local-value vector per
  stage execution. The vertical slice targets correctness and determinism, not
  shader throughput; measured workloads should treat interpreted programs as a
  separate path.

## Adding a built-in program

The existing `BuiltinProgram` model is unchanged. To add a new fixed workload:

1. Add the enum variant in `poc/gles/src/lib.rs` and its stable snapshot code in
   `BuiltinProgram::code`/`from_code`.
2. Extend the vertex/fragment matches in `poc/gles/src/pipeline.rs`, keeping the
   built-in branch separate from the `shader.is_some()` branch.
3. Add exact pixel tests in `poc/gles/tests/` and, if it is a workload fixture,
   a SHA-256 parity check.
4. If the workload can be expressed in the GLSL subset, prefer adding it as a
   GLSL program in a test instead; no snapshot format change is then needed.

## Parity with built-ins

The built-in `Solid` and `Textured` programs compute their colour and tint by
interpolating a constant vertex varying. A GLSL program that does the same
(`v_color = u_color`, then reads `v_color` in the fragment stage) is bit-exact
with the built-in path; the parity tests use non-trivial values
(`[0.3, 0.7, 0.2, 0.9]`) and compare the full frame byte-for-byte.

A GLSL program that reads the uniform directly in the fragment stage is
mathematically equivalent but can differ by **at most 1 LSB per channel** after
8-bit encoding, because interpolating a constant need not return the exact
constant. This is not a texture/filtering difference; it is the same
interpolation rounding the built-in applies. The tolerance is documented and
covered by `uniform_only_solid_is_within_one_lsb_of_builtin`.

The textured parity shader applies the tint with `texture(...) * v_tint`, the
same operand order as the built-in `Textured` program, and is bit-exact with a
non-white tint. Both paths use the same sampler state and nearest filtering, so
no filtering tolerance is needed.

## Evidence

Commands (run from the workspace root):

```
cargo test -p lodolite-gles --locked --offline
cargo clippy -p lodolite-gles --all-targets -- -D warnings
cargo run --release -p lodolite-gles --example checkers_parity
```

`poc/gles/tests/glsl.rs` covers compile diagnostics, bit-exact solid/textured
parity with built-ins when the shader mirrors their varying path, the documented
1-LSB tolerance for uniform-only solid colour, sprite discard, uniform upload,
typed zero initialisation of uninitialised locals, swizzle validation,
constructor/const execution, snapshot round-trip and an optional full Checkers
port. The Checkers test rebuilds the same command stream in GLSL and asserts the
three fixture hashes (`6c76c3…`, `3836c9…`, `0ae34b…`), proving the interpreter
reproduces the built-in arithmetic at 1280x720.
