//! M1b measurement harness: a representative 1280x720 2D UI composite.
//!
//! The workload is defined in `tests/common/ui_scene.rs` and is shared with
//! `tests/m1b.rs`. It renders a static "portal card" into an offscreen sRGB
//! framebuffer (panel, stencil-clipped chamfered portal, 4-layer texture-array
//! strip, overlapping translucent quads) and then runs two strategies over the
//! same 60-frame loop:
//!
//! * `cached_static` — build the static layer once, composite it and draw the
//!   moving element each frame.
//! * `direct_static` — rebuild the full static layer every frame before the
//!   same composite and moving element.
//!
//! Only the per-frame rendering call is timed (`render_ns`); readback, hashing,
//! scene construction and the one-off cached build are excluded. The report is
//! generated from the observed run, never hand filled.

#[path = "../tests/common/sha256.rs"]
mod sha256;
#[path = "../tests/common/ui_scene.rs"]
mod ui_scene;

use lodolite_gles::Counters;
use std::fmt::Display;
use std::process::Command;

const WARMUP_RUNS: usize = 1;
const TIMED_RUNS: usize = 5;

// ---------------------------------------------------------------------------
// Small JSON helpers (no external dependency).
// ---------------------------------------------------------------------------

fn jstr(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn num<T: Display>(value: T) -> String {
    value.to_string()
}

fn json(fields: &[(&str, String)]) -> String {
    let mut out = String::from("{");
    for (index, (key, value)) in fields.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&jstr(key));
        out.push(':');
        out.push_str(value);
    }
    out.push('}');
    out
}

fn pretty(compact: &str) -> String {
    let mut out = String::with_capacity(compact.len() + compact.len() / 2);
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for ch in compact.chars() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            '{' | '[' => {
                out.push(ch);
                depth += 1;
                out.push('\n');
                for _ in 0..depth {
                    out.push_str("  ");
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                out.push('\n');
                for _ in 0..depth {
                    out.push_str("  ");
                }
                out.push(ch);
            }
            ',' => {
                out.push(',');
                out.push('\n');
                for _ in 0..depth {
                    out.push_str("  ");
                }
            }
            ':' => out.push_str(": "),
            other => out.push(other),
        }
    }
    out.push('\n');
    out
}

fn median(values: &[u128]) -> u128 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    if sorted.is_empty() {
        return 0;
    }
    sorted[sorted.len() / 2]
}

fn command_version(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| "unavailable".to_string())
}

fn hash_frame(pixels: &[u8]) -> String {
    sha256::hex(&sha256::sha256(pixels))
}

struct Run {
    run: u64,
    phase: &'static str,
    measured: ui_scene::StrategyRun,
}

impl Run {
    fn json(&self, strategy: &str) -> String {
        json(&[
            ("strategy", jstr(strategy)),
            ("run", num(self.run)),
            ("phase", jstr(self.phase)),
            ("render_ns", num(self.measured.render_ns)),
            ("frames", num(self.measured.frames)),
            (
                "final_frame_sha256",
                jstr(&hash_frame(&self.measured.final_frame)),
            ),
            ("counters", counters_json(&self.measured.counters)),
        ])
    }
}

fn counters_json(counters: &Counters) -> String {
    json(&[
        ("draws", num(counters.draws)),
        ("instances", num(0)),
        ("vertices", num(counters.vertices)),
        ("fragments", num(counters.fragments)),
        ("primitive_tests", num(counters.primitive_tests)),
        ("texture_samples", num(counters.texture_samples)),
        ("bytes_written", num(counters.bytes_written)),
        ("simulated_cycles", num(counters.simulated_cycles)),
    ])
}

