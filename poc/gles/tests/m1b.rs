//! M1b gates for the UI-layer composite workload.
//!
//! Every assertion probes the rendered pixels or the measured counters; none
//! merely re-reads a value the workload already asserted. The independent
//! oracles use f64 sRGB/blend maths, not the crate's f32 transfer function.

#[path = "common/ui_scene.rs"]
mod ui_scene;

use ui_scene::*;

fn check<'a>(checks: &'a [Check], name: &str) -> &'a Check {
    checks
        .iter()
        .find(|check| check.name == name)
        .unwrap_or_else(|| panic!("missing probe {name}"))
}

#[test]
fn fbo_round_trip_and_srgb_transfer() {
    let checks = static_probe_checks().expect("render static layer");
    let encode = check(&checks, "srgb_encode_known_pixel");
    let decode = check(&checks, "fbo_round_trip_decode");
    let content = check(&checks, "fbo_round_trip_content");

    for probe in [encode, decode, content] {
        assert!(
            probe.pass(),
            "{}: observed {:?} expected {:?} tolerance {}",
            probe.name,
            probe.observed,
            probe.expected,
            probe.tolerance
        );
    }

    // Linear 0.5 must encode to 188 in the sRGB attachment and decode back to
    // the linear byte 128 when sampled into the default framebuffer.
    assert_eq!(encode.observed, [188, 188, 188, 255]);
    assert_eq!(decode.observed, [128, 128, 128, 255]);
    assert_ne!(encode.observed, decode.observed, "sRGB path is not a no-op");
}

#[test]
fn texture_array_layers_render_distinct_content() {
    let checks = static_probe_checks().expect("render static layer");
    let mut observed = Vec::new();
    for layer in 0..ARRAY_LAYERS {
        let probe = check(&checks, &format!("array_layer_{layer}"));
        assert!(
            probe.pass(),
            "{}: observed {:?} expected {:?}",
            probe.name,
            probe.observed,
            probe.expected
        );
        observed.push(probe.observed);
    }

    // Each tile must carry its own layer colour, not a shared default layer.
    for i in 0..observed.len() {
        for j in (i + 1)..observed.len() {
            assert_ne!(
                observed[i], observed[j],
                "layers {i} and {j} rendered identical content"
            );
        }
    }
    // The four layer colours are mutually distinguishable on every channel.
    for (index, pixels) in observed.iter().enumerate() {
        let expected = ARRAY_COLORS[index];
        assert!(pixels[0].abs_diff(expected[0]) <= 1);
        assert!(pixels[1].abs_diff(expected[1]) <= 1);
        assert!(pixels[2].abs_diff(expected[2]) <= 1);
    }
}

#[test]
fn stencil_clips_portal_corners() {
    let checks = static_probe_checks().expect("render static layer");
    let inside = check(&checks, "stencil_clip_inside");
    let outside = check(&checks, "stencil_clip_outside");

    assert!(inside.pass(), "inside probe {:?}", inside.observed);
    assert!(outside.pass(), "outside probe {:?}", outside.observed);

    // The chamfered corner must show the card panel, not the portal content.
    assert_ne!(
        inside.observed, outside.observed,
        "stencil mask did not change the corner pixel"
    );
    assert_eq!(outside.observed, expected_srgb(CARD_COLOR));
    assert_eq!(inside.observed, expected_srgb(CONTENT_COLOR));
}

#[test]
fn blend_matches_independent_compositing_oracle() {
    let checks = static_probe_checks().expect("render static layer");
    let blend = check(&checks, "blend_overlap");

    assert!(
        blend.pass(),
        "blend: observed {:?} expected {:?} tolerance {}",
        blend.observed,
        blend.expected,
        blend.tolerance
    );

    // The blended result must differ from both translucent sources and from
    // the opaque backdrop; an unchanged pixel would not prove blending.
    let backdrop = expected_srgb(CONTENT_COLOR);
    let source_a = expected_srgb(BLEND_A_COLOR);
    let source_b = expected_srgb(BLEND_B_COLOR);
    assert_ne!(blend.observed, backdrop);
    assert_ne!(blend.observed, source_a);
    assert_ne!(blend.observed, source_b);
}

#[test]
fn cached_strategy_matches_direct_and_saves_draws_and_cycles() {
    let cached = run_cached(FRAMES).expect("cached strategy");
    let direct = run_direct(FRAMES).expect("direct strategy");

    assert_eq!(cached.frames, FRAMES);
    assert_eq!(direct.frames, FRAMES);

    // Both strategies submit the same dynamic element and composite, so the
    // final frames must be byte-identical with no tolerance.
    assert_eq!(
        cached.final_frame, direct.final_frame,
        "cached and direct strategies diverged"
    );

    // A does one composite blit plus one dynamic draw per frame.
    assert_eq!(cached.counters.draws, 2 * FRAMES);
    assert!(
        direct.counters.draws > cached.counters.draws,
        "direct draws {} <= cached draws {}",
        direct.counters.draws,
        cached.counters.draws
    );
    assert!(
        direct.counters.simulated_cycles > cached.counters.simulated_cycles,
        "direct cycles {} <= cached cycles {}",
        direct.counters.simulated_cycles,
        cached.counters.simulated_cycles
    );

    // The cache only skips work if the static layer actually costs draws and
    // texture samples, and if the array strip is sampled every rebuild.
    assert!(cached.counters.texture_samples > 0);
    assert!(direct.counters.texture_samples > cached.counters.texture_samples);

    // The moving element is present in the final frame of both strategies.
    let (x, y, w, h) = dynamic_rect(FRAMES - 1);
    let expected = [
        (DYNAMIC_COLOR[0] * 255.0 + 0.5) as u8,
        (DYNAMIC_COLOR[1] * 255.0 + 0.5) as u8,
        (DYNAMIC_COLOR[2] * 255.0 + 0.5) as u8,
        255,
    ];
    for frame in [&cached.final_frame, &direct.final_frame] {
        let pixel = pixel_at(frame, x + w / 2, y + h / 2);
        assert_eq!(pixel, expected, "dynamic element missing from final frame");
    }
}
