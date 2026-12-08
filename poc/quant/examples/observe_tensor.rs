//! Native observation adapter. The Python verifier supplies inputs and judges outputs.
use lodolite_quant::{Projection, WIDTH};
use std::{env, fs};

fn observe(name: &str, p: &Projection, steps: usize) {
    let s = p.stats();
    println!(
        concat!(
            "{{\"case\":\"{}\",\"steps\":{},\"imports\":{},\"tile_loads\":{},",
            "\"weight_bytes\":{},\"compute_cycles\":{},\"cycles\":{},\"output\":{:?}}}"
        ),
        name,
        steps,
        s.model_imports,
        s.tile_loads,
        s.weight_bytes,
        s.compute_cycles,
        s.total_cycles,
        p.output()
    );
}

fn finish(p: &mut Projection) -> usize {
    for steps in 1..=10000 {
        if p.step() {
            return steps;
        }
    }
    panic!("projection did not finish within 10000 steps");
}

fn main() {
    let args: Vec<_> = env::args_os().collect();
    let model = fs::read(&args[1]).unwrap();
    let raw = fs::read(&args[2]).unwrap();
    let input: Vec<f32> = raw
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    let mut session = Projection::from_model(&model).unwrap();
    for pass in 1..=2 {
        session.start(&input).unwrap();
        let steps = finish(&mut session);
        observe(&format!("batch-{pass}"), &session, steps);
    }
    for (i, row) in input.chunks_exact(WIDTH).enumerate() {
        let mut single = Projection::from_model(&model).unwrap();
        single.start(row).unwrap();
        let steps = finish(&mut single);
        observe(&format!("single-{i}"), &single, steps);
    }
    for tick in [7, 389] {
        let mut original = Projection::from_model(&model).unwrap();
        original.start(&input).unwrap();
        for _ in 0..tick {
            original.step();
        }
        observe(&format!("checkpoint-{tick}"), &original, tick);
        let snapshot = original.snapshot();
        let mut restored = Projection::from_model(&model).unwrap();
        restored.restore(&snapshot).unwrap();
        let steps = finish(&mut restored);
        observe(&format!("restored-{tick}"), &restored, steps);
    }
}