fn checks_json(checks: &[ui_scene::Check]) -> String {
    let items: Vec<String> = checks
        .iter()
        .map(|check| {
            json(&[
                ("name", jstr(check.name)),
                ("x", num(check.x)),
                ("y", num(check.y)),
                (
                    "observed",
                    format!(
                        "[{}]",
                        check
                            .observed
                            .iter()
                            .map(|v| num(*v))
                            .collect::<Vec<_>>()
                            .join(",")
                    ),
                ),
                (
                    "expected",
                    format!(
                        "[{}]",
                        check
                            .expected
                            .iter()
                            .map(|v| num(*v))
                            .collect::<Vec<_>>()
                            .join(",")
                    ),
                ),
                ("tolerance", num(check.tolerance)),
                ("max_channel_error", num(max_error(check))),
                ("pass", check.pass().to_string()),
            ])
        })
        .collect();
    format!("[{}]", items.join(","))
}

fn max_error(check: &ui_scene::Check) -> u8 {
    check
        .observed
        .iter()
        .zip(check.expected.iter())
        .map(|(observed, expected)| observed.abs_diff(*expected))
        .max()
        .unwrap_or(0)
}

fn find_check<'a>(checks: &'a [ui_scene::Check], name: &str) -> &'a ui_scene::Check {
    checks
        .iter()
        .find(|check| check.name == name)
        .unwrap_or_else(|| panic!("missing probe {name}"))
}

