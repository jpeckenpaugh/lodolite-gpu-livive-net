//! Render the Checkers fixture through the GLES profile and print the three
//! frame digests, failing if any differs from `fixtures/checkers-replay.json`.

#[path = "../tests/common/sha256.rs"]
mod sha256;
#[path = "../tests/common/checkers_render.rs"]
mod checkers_render;

use checkers_render::{
    render_fixture, EXPECTED_FIRST_MOVE, EXPECTED_INITIAL, EXPECTED_SECOND_MOVE,
};

fn main() {
    let frames = render_fixture().expect("render fixture");
    let initial = sha256::hex(&frames.initial);
    let first_move = sha256::hex(&frames.first_move);
    let second_move = sha256::hex(&frames.second_move);
    let tick_600 = sha256::hex(&frames.tick_600);

    println!("initial     {initial}");
    println!("first_move  {first_move}");
    println!("second_move {second_move}");
    println!("tick_600    {tick_600}");

    assert_eq!(initial, EXPECTED_INITIAL, "initial frame mismatch");
    assert_eq!(first_move, EXPECTED_FIRST_MOVE, "first move frame mismatch");
    assert_eq!(
        second_move, EXPECTED_SECOND_MOVE,
        "second move frame mismatch"
    );
    assert_eq!(tick_600, EXPECTED_SECOND_MOVE, "tick 600 frame mismatch");
    println!("checkers parity: PASS");
}
