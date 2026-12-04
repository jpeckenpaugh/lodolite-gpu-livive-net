//! Single-session Wasm ABI. A caller must reacquire views after allocating calls.
use lodolite_quant::{Projection, Snapshot};
use lodolite_raster::{buffer_sizes, Checkers, Raster, Rect};
use std::cell::RefCell;

type Surface = Raster<Vec<u8>, Vec<u8>>;

#[derive(Default)]
struct Guest {
    transfer: Vec<u8>,
    inputs: Vec<f32>,
    projection: Option<Projection>,
    checkpoint: Option<Snapshot>,
    surface: Option<Surface>,
    trace: Checkers,
    frame_checkpoint: Option<(Surface, Checkers)>,
    regions: Vec<[u32; 4]>,
}

thread_local! { static GUEST: RefCell<Guest> = RefCell::new(Guest::default()); }

#[no_mangle]
pub extern "C" fn transfer_buffer(size: usize) -> *mut u8 {
    GUEST.with_borrow_mut(|g| {
        g.transfer.resize(size, 0);
        g.transfer.as_mut_ptr()
    })
}

#[no_mangle]
pub extern "C" fn projection_import() -> bool {
    GUEST.with_borrow_mut(|g| match Projection::from_layer(&g.transfer) {
        Ok(projection) => {
            g.projection = Some(projection);
            g.checkpoint = None;
            true
        }
        Err(_) => false,
    })
}

#[no_mangle]
pub extern "C" fn projection_inputs(values: usize) -> *mut f32 {
    GUEST.with_borrow_mut(|g| {
        g.inputs.resize(values, 0.0);
        g.inputs.as_mut_ptr()
    })
}

#[no_mangle]
pub extern "C" fn projection_start() -> bool {
    GUEST.with_borrow_mut(|g| {
        g.projection.as_mut().is_some_and(|p| p.start(&g.inputs).is_ok())
    })
}

#[no_mangle]
pub extern "C" fn projection_step() -> bool {
    GUEST.with_borrow_mut(|g| g.projection.as_mut().is_some_and(|p| p.step()))
}

#[no_mangle]
pub extern "C" fn projection_finish() -> bool {
    GUEST.with_borrow_mut(|g| {
        let Some(p) = &mut g.projection else { return false };
        while !p.step() {}
        true
    })
}

#[no_mangle]
pub extern "C" fn projection_output() -> *const i32 {
    GUEST.with_borrow(|g| g.projection.as_ref().map_or(std::ptr::null(), |p| p.output().as_ptr()))
}

#[no_mangle]
pub extern "C" fn projection_counter(index: u32) -> u64 {
    GUEST.with_borrow(|g| {
        let Some(p) = &g.projection else { return 0 };
        let s = p.stats();
        match index {
            0 => s.model_imports,
            1 => s.model_import_bytes,
            2 => s.tile_loads,
            3 => s.weight_bytes,
            4 => s.compute_cycles,
            5 => s.total_cycles,
            6 => s.useful_macs,
            _ => 0,
        }
    })
}

#[no_mangle]
pub extern "C" fn projection_save() -> bool {
    GUEST.with_borrow_mut(|g| {
        g.checkpoint = g.projection.as_ref().map(|p| p.snapshot());
        g.checkpoint.is_some()
    })
}

#[no_mangle]
pub extern "C" fn projection_restore() -> bool {
    GUEST.with_borrow_mut(|g| match (&mut g.projection, &g.checkpoint) {
        (Some(p), Some(snapshot)) => p.restore(snapshot).is_ok(),
        _ => false,
    })
}

#[no_mangle]
pub extern "C" fn raster_create(width: u32, height: u32) -> bool {
    GUEST.with_borrow_mut(|g| {
        let Ok((pixel_bytes, dirty_bytes)) = buffer_sizes(width, height) else { return false };
        let Ok(surface) = Raster::new(width, height, vec![0; pixel_bytes], vec![0; dirty_bytes])
            else { return false };
        g.surface = Some(surface);
        g.trace = Checkers::default();
        g.frame_checkpoint = None;
        g.regions.clear();
        true
    })
}

#[no_mangle]
pub extern "C" fn raster_fill(x: i32, y: i32, width: u32, height: u32, rgba: u32) -> bool {
    GUEST.with_borrow_mut(|g| {
        let Some(s) = &mut g.surface else { return false };
        s.fill_rect(Rect { x, y, width, height }, rgba.to_be_bytes());
        true
    })
}

#[no_mangle]
pub extern "C" fn raster_blit(sw: u32, sh: u32, x: i32, y: i32, width: u32, height: u32,
                             dx: i32, dy: i32, use_key: bool, key: u32) -> bool {
    GUEST.with_borrow_mut(|g| {
        let Some(s) = &mut g.surface else { return false };
        s.blit(&g.transfer, sw, sh, Rect { x, y, width, height }, dx, dy,
               use_key.then(|| key.to_be_bytes())).is_ok()
    })
}

#[no_mangle]
pub extern "C" fn raster_advance(tick: u32) -> bool {
    GUEST.with_borrow_mut(|g| g.surface.as_mut().is_some_and(|s| g.trace.advance_to(tick.into(), s).is_ok()))
}

#[no_mangle]
pub extern "C" fn raster_present() -> usize {
    GUEST.with_borrow_mut(|g| {
        g.regions.clear();
        let Some(s) = &mut g.surface else {return 0};
        s.present(|r, _| g.regions.push([r.x as u32, r.y as u32, r.width, r.height]))
    })
}

#[no_mangle]
pub extern "C" fn raster_regions() -> *const u32 {
    GUEST.with_borrow(|g| g.regions.as_ptr().cast())
}

#[no_mangle]
pub extern "C" fn raster_pixels() -> *const u8 {
    GUEST.with_borrow(|g| g.surface.as_ref().map_or(std::ptr::null(), |s| s.pixels().as_ptr()))
}

#[no_mangle]
pub extern "C" fn raster_pixels_written() -> u64 {
    GUEST.with_borrow(|g| g.surface.as_ref().map_or(0, |s| s.pixels_written()))
}

#[no_mangle]
pub extern "C" fn raster_save() -> bool {
    GUEST.with_borrow_mut(|g| {
        g.frame_checkpoint = g.surface.clone().map(|surface| (surface, g.trace));
        g.frame_checkpoint.is_some()
    })
}

#[no_mangle]
pub extern "C" fn raster_restore() -> bool {
    GUEST.with_borrow_mut(|g| {
        let Some((surface, trace)) = &g.frame_checkpoint else {return false};
        g.surface = Some(surface.clone());
        g.trace = *trace;
        g.regions.clear();
        true
    })
}