#[allow(clippy::too_many_arguments)]
fn build_report(
    cached_runs: &[Run],
    direct_runs: &[Run],
    checks: &[ui_scene::Check],
    static_counters: &Counters,
    command: &str,
    argv: &[String],
) -> String {
    let cached_timed: Vec<u128> = cached_runs
        .iter()
        .filter(|run| run.phase == "timed")
        .map(|run| run.measured.render_ns)
        .collect();
    let direct_timed: Vec<u128> = direct_runs
        .iter()
        .filter(|run| run.phase == "timed")
        .map(|run| run.measured.render_ns)
        .collect();
    let cached_median = median(&cached_timed);
    let direct_median = median(&direct_timed);
    let cached_min = cached_timed.iter().copied().min().unwrap_or(0);
    let cached_max = cached_timed.iter().copied().max().unwrap_or(0);
    let direct_min = direct_timed.iter().copied().min().unwrap_or(0);
    let direct_max = direct_timed.iter().copied().max().unwrap_or(0);

    let cached_reference = cached_runs
        .iter()
        .find(|run| run.phase == "timed")
        .expect("cached timed run");
    let direct_reference = direct_runs
        .iter()
        .find(|run| run.phase == "timed")
        .expect("direct timed run");
    let cached_counters = cached_reference.measured.counters;
    let direct_counters = direct_reference.measured.counters;
    let frames = cached_reference.measured.frames;

    let draws_delta = direct_counters.draws as i128 - cached_counters.draws as i128;
    let cycles_delta =
        direct_counters.simulated_cycles as i128 - cached_counters.simulated_cycles as i128;
    let cached_per_frame = (cached_counters.draws / frames.max(1)) as i128;
    let direct_per_frame = (direct_counters.draws / frames.max(1)) as i128;
    let static_draws_per_frame = direct_per_frame - cached_per_frame;
    let parity = cached_reference.measured.final_frame == direct_reference.measured.final_frame;
    let parity_hash = hash_frame(&cached_reference.measured.final_frame);

    let cached_run_items: Vec<String> = cached_runs
        .iter()
        .map(|run| run.json("cached_static"))
        .collect();
    let direct_run_items: Vec<String> = direct_runs
        .iter()
        .map(|run| run.json("direct_static"))
        .collect();

    let srgb_fbo = find_check(checks, "srgb_encode_known_pixel");
    let srgb_decode = find_check(checks, "fbo_round_trip_decode");
    let blend = find_check(checks, "blend_overlap");
    let clip_out = find_check(checks, "stencil_clip_outside");
    let clip_in = find_check(checks, "stencil_clip_inside");
    let layer_checks: Vec<&ui_scene::Check> = checks
        .iter()
        .filter(|check| check.name.starts_with("array_layer_"))
        .collect();
    let layer_pass = layer_checks.iter().all(|check| check.pass());

    let notes: Vec<String> = [
        "render_ns times only the per-frame render call; readback, SHA-256, scene construction and strategy A's one-off cached build are excluded.",
        "Both strategies execute the same dynamic-element and composite commands; strategy B additionally rebuilds the identical static layer each frame.",
        "Final frames are compared byte for byte. No tolerance is needed for cached-vs-direct parity because both strategies submit the same static and dynamic commands.",
        "The +/-1 tolerance applies only to independent f64 sRGB/blend oracles, where the crate's no_std f32 transfer function may differ by one byte.",
        "The texture-array layers are sRGB, so layer bytes survive the sRGB attachment encode/decode round trip and can be probed directly.",
        "Instances reports 0: every draw in this workload is a non-instanced draw_arrays call.",
        "Host medians vary with machine load; rely on the deterministic counters for the cache win and re-run on the same host for timings.",
        "The full 60-frame parity test takes roughly 55 seconds in the default debug test profile at 1280x720, dominated by the per-fragment sRGB transfer; routine verification should use `cargo run --release -p lodolite-gles --example ui_composite`, which is the recorded evidence path.",
    ]
    .iter()
    .map(|note| jstr(note))
    .collect();

    let report = json(&[
        ("schema", jstr("lodolite-gles-m1b")),
        ("stage", jstr("M1b")),
        ("command", jstr(command)),
        (
            "argv",
            format!(
                "[{}]",
                argv.iter().map(|a| jstr(a)).collect::<Vec<_>>().join(",")
            ),
        ),
        (
            "verification_command",
            jstr("cargo run --release -p lodolite-gles --example ui_composite"),
        ),
        (
            "toolchain",
            json(&[
                ("rustc", jstr(&command_version("rustc", &["--version"]))),
                ("cargo", jstr(&command_version("cargo", &["--version"]))),
            ]),
        ),
        (
            "host",
            json(&[
                (
                    "platform",
                    jstr(&format!(
                        "{}-{}-{}",
                        std::env::consts::OS,
                        std::env::consts::ARCH,
                        std::env::consts::FAMILY
                    )),
                ),
                ("os", jstr(std::env::consts::OS)),
                ("arch", jstr(std::env::consts::ARCH)),
                ("family", jstr(std::env::consts::FAMILY)),
                ("uname", jstr(&command_version("uname", &["-a"]))),
            ]),
        ),
        (
            "fixture",
            json(&[
                ("path", jstr("poc/gles/tests/common/ui_scene.rs")),
                (
                    "sha256",
                    jstr(&sha256::hex(&sha256::sha256(include_bytes!(
                        "../tests/common/ui_scene.rs"
                    )))),
                ),
            ]),
        ),
        (
            "configuration",
            json(&[
                ("width", num(ui_scene::WIDTH)),
                ("height", num(ui_scene::HEIGHT)),
                ("frames", num(frames)),
                ("warmup_runs", num(WARMUP_RUNS)),
                ("timed_runs", num(TIMED_RUNS)),
                ("card", jstr(&format!(
                    "{}x{} at ({},{})",
                    ui_scene::CARD_W,
                    ui_scene::CARD_H,
                    ui_scene::CARD_X,
                    ui_scene::CARD_Y
                ))),
                ("portal", jstr(&format!(
                    "{}x{} at ({},{}), chamfer {}",
                    ui_scene::PORTAL_W,
                    ui_scene::PORTAL_H,
                    ui_scene::PORTAL_X,
                    ui_scene::PORTAL_Y,
                    ui_scene::CHAMFER
                ))),
                ("array_layers", num(ui_scene::ARRAY_LAYERS)),
                ("array_tile", jstr("16x16 Rgba8Srgb")),
                ("framebuffer_format", jstr("Rgba8Srgb offscreen -> Rgba8 default")),
                ("composite_filter", jstr("linear, 1:1 card-region blit")),
                ("blend", jstr("SrcAlpha/OneMinusSrcAlpha")),
                (
                    "tolerance",
                    jstr("0 for cached-vs-direct parity; +/-1 for f64 sRGB/blend oracles"),
                ),
            ]),
        ),
        (
            "strategies",
            json(&[
                (
                    "cached_static",
                    json(&[
                        ("median_render_ns", num(cached_median)),
                        ("min_render_ns", num(cached_min)),
                        ("max_render_ns", num(cached_max)),
                        ("counters", counters_json(&cached_counters)),
                        (
                            "draws_per_frame",
                            format!("{cached_per_frame}"),
                        ),
                        (
                            "final_frame_sha256",
                            jstr(&hash_frame(&cached_reference.measured.final_frame)),
                        ),
                        ("runs", format!("[{}]", cached_run_items.join(","))),
                    ]),
                ),
                (
                    "direct_static",
                    json(&[
                        ("median_render_ns", num(direct_median)),
                        ("min_render_ns", num(direct_min)),
                        ("max_render_ns", num(direct_max)),
                        ("counters", counters_json(&direct_counters)),
                        (
                            "draws_per_frame",
                            format!("{direct_per_frame}"),
                        ),
                        (
                            "final_frame_sha256",
                            jstr(&hash_frame(&direct_reference.measured.final_frame)),
                        ),
                        ("runs", format!("[{}]", direct_run_items.join(","))),
                    ]),
                ),
            ]),
        ),
        (
            "comparison",
            json(&[
                ("frames", num(frames)),
                ("cached_draws", num(cached_counters.draws)),
                ("direct_draws", num(direct_counters.draws)),
                ("draws_saved", {
                    if draws_delta >= 0 {
                        num(draws_delta as u128)
                    } else {
                        format!("-{}", draws_delta.unsigned_abs())
                    }
                }),
                ("cached_cycles", num(cached_counters.simulated_cycles)),
                ("direct_cycles", num(direct_counters.simulated_cycles)),
                ("cycles_saved", {
                    if cycles_delta >= 0 {
                        num(cycles_delta as u128)
                    } else {
                        format!("-{}", cycles_delta.unsigned_abs())
                    }
                }),
                ("cached_texture_samples", num(cached_counters.texture_samples)),
                ("direct_texture_samples", num(direct_counters.texture_samples)),
                ("cached_bytes_written", num(cached_counters.bytes_written)),
                ("direct_bytes_written", num(direct_counters.bytes_written)),
                ("final_frame_parity_exact", parity.to_string()),
                ("final_frame_sha256", jstr(&parity_hash)),
                (
                    "cache_win",
                    (cached_counters.draws < direct_counters.draws
                        && cached_counters.simulated_cycles < direct_counters.simulated_cycles)
                        .to_string(),
                ),
            ]),
        ),
        ("pixel_checks", checks_json(checks)),
        (
            "admission",
            json(&[
                (
                    "fbo",
                    json(&[
                        ("decision", jstr("adopted")),
                        ("workload", jstr("ui_composite")),
                        (
                            "evidence",
                            json(&[
                                ("render_target", jstr("offscreen Rgba8Srgb 1280x720")),
                                ("static_layer_draws", num(static_counters.draws)),
                                ("static_layer_texture_samples", num(static_counters.texture_samples)),
                                ("cached_draws_per_frame", format!("{cached_per_frame}")),
                                ("direct_draws_per_frame", format!("{direct_per_frame}")),
                                ("static_redraw_draws_per_frame", format!("{static_draws_per_frame}")),
                                ("draws_saved_over_60_frames", num(draws_delta.max(0) as u128)),
                                (
                                    "cycles_saved_over_60_frames",
                                    num(cycles_delta.max(0) as u128),
                                ),
                                ("final_frame_parity_exact", parity.to_string()),
                            ]),
                        ),
                        (
                            "rationale",
                            jstr("The portal card is rendered once into an offscreen sRGB texture and composited each frame; the measured loop saves the static-layer redraw draws and cycles while producing identical pixels."),
                        ),
                    ]),
                ),
                (
                    "texture_arrays",
                    json(&[
                        ("decision", jstr("adopted")),
                        ("workload", jstr("ui_composite")),
                        (
                            "evidence",
                            json(&[
                                ("layers", num(ui_scene::ARRAY_LAYERS)),
                                ("layer_size", jstr("16x16")),
                                ("format", jstr("Rgba8Srgb")),
                                ("layer_probe_pass", layer_pass.to_string()),
                                (
                                    "static_layer_texture_samples",
                                    num(static_counters.texture_samples),
                                ),
                                (
                                    "layer_probe_max_error",
                                    num(layer_checks
                                        .iter()
                                        .map(|check| max_error(check))
                                        .max()
                                        .unwrap_or(0)),
                                ),
                            ]),
                        ),
                        (
                            "rationale",
                            jstr("The strip draws four tiles, one per array layer, with a distinct layer byte probe for each; the static layer reports texture samples. This workload would need four separate textures without arrays."),
                        ),
                    ]),
                ),
                (
                    "srgb",
                    json(&[
                        ("decision", jstr("adopted")),
                        ("workload", jstr("ui_composite")),
                        (
                            "evidence",
                            json(&[
                                ("attachment_format", jstr("Rgba8Srgb")),
                                ("known_linear_value", jstr("0.5")),
                                ("encoded_byte", num(srgb_fbo.observed[0])),
                                ("expected_encoded_byte", num(srgb_fbo.expected[0])),
                                ("decoded_linear_byte", num(srgb_decode.observed[0])),
                                ("expected_decoded_byte", num(srgb_decode.expected[0])),
                                ("probe_pass", srgb_fbo.pass().to_string()),
                                ("decode_pass", srgb_decode.pass().to_string()),
                            ]),
                        ),
                        (
                            "rationale",
                            jstr("The static layer is stored in an sRGB attachment and decoded back through the linear default framebuffer; the measured 188/128 pair is the exact known transfer-function result."),
                        ),
                    ]),
                ),
                (
                    "blend",
                    json(&[
                        ("decision", jstr("adopted")),
                        ("workload", jstr("ui_composite")),
                        (
                            "evidence",
                            json(&[
                                ("equation", jstr("SrcAlpha / OneMinusSrcAlpha")),
                                ("elements", jstr("two overlapping translucent quads")),
                                ("probe", jstr("overlap centre")),
                                ("observed", format!("{:?}", blend.observed)),
                                ("expected", format!("{:?}", blend.expected)),
                                ("max_channel_error", num(max_error(blend))),
                                ("tolerance", num(blend.tolerance)),
                                ("probe_pass", blend.pass().to_string()),
                            ]),
                        ),
                        (
                            "rationale",
                            jstr("The overlap probe matches an independent f64 compositing oracle within one byte, including the intermediate sRGB quantisation."),
                        ),
                    ]),
                ),
                (
                    "stencil",
                    json(&[
                        ("decision", jstr("adopted")),
                        ("workload", jstr("ui_composite")),
                        (
                            "evidence",
                            json(&[
                                ("mask", jstr("rectangle minus four chamfer triangles")),
                                ("inside", format!("{:?}", clip_in.observed)),
                                ("outside", format!("{:?}", clip_out.observed)),
                                (
                                    "inside_expected",
                                    format!("{:?}", clip_in.expected),
                                ),
                                (
                                    "outside_expected",
                                    format!("{:?}", clip_out.expected),
                                ),
                                ("inside_pass", clip_in.pass().to_string()),
                                ("outside_pass", clip_out.pass().to_string()),
                            ]),
                        ),
                        (
                            "rationale",
                            jstr("Portal content is clipped to the stencil mask: an inside probe shows the content colour and an outside chamfer probe shows the underlying card panel."),
                        ),
                    ]),
                ),
            ]),
        ),
        ("notes", format!("[{}]", notes.join(","))),
    ]);

    pretty(&report)
}

