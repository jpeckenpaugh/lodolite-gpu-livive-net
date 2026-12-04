use lodolite_raster::{buffer_sizes, Checkers, Error, Raster, Rect};
use std::{
    io::Write,
    process::{Command, Stdio},
};

type Device = Raster<Vec<u8>, Vec<u8>>;
fn device(w: u32, h: u32) -> Device {
    let (pixels, dirty) = buffer_sizes(w, h).unwrap();
    Raster::new(w, h, vec![0; pixels], vec![0; dirty]).unwrap()
}
fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}
fn present(r: &mut Device) -> Vec<(i32, i32)> {
    let mut dirty = vec![];
    assert_eq!(
        r.present(|t, pixels| {
            assert_eq!(pixels.len(), 1280 * 720 * 4);
            dirty.push((t.x / 16, t.y / 16));
        }),
        dirty.len()
    );
    dirty
}
fn check_frame(r: &Device, name: &str) {
    let mut proc=Command::new("python3")
        .args(["-c","import hashlib,json,sys; expected=json.load(open(sys.argv[1]))['rgba_frame_sha256'][sys.argv[2]]; actual=hashlib.sha256(sys.stdin.buffer.read()).hexdigest(); sys.exit(0 if actual==expected else f'{actual} != {expected}')",
            concat!(env!("CARGO_MANIFEST_DIR"),"/../../fixtures/checkers-replay.json"),name])
        .stdin(Stdio::piped()).spawn().unwrap();
    proc.stdin.take().unwrap().write_all(r.pixels()).unwrap();
    assert!(proc.wait().unwrap().success(), "fixture {name}");
}
#[test]
fn clipped_fills_and_boundary_tiles() {
    let mut r = device(17, 18);
    r.fill_rect(rect(-1, -1, 2, 2), [1, 2, 3, 4]);
    r.fill_rect(rect(16, 16, u32::MAX, u32::MAX), [5, 6, 7, 8]);
    r.fill_rect(rect(i32::MIN, i32::MAX, u32::MAX, u32::MAX), [9; 4]);
    r.fill_rect(rect(0, 0, 0, u32::MAX), [9; 4]);
    assert_eq!(r.pixels_written(), 3);
    for (i, p) in r.pixels().as_chunks::<4>().0.iter().enumerate() {
        let expected = if i == 0 {
            [1, 2, 3, 4]
        } else if i == 288 || i == 305 {
            [5, 6, 7, 8]
        } else {
            [0; 4]
        };
        assert_eq!(p, &expected);
    }
    let mut dirty = vec![];
    r.present(|t, _| dirty.push(t));
    assert_eq!(dirty, [rect(0, 0, 16, 16), rect(16, 16, 1, 2)]);
    assert_eq!(r.present(|_, _| panic!()), 0);
}
#[test]
fn blit_preserves_offsets_and_compares_all_rgba_bytes() {
    let mut r = device(4, 2);
    let src = [[1, 2, 3, 0], [1, 2, 3, 255], [2; 4], [3; 4]].concat();
    r.blit(&src, 4, 1, rect(-1, 0, 6, 1), -1, 1, Some([1, 2, 3, 0]))
        .unwrap();
    assert_eq!(
        &r.pixels()[16..],
        [[0; 4], [1, 2, 3, 255], [2; 4], [3; 4]].concat()
    );
    assert_eq!(r.pixels_written(), 3);
    r.present(|_, _| {});
    r.blit(&src, 4, 1, rect(0, 0, 1, 1), 0, 0, Some([1, 2, 3, 0]))
        .unwrap();
    r.blit(&src, 4, 1, rect(0, 0, u32::MAX, 0), 0, 0, None)
        .unwrap();
    assert_eq!(r.present(|_, _| panic!()), 0);
    assert_eq!(
        r.blit(&src[..4], 4, 1, rect(0, 0, 1, 1), 0, 0, None),
        Err(Error::BufferLength)
    );
    r.blit(&src, 4, 1, rect(1, 0, 3, 1), -1, 0, None).unwrap();
    assert_eq!(&r.pixels()[..8], &src[8..]);
}
#[test]
fn fast_cadence_matches_fixture_and_restores_pending_presentation() {
    let mut replay = Checkers::default();
    let mut r = device(1280, 720);
    replay.advance_to(0, &mut r).unwrap();
    check_frame(&r, "initial");
    assert_eq!(r.pixels_written(), 938064);
    let initial = present(&mut r);
    assert_eq!(
        initial,
        (0..45)
            .flat_map(|y| (0..80).map(move |x| (x, y)))
            .collect::<Vec<_>>()
    );
    replay.advance_to(10, &mut r).unwrap();
    assert!(present(&mut r).is_empty());
    replay.advance_to(20, &mut r).unwrap();
    check_frame(&r, "first_move");
    let mut saved = device(1280, 720);
    r.copy_state_into(&mut saved).unwrap();
    let mut saved_cursor = replay;
    for tick in (20..=600).step_by(10) {
        replay.advance_to(tick, &mut r).unwrap();
        saved_cursor.advance_to(tick, &mut saved).unwrap();
        let dirty = present(&mut r);
        let expected = match tick {
            20 => vec![(3, 4), (2, 5)],
            40 => vec![(4, 3), (3, 4)],
            _ => vec![],
        };
        assert_eq!(dirty, expected);
        assert_eq!(present(&mut saved), dirty);
        assert_eq!(r.pixels(), saved.pixels());
        assert_eq!(r.pixels_written(), saved.pixels_written());
        assert_eq!(replay, saved_cursor);
    }
    assert_eq!(r.pixels_written(), 938736);
    check_frame(&r, "second_move");
    assert_eq!(replay.advance_to(599, &mut r), Err(Error::TimeReversed));
}
#[test]
fn slow_and_default_observers_accumulate_dirty_tiles() {
    for interval in [60, 600] {
        let mut replay = Checkers::default();
        let mut r = device(1280, 720);
        replay.advance_to(0, &mut r).unwrap();
        assert_eq!(present(&mut r).len(), 3600);
        for tick in (interval..=600).step_by(interval as usize) {
            replay.advance_to(tick, &mut r).unwrap();
            if tick == interval {
                assert_eq!(present(&mut r), [(4, 3), (3, 4), (2, 5)]);
            } else {
                assert!(present(&mut r).is_empty());
            }
            check_frame(&r, "second_move");
        }
    }
}
