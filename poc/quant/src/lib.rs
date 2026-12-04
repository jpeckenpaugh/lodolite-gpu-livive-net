//! Tick-stepped Tiny 2.1 wq[0] on the pinned Lodolite array.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
use alloc::{rc::Rc, vec::Vec};
use lodolite::{BoundaryIn, ControlSignal, VirtualNpu, DIM};

pub const WIDTH: usize = 96;
pub const ROW_BYTES: usize = 4 + WIDTH;
pub const LAYER_BYTES: usize = WIDTH * ROW_BYTES;
pub const LAYER_OFFSET: usize = 12 + (97 + 128) * ROW_BYTES + WIDTH * 4;
const MODEL_BYTES: usize = 381_808;
const TILES_PER_AXIS: usize = WIDTH / DIM;
const TILES: usize = TILES_PER_AXIS * TILES_PER_AXIS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    ModelFormat,
    InvalidBatch,
    Busy,
    WrongLayer,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub model_imports: u64,
    pub model_import_bytes: u64,
    pub tile_loads: u64,
    pub weight_bytes: u64,
    pub compute_cycles: u64,
    pub total_cycles: u64,
    pub useful_macs: u64,
}

/// The active job, including partial sums and scaled, quantized inputs.
#[derive(Default, Clone)]
struct Job {
    activations: Vec<i8>,
    scales: Vec<f32>,
    output: Vec<i32>,
    tile: usize,
    tick: usize,
}

impl Job {
    fn active(&self) -> bool {
        !self.scales.is_empty() && self.tile < TILES
    }
}

/// In-memory checkpoint tied to an immutable projection. Core reconstruction
/// replays only the current tile prefix (at most batch size + 46 ticks).
pub struct Snapshot {
    layer: Rc<[u8]>,
    job: Job,
    stats: Stats,
}

pub struct Projection {
    layer: Rc<[u8]>,
    job: Job,
    stats: Stats,
    npu: VirtualNpu,
}

impl Projection {
    pub fn from_model(model: &[u8]) -> Result<Self, Error> {
        const HEADER: &[u8] = b"TNY2\x60\x00\x04\x00\x04\x00\x00\x01";
        if model.len() != MODEL_BYTES || !model.starts_with(HEADER) {
            return Err(Error::ModelFormat);
        }
        Self::from_layer(&model[LAYER_OFFSET..LAYER_OFFSET + LAYER_BYTES])
    }

    pub fn from_layer(layer: &[u8]) -> Result<Self, Error> {
        if layer.len() != LAYER_BYTES
            || layer.chunks_exact(ROW_BYTES).any(|r| {
                let s = f32::from_le_bytes(r[..4].try_into().unwrap());
                !s.is_finite() || s < 0.0
            })
        {
            return Err(Error::ModelFormat);
        }
        Ok(Self {
            layer: Rc::from(layer),
            job: Job::default(),
            stats: Stats {
                model_imports: 1,
                model_import_bytes: LAYER_BYTES as u64,
                ..Stats::default()
            },
            npu: VirtualNpu::new(),
        })
    }

    /// Start a new nonempty row-major batch and reset prior partial outputs.
    pub fn start(&mut self, inputs: &[f32]) -> Result<(), Error> {
        if self.job.active() {
            return Err(Error::Busy);
        }
        if inputs.is_empty() || inputs.len() % WIDTH != 0 || inputs.iter().any(|x| !x.is_finite()) {
            return Err(Error::InvalidBatch);
        }
        let job = &mut self.job;
        job.activations.resize(inputs.len(), 0);
        job.scales.clear();
        for (src, dst) in inputs
            .chunks_exact(WIDTH)
            .zip(job.activations.chunks_exact_mut(WIDTH))
        {
            let peak = src.iter().fold(1e-20_f32, |m, x| m.max(x.abs()));
            let factor = 127.0 / peak;
            for (&v, q) in src.iter().zip(dst) {
                let x = v * factor;
                *q = (if x < 0.0 { x - 0.5 } else { x + 0.5 }) as i8;
            }
            job.scales.push(peak / 127.0);
        }
        job.output.resize(inputs.len(), 0);
        job.output.fill(0);
        job.tile = 0;
        job.tick = 0;
        self.npu = VirtualNpu::new();
        Ok(())
    }

    pub fn output(&self) -> &[i32] {
        &self.job.output
    }
    pub fn stats(&self) -> Stats {
        self.stats
    }
    pub fn activation_scales(&self) -> &[f32] {
        &self.job.scales
    }
    pub fn output_scale(&self, column: usize) -> f32 {
        let start = column * ROW_BYTES;
        f32::from_le_bytes(self.layer[start..start + 4].try_into().unwrap())
    }

    /// Advance one simulated tick. Idle and completed sessions return true.
    pub fn step(&mut self) -> bool {
        if !self.job.active() {
            return true;
        }
        let tick = self.job.tick;
        let batch = self.job.scales.len();
        let n_base = (self.job.tile % TILES_PER_AXIS) * DIM;
        self.drive_array(tick);
        self.stats.total_cycles += 1;
        if tick < DIM {
            self.stats.weight_bytes += DIM as u64;
            if tick + 1 == DIM {
                self.stats.tile_loads += 1;
            }
        } else {
            self.stats.compute_cycles += 1;
            let compute_tick = tick - DIM;
            for (n, value) in self.npu.south_outputs().into_iter().enumerate() {
                if let Some(row) = compute_tick.checked_sub(DIM + n).filter(|&r| r < batch) {
                    self.job.output[row * WIDTH + n_base + n] += value;
                }
            }
        }
        self.job.tick += 1;
        if self.job.tick == batch + 3 * DIM - 1 {
            self.stats.useful_macs += (batch * DIM * DIM) as u64;
            self.job.tick = 0;
            self.job.tile += 1;
            // Every tile starts from known state, bounding snapshot recovery.
            self.npu = VirtualNpu::new();
        }
        !self.job.active()
    }

    fn drive_array(&mut self, tick: usize) {
        let k_base = self.job.tile / TILES_PER_AXIS * DIM;
        let n_base = self.job.tile % TILES_PER_AXIS * DIM;
        let mut input = BoundaryIn::default();
        if tick < DIM {
            let k = k_base + DIM - 1 - tick;
            for (n, w) in input.weight_north.iter_mut().enumerate() {
                *w = self.layer[(n_base + n) * ROW_BYTES + 4 + k] as i8;
            }
            self.npu.step(ControlSignal::LoadWeight, input);
        } else {
            let compute_tick = tick - DIM;
            for (k, a) in input.west.iter_mut().enumerate() {
                if let Some(row) = compute_tick
                    .checked_sub(k)
                    .filter(|&r| r < self.job.scales.len())
                {
                    *a = self.job.activations[row * WIDTH + k_base + k];
                }
            }
            self.npu.step(ControlSignal::Compute, input);
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            layer: Rc::clone(&self.layer),
            job: self.job.clone(),
            stats: self.stats,
        }
    }

    pub fn restore(&mut self, checkpoint: &Snapshot) -> Result<(), Error> {
        if !Rc::ptr_eq(&self.layer, &checkpoint.layer) && self.layer != checkpoint.layer {
            return Err(Error::WrongLayer);
        }
        self.job = checkpoint.job.clone();
        self.stats = checkpoint.stats;
        self.npu = VirtualNpu::new();
        for tick in 0..self.job.tick {
            self.drive_array(tick);
        }
        Ok(())
    }
}
