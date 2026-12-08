//! Checkers parity with `fixtures/checkers-replay.json`.
//!
//! The fixture file is the oracle: hashes are read at test time rather than
//! only compared with constants baked into this test.

#[path = "common/sha256.rs"]
mod sha256;
#[path = "common/checkers_render.rs"]
mod checkers_render;

use std::fs;

use checkers_render::{
    render_fixture, EXPECTED_FIRST_MOVE, EXPECTED_INITIAL, EXPECTED_SECOND_MOVE,
};

/// Extract one `rgba_frame_sha256` value from the fixture JSON. This is a
/// deliberately tiny key lookup, not a general JSON parser.
fn fixture_hash(section: &str, key: &str) -> String {
    let needle = format!("\"{key}\"");
    let start = section
        .find(&needle)
        .unwrap_or_else(|| panic!("fixture is missing hash key {key}"));
    let after_key = &section[start + needle.len()..];
    let colon = after_key
        .find(':')
        .unwrap_or_else(|| panic!("fixture hash key {key} has no colon"));
    let after_colon = &after_key[colon..];
    let open_quote = after_colon
        .find('"')
        .unwrap_or_else(|| panic!("fixture hash key {key} has no string value"));
    let value = &after_colon[open_quote + 1..];
    let close_quote = value
        .find('"')
        .unwrap_or_else(|| panic!("fixture hash key {key} is unterminated"));
    value[..close_quote].to_string()
}

fn fixture_hashes() -> (String, String, String) {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../fixtures/checkers-replay.json"
    );
    let json = fs::read_to_string(path).expect("read checkers fixture");
    let section_start = json
        .find("\"rgba_frame_sha256\"")
        .expect("fixture has rgba_frame_sha256");
    let section = &json[section_start..];
    (
        fixture_hash(section, "initial"),
        fixture_hash(section, "first_move"),
        fixture_hash(section, "second_move"),
    )
}

#[test]
fn checkers_frame_hashes_match_fixture() {
    let frames = render_fixture().expect("render fixture");
    let (fixture_initial, fixture_first_move, fixture_second_move) = fixture_hashes();

    assert_eq!(
        sha256::hex(&frames.initial),
        fixture_initial,
        "initial frame differs from fixture"
    );
    assert_eq!(
        sha256::hex(&frames.first_move),
        fixture_first_move,
        "first move frame differs from fixture"
    );
    assert_eq!(
        sha256::hex(&frames.second_move),
        fixture_second_move,
        "second move frame differs from fixture"
    );

    // The shared example still pins these constants; keep them in sync with
    // the fixture so drift in either place is caught.
    assert_eq!(fixture_initial, EXPECTED_INITIAL);
    assert_eq!(fixture_first_move, EXPECTED_FIRST_MOVE);
    assert_eq!(fixture_second_move, EXPECTED_SECOND_MOVE);

    // Intentionally the same buffer: the replay issues no commands between
    // tick 40 and tick 600, so the tick-600 sample must still equal tick 40.
    assert_eq!(frames.tick_600, frames.second_move);
    assert_eq!(
        sha256::hex(&frames.tick_600),
        fixture_second_move,
        "tick 600 must remain the second-move frame"
    );
}
