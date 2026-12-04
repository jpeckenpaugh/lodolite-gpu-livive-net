//! Export raw pixels and driver observations for independent Python checks.
use lodolite_raster::{buffer_sizes, Checkers, Raster};
use std::{env, fs, path::Path};

type Surface = Raster<Vec<u8>, Vec<u8>>;
fn blank() -> Surface {
    let (pixels, dirty) = buffer_sizes(1280, 720).unwrap();
    Raster::new(1280, 720, vec![0; pixels], vec![0; dirty]).unwrap()
}
fn present(raster: &mut Surface, dir: &Path, stream: &str, tick: u64) {
    let mut tiles = Vec::new();
    raster.present(|rect, _| {
        tiles.push([rect.x, rect.y, rect.width as i32, rect.height as i32]);
    });
    let file = format!("{stream}-{tick}.rgba");
    fs::write(dir.join(&file), raster.pixels()).unwrap();
    println!(
        "{{\"stream\":\"{stream}\",\"tick\":{tick},\"file\":\"{file}\",\"dirty\":{tiles:?},\"pixels_written\":{}}}",
        raster.pixels_written()
    );
}
fn main() {
    let dir = env::args_os().nth(1).unwrap();
    let dir = Path::new(&dir);
    for (stream, ticks) in [
        ("60hz", &[0, 10, 20, 30, 40, 60, 600][..]),
        ("10hz", &[0, 60, 600][..]),
        ("1hz", &[0, 600][..]),
    ] {
        let mut r = blank();
        let mut cursor = Checkers::default();
        let mut restored = None;
        for &tick in ticks {
            cursor.advance_to(tick, &mut r).unwrap();
            if stream == "60hz" && tick == 20 {
                let mut saved = blank();
                r.copy_state_into(&mut saved).unwrap();
                restored = Some((cursor, saved));
            }
            present(&mut r, dir, stream, tick);
            if let Some((restored_cursor, saved)) = &mut restored {
                restored_cursor.advance_to(tick, saved).unwrap();
                present(saved, dir, "restored", tick);
            }
        }
    }
}
