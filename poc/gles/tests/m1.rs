//! M1 gates: Checkers parity on both paths, stable GLES counters, and a
//! complete measurement report.
//!
//! The benchmark is included as a module so the test exercises exactly the
//! code path that produced `reports/gles-m1.json`.

#[path = "../examples/checkers_bench.rs"]
#[allow(dead_code)]
mod bench;

use std::fs;

const REPORT_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../reports/gles-m1.json");

fn assert_fixture_hashes(hashes: &bench::Hashes) {
    assert_eq!(hashes.tick_0, bench::EXPECTED_INITIAL, "tick 0 mismatch");
    assert_eq!(
        hashes.tick_20,
        bench::EXPECTED_FIRST_MOVE,
        "tick 20 mismatch"
    );
    assert_eq!(
        hashes.tick_40,
        bench::EXPECTED_SECOND_MOVE,
        "tick 40 mismatch"
    );
    assert_eq!(
        hashes.tick_600,
        bench::EXPECTED_SECOND_MOVE,
        "tick 600 mismatch"
    );
}

fn assert_timing_split(
    label: &str,
    elapsed_ns: u128,
    render_ns: u128,
    readback_ns: u128,
    hash_ns: u128,
) {
    assert!(render_ns > 0, "{label}: render_ns must be positive");
    assert!(readback_ns > 0, "{label}: readback_ns must be positive");
    assert!(hash_ns > 0, "{label}: hash_ns must be positive");
    assert!(
        render_ns + readback_ns <= elapsed_ns,
        "{label}: render_ns + readback_ns must fit inside elapsed_ns"
    );
    // Hashing runs after elapsed_ns is captured, so it is excluded from the
    // total; hash_ns is reported separately and remains measurable.
    const { assert!(!bench::ELAPSED_INCLUDES_HASH) };
}

#[test]
fn both_paths_match_checkers_fixture() {
    let raster = bench::run_raster().expect("raster replay");
    assert_fixture_hashes(&raster.hashes);
    assert_eq!(raster.frames_sampled, 61, "60 Hz sampling of 600 ticks");
    assert_eq!(raster.frames_hashed, 4, "four contract digests");
    assert_timing_split(
        "raster",
        raster.elapsed_ns,
        raster.render_ns,
        raster.readback_ns,
        raster.hash_ns,
    );

    let gles = bench::run_gles().expect("GLES replay");
    assert_fixture_hashes(&gles.hashes);
    assert_eq!(gles.frames_sampled, 61, "60 Hz sampling of 600 ticks");
    assert_eq!(gles.frames_hashed, 4, "four contract digests");
    assert_timing_split(
        "gles",
        gles.elapsed_ns,
        gles.render_ns,
        gles.readback_ns,
        gles.hash_ns,
    );
    assert_eq!(
        gles.readback_bytes,
        61 * 1280 * 720 * 4,
        "61 full-frame read_pixels copies"
    );

    // The two paths must agree byte for byte at every sampled contract tick.
    assert_eq!(raster.hashes, gles.hashes);
}

#[test]
fn gles_counters_are_stable_across_repeated_runs() {
    let first = bench::run_gles().expect("first GLES replay");
    let second = bench::run_gles().expect("second GLES replay");

    assert_eq!(first.hashes, second.hashes, "hashes must be deterministic");
    assert_eq!(first.counters, second.counters, "counters must be stable");
    assert_eq!(first.instances, second.instances, "instance count stable");
    assert_eq!(first.frames_sampled, second.frames_sampled);
    assert_eq!(first.frames_hashed, second.frames_hashed);

    // The scene is fixed: six draws, 414 vertices, no textures, one clear.
    assert_eq!(first.counters.draws, 6);
    assert_eq!(first.counters.vertices, 414);
    assert_eq!(first.counters.texture_samples, 0);
    assert_eq!(first.instances, 69);
    assert!(first.counters.fragments > 0);
    assert!(first.counters.bytes_written > 0);
    assert!(first.counters.simulated_cycles > 0);
}

#[test]
fn report_shape_is_complete() {
    let report = fs::read_to_string(REPORT_PATH)
        .unwrap_or_else(|error| panic!("read {REPORT_PATH}: {error}"));
    let report = report.trim();

    assert!(report.starts_with('{'), "report must be a JSON object");
    assert!(report.ends_with('}'), "report must be a JSON object");

    for key in [
        "\"schema\"",
        "\"stage\"",
        "\"command\"",
        "\"toolchain\"",
        "\"host\"",
        "\"fixture\"",
        "\"configuration\"",
        "\"paths\"",
        "\"per_path_median_ns\"",
        "\"per_path_render_median_ns\"",
        "\"per_path_readback_median_ns\"",
        "\"per_path_hash_median_ns\"",
        "\"draw_calls\"",
        "\"instances\"",
        "\"draw_calls_saved_vs_non_instanced\"",
        "\"non_instanced_equivalent_draws\"",
        "\"render_median_ratio_gles_over_raster\"",
        "\"elapsed_includes_hash\": false",
        "\"comparison\"",
        "\"admission\"",
    ] {
        assert!(report.contains(key), "report missing {key}");
    }

    for key in [
        "rustc",
        "cargo",
        "median_ns",
        "median_render_ns",
        "median_readback_ns",
        "median_hash_ns",
        "render_ns",
        "readback_ns",
        "hash_ns",
        "runs",
        "hashes",
        "readback_bytes",
    ] {
        assert!(
            report.contains(&format!("\"{key}\"")),
            "report missing {key}"
        );
    }

    for key in [
        "draws",
        "instances",
        "vertices",
        "fragments",
        "primitive_tests",
        "texture_samples",
        "bytes_written",
        "simulated_cycles",
        "pixels_written",
        "present_regions",
        "present_bytes",
    ] {
        assert!(
            report.contains(&format!("\"{key}\"")),
            "report missing counter {key}"
        );
    }

    let fixture = bench::run_gles().expect("GLES replay for report cross-check");
    for digest in [
        &fixture.hashes.tick_0,
        &fixture.hashes.tick_20,
        &fixture.hashes.tick_40,
        &fixture.hashes.tick_600,
    ] {
        assert!(
            report.contains(digest),
            "report does not contain observed digest {digest}"
        );
    }
    assert!(report.contains(bench::EXPECTED_INITIAL));
    assert!(report.contains(bench::EXPECTED_FIRST_MOVE));
    assert!(report.contains(bench::EXPECTED_SECOND_MOVE));

    for feature in [
        "instancing",
        "fbo",
        "texture_arrays",
        "srgb",
        "blend",
        "stencil",
    ] {
        assert!(
            report.contains(&format!("\"{feature}\"")),
            "report missing feature admission {feature}"
        );
    }
    assert!(report.contains("\"adopted\""));
    assert!(report.contains("\"deferred\""));
}
