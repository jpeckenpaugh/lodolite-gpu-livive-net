//! Caller-backed RGBA8 raster device. Each observer replays the same commands
//! on its own device, so presenting one surface never consumes another's dirt.
#![no_std]
#![forbid(unsafe_code)]

mod checkers;
pub use checkers::Checkers;

pub const TILE: u32 = 16;

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub enum Error {
    InvalidDimensions,
    BufferLength,
    TimeReversed,
}

/// Half-open rectangle in pixels, with a signed top-left origin.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

fn surface_size(width: u32, height: u32) -> Result<usize, Error> {
    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
        return Err(Error::InvalidDimensions);
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(Error::InvalidDimensions)
}

/// Required tightly packed RGBA bytes and dirty-map bytes (one byte per tile).
pub fn buffer_sizes(width: u32, height: u32) -> Result<(usize, usize), Error> {
    let bytes = surface_size(width, height)?;
    let tiles = width.div_ceil(TILE) as usize * height.div_ceil(TILE) as usize;
    Ok((bytes, tiles))
}

#[derive(Clone)]
pub struct Raster<P, D> {
    width: u32,
    height: u32,
    tiles_per_row: usize,
    pixels: P,
    dirty: D,
    pixels_written: u64,
}

impl<P, D> Raster<P, D>
where
    P: AsRef<[u8]> + AsMut<[u8]>,
    D: AsRef<[u8]> + AsMut<[u8]>,
{
    /// Existing pixels are retained; only subsequent writes become dirty.
    pub fn new(width: u32, height: u32, pixels: P, mut dirty: D) -> Result<Self, Error> {
        let (bytes, tiles) = buffer_sizes(width, height)?;
        if pixels.as_ref().len() != bytes || dirty.as_ref().len() != tiles {
            return Err(Error::BufferLength);
        }
        dirty.as_mut().fill(0);
        Ok(Self {
            width,
            height,
            tiles_per_row: width.div_ceil(TILE) as usize,
            pixels,
            dirty,
            pixels_written: 0,
        })
    }

    pub fn pixels(&self) -> &[u8] {
        self.pixels.as_ref()
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn pixels_written(&self) -> u64 {
        self.pixels_written
    }

    /// Write clipped rows and mark precisely the intersecting tiles.
    pub fn fill_rect(&mut self, rect: Rect, color: [u8; 4]) {
        let x0 = i64::from(rect.x).max(0);
        let y0 = i64::from(rect.y).max(0);
        let x1 = (i64::from(rect.x) + i64::from(rect.width)).min(i64::from(self.width));
        let y1 = (i64::from(rect.y) + i64::from(rect.height)).min(i64::from(self.height));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let (x0, y0, x1, y1) = (x0 as usize, y0 as usize, x1 as usize, y1 as usize);
        for y in y0..y1 {
            let row = y * self.width as usize;
            for pixel in self.pixels.as_mut()[(row + x0) * 4..(row + x1) * 4]
                .as_chunks_mut::<4>()
                .0
            {
                pixel.copy_from_slice(&color);
            }
        }
        for ty in y0 / TILE as usize..=(y1 - 1) / TILE as usize {
            let row = ty * self.tiles_per_row;
            self.dirty.as_mut()[row + x0 / TILE as usize..=row + (x1 - 1) / TILE as usize].fill(1);
        }
        self.pixels_written += ((x1 - x0) * (y1 - y0)) as u64;
    }

    /// Copy from a distinct RGBA source. Clip both images, retaining the mapping
    /// from the source rectangle origin to (dst_x, dst_y). A four-byte color
    /// key skips exact matches without writing a pixel or dirtying a tile.
    #[allow(clippy::too_many_arguments)]
    pub fn blit(
        &mut self,
        src: &[u8],
        src_width: u32,
        src_height: u32,
        rect: Rect,
        dst_x: i32,
        dst_y: i32,
        key: Option<[u8; 4]>,
    ) -> Result<(), Error> {
        if surface_size(src_width, src_height)? != src.len() {
            return Err(Error::BufferLength);
        }
        let axis = |src: i32, dst: i32, len: u32, src_limit: u32, dst_limit: u32| {
            let (src, dst) = (i64::from(src), i64::from(dst));
            let start = 0.max(-src).max(-dst);
            let end = i64::from(len)
                .min(i64::from(src_limit) - src)
                .min(i64::from(dst_limit) - dst);
            start..end
        };
        let xs = axis(rect.x, dst_x, rect.width, src_width, self.width);
        let ys = axis(rect.y, dst_y, rect.height, src_height, self.height);
        if xs.is_empty() {
            return Ok(());
        }
        for dy in ys {
            let sy = (i64::from(rect.y) + dy) as usize;
            let y = (i64::from(dst_y) + dy) as usize;
            for dx in xs.clone() {
                let sx = (i64::from(rect.x) + dx) as usize;
                let si = (sy * src_width as usize + sx) * 4;
                let bytes = &src[si..si + 4];
                if key.as_ref().is_some_and(|color| bytes == color) {
                    continue;
                }
                let x = (i64::from(dst_x) + dx) as usize;
                let di = (y * self.width as usize + x) * 4;
                self.pixels.as_mut()[di..di + 4].copy_from_slice(bytes);
                self.dirty.as_mut()[y / TILE as usize * self.tiles_per_row + x / TILE as usize] = 1;
                self.pixels_written += 1;
            }
        }
        Ok(())
    }

    /// Visit each dirty tile in row-major order with a view of the full surface.
    /// A caller may copy any subset; the renderer itself copies zero bytes here.
    pub fn present(&mut self, mut visit: impl FnMut(Rect, &[u8])) -> usize {
        let mut count = 0;
        for (i, dirty) in self.dirty.as_mut().iter_mut().enumerate() {
            if *dirty == 0 {
                continue;
            }
            let x = (i % self.tiles_per_row) as u32 * TILE;
            let y = (i / self.tiles_per_row) as u32 * TILE;
            let rect = Rect {
                x: x as i32,
                y: y as i32,
                width: TILE.min(self.width - x),
                height: TILE.min(self.height - y),
            };
            visit(rect, self.pixels.as_ref());
            *dirty = 0;
            count += 1;
        }
        count
    }

    /// Copy a checkpoint (including pending dirty tiles) into independent
    /// caller-owned storage. The same operation restores a saved device.
    pub fn copy_state_into<Q, R>(&self, target: &mut Raster<Q, R>) -> Result<(), Error>
    where
        Q: AsRef<[u8]> + AsMut<[u8]>,
        R: AsRef<[u8]> + AsMut<[u8]>,
    {
        if self.dimensions() != target.dimensions() {
            return Err(Error::InvalidDimensions);
        }
        target.pixels.as_mut().copy_from_slice(self.pixels.as_ref());
        target.dirty.as_mut().copy_from_slice(self.dirty.as_ref());
        target.pixels_written = self.pixels_written;
        Ok(())
    }
}
