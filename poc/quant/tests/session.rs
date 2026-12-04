use lodolite_quant::{Error, Projection, LAYER_BYTES, ROW_BYTES, WIDTH};

fn projection() -> Projection {
    let mut layer = vec![0; LAYER_BYTES];
    for (n, row) in layer.chunks_exact_mut(ROW_BYTES).enumerate() {
        row[..4].copy_from_slice(&1f32.to_le_bytes());
        for (k, byte) in row[4..].iter_mut().enumerate() {
            *byte = (n * 19 + k * 37) as u8;
        }
    }
    Projection::from_layer(&layer).unwrap()
}

#[test]
fn rejects_bad_inputs_without_altering_an_active_job() {
    let mut p = projection();
    assert!(matches!(
        Projection::from_model(&[]),
        Err(Error::ModelFormat)
    ));
    assert_eq!(p.start(&[]), Err(Error::InvalidBatch));
    assert_eq!(p.start(&[f32::NAN; WIDTH]), Err(Error::InvalidBatch));
    p.start(&[1.0; WIDTH]).unwrap();
    let stats = p.stats();
    assert_eq!(p.start(&[0.0; WIDTH]), Err(Error::Busy));
    assert_eq!(p.stats(), stats);
}

#[test]
fn every_tick_of_a_late_tile_replays_identically() {
    let x: Vec<_> = (0..WIDTH * 3).map(|i| (i as f32 - 130.0) / 47.0).collect();
    let mut p = projection();
    p.start(&x).unwrap();
    let ticks_per_tile = 3 + 47;
    for _ in 0..(35 * ticks_per_tile) {
        assert!(!p.step());
    }
    assert!(p.output().iter().any(|x| *x != 0));
    let mut other = projection();
    for _ in 0..ticks_per_tile {
        let saved = p.snapshot();
        let finished = p.step();
        other.restore(&saved).unwrap();
        assert_eq!(other.step(), finished);
        assert_eq!(p.stats(), other.stats());
        assert_eq!(p.output(), other.output());
    }
    assert_eq!(p.stats().total_cycles, 36 * ticks_per_tile);
    assert!(p.step());
    let snapshot = p.snapshot();
    p.start(&[0.0; WIDTH]).unwrap();
    p.restore(&snapshot).unwrap();
    assert!(p.step());
    assert_eq!(p.output(), other.output());
    assert_eq!(p.stats(), other.stats());
}

#[test]
fn restores_after_partial_output_through_completion() {
    let mut p = projection();
    let x = [1.5; WIDTH * 2];
    p.start(&x).unwrap();
    for _ in 0..(49 * 7 + 41) {
        p.step();
    }
    let mid = p.snapshot();
    let mut restored = projection();
    restored.restore(&mid).unwrap();
    while !p.step() {
        assert!(!restored.step());
    }
    assert!(restored.step());
    assert_eq!(restored.output(), p.output());
    assert_eq!(restored.stats(), p.stats());
    let wrong = Projection::from_layer(&vec![0; LAYER_BYTES])
        .unwrap()
        .snapshot();
    assert_eq!(p.restore(&wrong), Err(Error::WrongLayer));
}
