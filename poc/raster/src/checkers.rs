use crate::{Error, Raster, Rect, TILE};

const MOVES: [(u64, i32, i32); 3] = [(0, 2, 5), (20, 3, 4), (40, 4, 3)];
const SIDE: usize = TILE as usize;
const fn make_sprite() -> [u8; SIDE * SIDE * 4] {
    let mut sprite = [0; SIDE * SIDE * 4];
    let mut i = 0;
    while i < SIDE * SIDE {
        let x = (i % SIDE) as i32 * 2 - 15;
        let y = (i / SIDE) as i32 * 2 - 15;
        if x * x + y * y <= 100 {
            sprite[i * 4] = 0xc0;
            sprite[i * 4 + 1] = 0x30;
            sprite[i * 4 + 2] = 0x30;
            sprite[i * 4 + 3] = 255;
        }
        i += 1;
    }
    sprite
}
const SPRITE: [u8; SIDE * SIDE * 4] = make_sprite();

fn square(col: i32, row: i32) -> Rect {
    Rect {
        x: col * TILE as i32,
        y: row * TILE as i32,
        width: TILE,
        height: TILE,
    }
}
fn color(col: i32, row: i32) -> [u8; 4] {
    if (col + row) % 2 == 0 {
        [0xe0, 0xc0, 0x80, 255]
    } else {
        [0x60, 0x40, 0x20, 255]
    }
}

/// Cursor for the 600 ticks/second fixture. Save this with the raster state.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Checkers {
    tick: u64,
    next: usize,
}
impl Checkers {
    /// Apply all commands through tick (inclusive), before any observation.
    pub fn advance_to<P, D>(&mut self, tick: u64, raster: &mut Raster<P, D>) -> Result<(), Error>
    where
        P: AsRef<[u8]> + AsMut<[u8]>,
        D: AsRef<[u8]> + AsMut<[u8]>,
    {
        if tick < self.tick {
            return Err(Error::TimeReversed);
        }
        while self.next < MOVES.len() && MOVES[self.next].0 <= tick {
            if self.next == 0 {
                let (width, height) = raster.dimensions();
                raster.fill_rect(
                    Rect {
                        x: 0,
                        y: 0,
                        width,
                        height,
                    },
                    [16, 16, 16, 255],
                );
                for row in 0..8 {
                    for col in 0..8 {
                        raster.fill_rect(square(col, row), color(col, row));
                    }
                }
            } else {
                let (_, col, row) = MOVES[self.next - 1];
                raster.fill_rect(square(col, row), color(col, row));
            }
            let (_, col, row) = MOVES[self.next];
            let dest = square(col, row);
            raster.blit(
                &SPRITE,
                TILE,
                TILE,
                square(0, 0),
                dest.x,
                dest.y,
                Some([0; 4]),
            )?;
            self.next += 1;
        }
        self.tick = tick;
        Ok(())
    }
}