// ---------------------------------------------------------------------------
// Entry point.
// ---------------------------------------------------------------------------

fn main() {
    if let Err(error) = run() {
        eprintln!("ui_composite: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let argv: Vec<String> = std::env::args().collect();
    let report_path = match argv.as_slice() {
        [_, flag, path] if flag == "--report" => Some(path.clone()),
        [_, flag] if flag == "--report" => {
            return Err("--report requires a path".to_string());
        }
        _ => None,
    };

    let mut cached_runs: Vec<Run> = Vec::new();
    let mut direct_runs: Vec<Run> = Vec::new();

    for index in 0..(WARMUP_RUNS + TIMED_RUNS) {
        let run_index = index as u64;
        let phase = if index < WARMUP_RUNS {
            "warmup"
        } else {
            "timed"
        };
        let cached = ui_scene::run_cached(ui_scene::FRAMES).map_err(|e| format!("{e:?}"))?;
        println!(
            "{}",
            Run {
                run: run_index,
                phase,
                measured: cached.clone()
            }
            .json("cached_static")
        );
        cached_runs.push(Run {
            run: run_index,
            phase,
            measured: cached,
        });

        let direct = ui_scene::run_direct(ui_scene::FRAMES).map_err(|e| format!("{e:?}"))?;
        println!(
            "{}",
            Run {
                run: run_index,
                phase,
                measured: direct.clone()
            }
            .json("direct_static")
        );
        direct_runs.push(Run {
            run: run_index,
            phase,
            measured: direct,
        });

        let cached_ref = &cached_runs.last().expect("cached run").measured;
        let direct_ref = &direct_runs.last().expect("direct run").measured;
        if cached_ref.final_frame != direct_ref.final_frame {
            return Err(format!("frame parity failed on run {run_index}"));
        }
        if !(cached_ref.counters.draws < direct_ref.counters.draws
            && cached_ref.counters.simulated_cycles < direct_ref.counters.simulated_cycles)
        {
            return Err(format!("cache win missing on run {run_index}"));
        }
    }

    let checks = ui_scene::static_probe_checks().map_err(|e| format!("{e:?}"))?;
    for check in &checks {
        if !check.pass() {
            return Err(format!(
                "pixel probe {} failed: observed {:?} expected {:?} tolerance {}",
                check.name, check.observed, check.expected, check.tolerance
            ));
        }
    }
    let static_counters = ui_scene::static_layer_counters().map_err(|e| format!("{e:?}"))?;

    let cached_median = median(
        &cached_runs
            .iter()
            .filter(|run| run.phase == "timed")
            .map(|run| run.measured.render_ns)
            .collect::<Vec<_>>(),
    );
    let direct_median = median(
        &direct_runs
            .iter()
            .filter(|run| run.phase == "timed")
            .map(|run| run.measured.render_ns)
            .collect::<Vec<_>>(),
    );

    println!(
        "{}",
        json(&[
            ("summary", jstr("m1b_ui_composite")),
            ("cached_static_median_render_ns", num(cached_median)),
            ("direct_static_median_render_ns", num(direct_median)),
            (
                "cached_draws",
                num(cached_runs
                    .iter()
                    .find(|run| run.phase == "timed")
                    .expect("cached timed")
                    .measured
                    .counters
                    .draws)
            ),
            (
                "direct_draws",
                num(direct_runs
                    .iter()
                    .find(|run| run.phase == "timed")
                    .expect("direct timed")
                    .measured
                    .counters
                    .draws)
            ),
            ("frames", num(ui_scene::FRAMES)),
            ("timed_runs", num(TIMED_RUNS)),
            ("warmup_runs", num(WARMUP_RUNS)),
        ])
    );

    if let Some(path) = report_path {
        let command = if path == "reports/gles-m1b.json" {
            "cargo run --release -p lodolite-gles --example ui_composite -- --report reports/gles-m1b.json"
                .to_string()
        } else {
            format!(
                "cargo run --release -p lodolite-gles --example ui_composite -- --report {path}"
            )
        };
        let report = build_report(
            &cached_runs,
            &direct_runs,
            &checks,
            &static_counters,
            &command,
            &argv,
        );
        std::fs::write(&path, report).map_err(|error| format!("write {path}: {error}"))?;
        eprintln!("wrote {path}");
    }

    Ok(())
}
