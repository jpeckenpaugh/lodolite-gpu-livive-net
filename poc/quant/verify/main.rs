//! External-input native gate. verify.py builds this against the selected Tiny workspace.
use lodolite_quant::{Projection, Stats, WIDTH};
use std::{env, fs, path::Path};
use tiny_core::{format::ModelWeights, math};

fn check_stats(before: Stats, after: Stats, batch: usize) {
    let m = batch as u64;
    assert_eq!(after.model_imports, 1);
    assert_eq!(after.model_import_bytes, 9600);
    assert_eq!(after.tile_loads - before.tile_loads, 36);
    assert_eq!(after.weight_bytes - before.weight_bytes, 9216);
    assert_eq!(after.total_cycles - before.total_cycles, 36 * (m + 47));
    assert_eq!(after.compute_cycles - before.compute_cycles, 36 * (m + 31));
    assert_eq!(after.useful_macs - before.useful_macs, m * 96 * 96);
}

fn main() {
    let args: Vec<_> = env::args_os().collect();
    let model = fs::read(&args[1]).unwrap();
    let out = Path::new(&args[2]);
    let weights = ModelWeights::from_bytes(&model).unwrap();
    let layer = &weights.layers[0].wq;
    let zero = [0.0; WIDTH];
    let mut unit = zero;
    unit[0] = 1.0;
    let alternate = std::array::from_fn(|k| if k % 2 == 0 { 1.0 } else { -1.0 });
    // Non-grid values exercise activation quantization error beyond the pinned fixtures.
    let ramp = std::array::from_fn(|k| ((k * 31 % 79) as f32 - 37.0) / 29.0);
    let inputs = [zero, unit, alternate, ramp];
    let mut expected = Vec::new();
    let mut max_err = 0.0_f64;
    let mut sum_sq = 0.0;
    let mut p = Projection::from_model(&model).unwrap();
    for (index, row) in inputs.iter().enumerate() {
        let mut q = [0_i8; WIDTH];
        let scale = math::quantize_row(row, &mut q);
        let mut float = [0.0; WIDTH];
        math::matvec(layer, row, &mut float);
        let dots: Vec<i32> = (0..WIDTH)
            .map(|n| {
                layer
                    .row_bytes(n)
                    .iter()
                    .zip(q)
                    .map(|(&w, a)| i32::from(w as i8) * i32::from(a))
                    .sum()
            })
            .collect();
        p.start(row).unwrap();
        while !p.step() {}
        assert_eq!(p.output(), dots.as_slice());
        assert_eq!(p.activation_scales(), &[scale]);
        for n in 0..WIDTH {
            assert_eq!(p.output_scale(n), layer.row_scale(n));
            let err = f64::from(dots[n] as f32 * scale * p.output_scale(n)) - f64::from(float[n]);
            max_err = max_err.max(err.abs());
            sum_sq += err * err;
        }
        if index < 3 {
            let name = ["zero", "unit", "alternating"][index];
            let bytes: Vec<u8> = p.output().iter().flat_map(|x| x.to_le_bytes()).collect();
            fs::write(out.join(name), bytes).unwrap();
        }
        expected.push(dots);
    }
    println!("Tiny Rust matvec over 4 rows (three fixtures plus ramp), max_abs_error={max_err:.9}, rms_error={:.9}", (sum_sq/(WIDTH*4) as f64).sqrt());
    println!("batch,total_cycles,cycles_per_vector,compute_util_pct,load_inclusive_util_pct,imports_two_submissions,tile_loads_two_submissions,array_weight_bytes_two_submissions");
    for batch in [1, 2, 7, 16, 17, 128] {
        let mut p = Projection::from_model(&model).unwrap();
        let rows: Vec<f32> = (0..batch).flat_map(|r| inputs[r % 4]).collect();
        for _ in 0..2 {
            let before = p.stats();
            p.start(&rows).unwrap();
            while !p.step() {}
            for (r, row) in p.output().chunks_exact(WIDTH).enumerate() {
                assert_eq!(row, &expected[r % 4]);
            }
            check_stats(before, p.stats(), batch);
        }
        let s = p.stats();
        println!(
            "{batch},{},{:.4},{:.4},{:.4},{},{},{}",
            s.total_cycles / 2,
            s.total_cycles as f64 / (2 * batch) as f64,
            s.useful_macs as f64 * 100.0 / (256 * s.compute_cycles) as f64,
            s.useful_macs as f64 * 100.0 / (256 * s.total_cycles) as f64,
            s.model_imports,
            s.tile_loads,
            s.weight_bytes
        );
    }
}
