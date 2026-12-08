//! M2 compute acceptance gates: exact scalar-reference parity, barrier phase
//! ordering, bounds/error handling, deterministic dispatch order and
//! snapshot/restore between dispatches.

use lodolite_gles::compute::{
    ComputeCounters, ComputeProgram, ComputeUniforms, LOCAL_SIZE, MAX_STORAGE_BYTES,
};
use lodolite_gles::{Attachment, BufferId, Context, Error, Format};

const IDENTITY: [i32; 9] = [0, 0, 0, 0, 1, 0, 0, 0, 0];

fn channel(pixel: u32, channel: usize) -> u32 {
    (pixel >> (24 - channel * 8)) & 0xff
}

fn pack(r: u32, g: u32, b: u32, a: u32) -> u32 {
    (r << 24) | (g << 16) | (b << 8) | a
}

fn expected_pixel(x: u32, y: u32) -> u32 {
    let r = (x * 37 + y * 11 + 3) % 256;
    let g = (x * 5 + y * 53 + 17) % 256;
    let b = (x * 97 + y * 7 + 41) % 256;
    let a = (x * 13 + y * 29 + 9) % 256;
    pack(r, g, b, a)
}

fn image(width: u32, height: u32) -> Vec<u32> {
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        for x in 0..width {
            pixels.push(expected_pixel(x, y));
        }
    }
    pixels
}

fn upload(ctx: &mut Context, buffer: BufferId, pixels: &[u32]) -> Result<(), Error> {
    for (index, &value) in pixels.iter().enumerate() {
        ctx.storage_write_u32(buffer, index as u32, value)?;
    }
    Ok(())
}

fn download(ctx: &Context, buffer: BufferId, count: usize) -> Result<Vec<u32>, Error> {
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        out.push(ctx.storage_read_u32(buffer, index as u32)?);
    }
    Ok(out)
}

fn convolve_reference(
    input: &[u32],
    width: u32,
    height: u32,
    kernel: [i32; 9],
    divisor: i32,
    bias: i32,
) -> Vec<u32> {
    let mut output = vec![0u32; input.len()];
    for y in 0..height as i32 {
        for x in 0..width as i32 {
            let mut sums = [0i64; 3];
            for ky in -1..=1 {
                for kx in -1..=1 {
                    let sx = (x + kx).clamp(0, width as i32 - 1) as u32;
                    let sy = (y + ky).clamp(0, height as i32 - 1) as u32;
                    let sample = input[(sy * width + sx) as usize];
                    let weight = kernel[((ky + 1) * 3 + (kx + 1)) as usize] as i64;
                    for (slot, sum) in sums.iter_mut().enumerate() {
                        *sum += weight * channel(sample, slot) as i64;
                    }
                }
            }
            let mut channels = [0u32; 3];
            for (slot, sum) in sums.iter().enumerate() {
                channels[slot] = ((sum + bias as i64) / divisor as i64).clamp(0, 255) as u32;
            }
            let centre = input[(y as u32 * width + x as u32) as usize];
            output[(y as u32 * width + x as u32) as usize] =
                pack(channels[0], channels[1], channels[2], channel(centre, 3));
        }
    }
    output
}

fn normalize_reference(input: &[u32], width: u32, height: u32) -> Vec<u32> {
    let mut minima = [255u32; 3];
    let mut maxima = [0u32; 3];
    for &pixel in input {
        for slot in 0..3 {
            let value = channel(pixel, slot);
            minima[slot] = minima[slot].min(value);
            maxima[slot] = maxima[slot].max(value);
        }
    }
    let mut output = vec![0u32; input.len()];
    for (index, &pixel) in input.iter().enumerate() {
        let _ = (width, height);
        let mut channels = [0u32; 3];
        for (slot, out) in channels.iter_mut().enumerate() {
            *out = if maxima[slot] > minima[slot] {
                ((channel(pixel, slot) - minima[slot]) * 255) / (maxima[slot] - minima[slot])
            } else {
                0
            };
        }
        output[index] = pack(channels[0], channels[1], channels[2], channel(pixel, 3));
    }
    output
}

fn groups_for(width: u32, height: u32) -> [u32; 3] {
    [
        width.div_ceil(LOCAL_SIZE[0]),
        height.div_ceil(LOCAL_SIZE[1]),
        1,
    ]
}

#[test]
fn convolve3x3_matches_integer_scalar_reference() {
    let (width, height) = (5u32, 4u32);
    let count = (width * height) as usize;
    let input = image(width, height);
    let kernel = [1, 2, 1, 0, 0, 0, -1, -2, -1];
    let (divisor, bias) = (3, -7);
    let expected = convolve_reference(&input, width, height, kernel, divisor, bias);

    let mut ctx = Context::new(8, 8).unwrap();
    let source = ctx.create_storage_buffer(count * 4).unwrap();
    let destination = ctx.create_storage_buffer(count * 4).unwrap();
    upload(&mut ctx, source, &input).unwrap();
    ctx.bind_storage_buffer(0, source).unwrap();
    ctx.bind_storage_buffer(1, destination).unwrap();
    ctx.set_compute_uniforms(ComputeUniforms {
        input: 0,
        output: 1,
        width,
        height,
        kernel,
        divisor,
        bias,
        image: None,
    })
    .unwrap();

    let counters = ctx
        .dispatch(groups_for(width, height), ComputeProgram::Convolve3x3)
        .unwrap();
    let observed = download(&ctx, destination, count).unwrap();
    assert_eq!(
        observed, expected,
        "convolution differs from scalar reference"
    );

    assert_eq!(counters.dispatches, 1);
    assert_eq!(counters.workgroups, 1);
    assert_eq!(counters.invocations, 64);
    assert_eq!(counters.ssbo_reads, (count as u64) * 9);
    assert_eq!(counters.ssbo_writes, count as u64);
    assert_eq!(counters.texture_samples, 0);
    assert_eq!(counters.image_stores, 0);
    assert_eq!(counters.bytes_written, (count as u64) * 4);
    assert_eq!(
        counters.cycles,
        16 + 64 + (count as u64) * 9 * 2 + (count as u64) * 2
    );
    assert_eq!(ctx.compute_counters(), counters);
}

#[test]
fn normalize_matches_u8_scalar_reference_and_stores_image() {
    let (width, height) = (13u32, 11u32);
    let count = (width * height) as usize;
    let input = image(width, height);
    let expected = normalize_reference(&input, width, height);
    let groups = groups_for(width, height);

    let mut ctx = Context::new(16, 16).unwrap();
    let source = ctx.create_storage_buffer(count * 4).unwrap();
    let destination = ctx.create_storage_buffer(count * 4).unwrap();
    upload(&mut ctx, source, &input).unwrap();
    ctx.bind_storage_buffer(0, source).unwrap();
    ctx.bind_storage_buffer(1, destination).unwrap();

    let texture = ctx.create_texture_2d(16, 16, Format::Rgba8);
    let fbo = ctx.create_framebuffer();
    ctx.framebuffer_texture_2d(fbo, Attachment::Color0, texture, 0, 0)
        .unwrap();
    ctx.bind_framebuffer(Some(fbo)).unwrap();

    ctx.set_compute_uniforms(ComputeUniforms {
        input: 0,
        output: 1,
        width,
        height,
        kernel: IDENTITY,
        divisor: 1,
        bias: 0,
        image: Some(texture),
    })
    .unwrap();
    let counters = ctx.dispatch(groups, ComputeProgram::Normalize).unwrap();
    let observed = download(&ctx, destination, count).unwrap();
    assert_eq!(
        observed, expected,
        "normalize differs from scalar reference"
    );

    let pixels = (groups[0] * groups[1]) as u64;
    assert_eq!(counters.workgroups, pixels);
    assert_eq!(counters.invocations, pixels * 64);
    assert_eq!(counters.ssbo_reads, (count as u64) * 2);
    assert_eq!(counters.ssbo_writes, count as u64);
    assert_eq!(counters.image_stores, count as u64);
    assert_eq!(counters.bytes_written, (count as u64) * 8);
    assert_eq!(
        counters.cycles,
        pixels * 16
            + pixels * 64
            + (count as u64) * 2 * 2
            + (count as u64) * 2
            + (count as u64) * 4
    );

    let mut readback = vec![0u8; count * 4];
    ctx.read_pixels(0, 0, width, height, &mut readback).unwrap();
    let mut expected_bytes = Vec::with_capacity(count * 4);
    for pixel in &expected {
        for slot in 0..4 {
            expected_bytes.push(channel(*pixel, slot) as u8);
        }
    }
    assert_eq!(
        readback, expected_bytes,
        "image store differs from reference"
    );
}

#[test]
fn barrier_publishes_complete_row_partials_before_phase_one() {
    let (width, height) = (6u32, 9u32);
    let count = (width * height) as usize;
    // Rows have deliberately different ranges so a phase-1 invocation that
    // started before phase 0 finished would reduce incomplete partials.
    let mut input = Vec::with_capacity(count);
    for y in 0..height {
        for x in 0..width {
            let r = (y * 25 + x) % 256;
            let g = (y * 3 + 200) % 256;
            let b = (255 - y * 20) % 256;
            input.push(pack(r, g, b, (y * 7 + x) % 256));
        }
    }
    let expected = normalize_reference(&input, width, height);

    let mut ctx = Context::new(8, 8).unwrap();
    let source = ctx.create_storage_buffer(count * 4).unwrap();
    let destination = ctx.create_storage_buffer(count * 4).unwrap();
    upload(&mut ctx, source, &input).unwrap();
    ctx.bind_storage_buffer(0, source).unwrap();
    ctx.bind_storage_buffer(1, destination).unwrap();
    ctx.set_compute_uniforms(ComputeUniforms {
        input: 0,
        output: 1,
        width,
        height,
        kernel: IDENTITY,
        divisor: 1,
        bias: 0,
        image: None,
    })
    .unwrap();

    let before = ctx.compute_counters();
    ctx.barrier(); // defined no-op outside a dispatch
    assert_eq!(ctx.compute_counters(), before);

    ctx.dispatch(groups_for(width, height), ComputeProgram::Normalize)
        .unwrap();
    let observed = download(&ctx, destination, count).unwrap();
    assert_eq!(observed, expected);

    // Build the result that an overlapping phase 1 would have produced: it
    // sees only row 0's min/max and treats the rest as absent. If the barrier
    // were not a real phase boundary the observed output could match this.
    let row0 = &input[..width as usize];
    let mut minima = [255u32; 3];
    let mut maxima = [0u32; 3];
    for &pixel in row0 {
        for slot in 0..3 {
            let value = channel(pixel, slot);
            minima[slot] = minima[slot].min(value);
            maxima[slot] = maxima[slot].max(value);
        }
    }
    let mut overlapped = vec![0u32; count];
    for (index, &pixel) in input.iter().enumerate() {
        let mut channels = [0u32; 3];
        for (slot, out) in channels.iter_mut().enumerate() {
            *out = if maxima[slot] > minima[slot] {
                ((channel(pixel, slot) - minima[slot]) * 255) / (maxima[slot] - minima[slot])
            } else {
                0
            };
        }
        overlapped[index] = pack(channels[0], channels[1], channels[2], channel(pixel, 3));
    }
    assert_ne!(
        observed, overlapped,
        "barrier test cannot distinguish phase overlap"
    );
}

#[test]
fn bounds_and_error_paths_do_not_panic() {
    let mut ctx = Context::new(4, 4).unwrap();
    assert_eq!(ctx.create_storage_buffer(0), Err(Error::InvalidDimensions));
    assert_eq!(ctx.create_storage_buffer(6), Err(Error::InvalidDimensions));
    assert_eq!(
        ctx.create_storage_buffer(MAX_STORAGE_BYTES + 4),
        Err(Error::InvalidDimensions)
    );

    let buffer = ctx.create_storage_buffer(8).unwrap();
    assert_eq!(
        ctx.storage_write_u32(buffer, 2, 1),
        Err(Error::BufferOutOfBounds)
    );
    assert_eq!(
        ctx.storage_read_u32(buffer, 2),
        Err(Error::BufferOutOfBounds)
    );
    assert_eq!(
        ctx.storage_read_u32(buffer, u32::MAX),
        Err(Error::BufferOutOfBounds)
    );
    assert_eq!(ctx.storage_len_u32(buffer).unwrap(), 2);

    let mut other = Context::new(2, 2).unwrap();
    let _ = other.create_buffer();
    let foreign = other.create_buffer();
    assert_eq!(ctx.storage_read_u32(foreign, 0), Err(Error::InvalidHandle));
    assert_eq!(
        ctx.storage_write_u32(foreign, 0, 0),
        Err(Error::InvalidHandle)
    );
    assert_eq!(
        ctx.bind_storage_buffer(0, foreign),
        Err(Error::InvalidHandle)
    );
    assert_eq!(
        ctx.bind_storage_buffer(8, buffer),
        Err(Error::InvalidParameter)
    );
    assert_eq!(ctx.unbind_storage_buffer(8), Err(Error::InvalidParameter));

    let valid = ComputeUniforms {
        input: 0,
        output: 1,
        width: 4,
        height: 4,
        kernel: IDENTITY,
        divisor: 1,
        bias: 0,
        image: None,
    };
    let mut bad = valid;
    bad.width = 0;
    assert_eq!(ctx.set_compute_uniforms(bad), Err(Error::InvalidDimensions));
    let mut bad = valid;
    bad.divisor = 0;
    assert_eq!(ctx.set_compute_uniforms(bad), Err(Error::InvalidParameter));
    let mut bad = valid;
    bad.input = 8;
    assert_eq!(ctx.set_compute_uniforms(bad), Err(Error::InvalidParameter));

    let srgb = ctx.create_texture_2d(8, 8, Format::Rgba8Srgb);
    let mut bad = valid;
    bad.image = Some(srgb);
    assert_eq!(ctx.set_compute_uniforms(bad), Err(Error::UnsupportedFormat));
    let small = ctx.create_texture_2d(2, 2, Format::Rgba8);
    let mut bad = valid;
    bad.image = Some(small);
    assert_eq!(ctx.set_compute_uniforms(bad), Err(Error::InvalidDimensions));

    // Valid uniforms but no source binding.
    ctx.set_compute_uniforms(valid).unwrap();
    assert_eq!(
        ctx.dispatch([1, 1, 1], ComputeProgram::Convolve3x3),
        Err(Error::MissingBinding)
    );

    // Under-covered dispatch (needs ceil(20 / 8) = 3 groups on x).
    ctx.bind_storage_buffer(0, buffer).unwrap();
    let output = ctx.create_storage_buffer(64).unwrap();
    ctx.bind_storage_buffer(1, output).unwrap();
    let mut wide = valid;
    wide.width = 20;
    ctx.set_compute_uniforms(wide).unwrap();
    assert_eq!(
        ctx.dispatch([1, 1, 1], ComputeProgram::Convolve3x3),
        Err(Error::InvalidDimensions)
    );
    ctx.set_compute_uniforms(valid).unwrap();
    // Aliased input/output.
    ctx.bind_storage_buffer(1, buffer).unwrap();
    assert_eq!(
        ctx.dispatch([1, 1, 1], ComputeProgram::Convolve3x3),
        Err(Error::InvalidParameter)
    );

    // An output buffer that is too small.
    let tiny = ctx.create_storage_buffer(4).unwrap();
    ctx.bind_storage_buffer(1, tiny).unwrap();
    assert_eq!(
        ctx.dispatch([1, 1, 1], ComputeProgram::Convolve3x3),
        Err(Error::BufferOutOfBounds)
    );

    // A zero workgroup count is a defined empty dispatch.
    let before = ctx.compute_counters();
    let after = ctx
        .dispatch([0, 0, 0], ComputeProgram::Convolve3x3)
        .unwrap();
    assert_eq!(after, before);

    // Absurd group counts are rejected rather than iterated.
    assert_eq!(
        ctx.dispatch([u32::MAX, u32::MAX, u32::MAX], ComputeProgram::Convolve3x3),
        Err(Error::InvalidDimensions)
    );
}

fn run_convolve(groups: [u32; 3]) -> (Vec<u32>, ComputeCounters) {
    let (width, height) = (9u32, 7u32);
    let count = (width * height) as usize;
    let input = image(width, height);
    let mut ctx = Context::new(8, 8).unwrap();
    let source = ctx.create_storage_buffer(count * 4).unwrap();
    let destination = ctx.create_storage_buffer(count * 4).unwrap();
    upload(&mut ctx, source, &input).unwrap();
    ctx.bind_storage_buffer(0, source).unwrap();
    ctx.bind_storage_buffer(1, destination).unwrap();
    ctx.set_compute_uniforms(ComputeUniforms {
        input: 0,
        output: 1,
        width,
        height,
        kernel: [1, 0, -1, 2, 0, -2, 1, 0, -1],
        divisor: 2,
        bias: 5,
        image: None,
    })
    .unwrap();
    let counters = ctx.dispatch(groups, ComputeProgram::Convolve3x3).unwrap();
    (download(&ctx, destination, count).unwrap(), counters)
}

#[test]
fn dispatch_order_is_deterministic_across_runs_and_extra_groups() {
    let minimal = groups_for(9, 7);
    let (first, first_counters) = run_convolve(minimal);
    let (second, second_counters) = run_convolve(minimal);
    assert_eq!(first, second);
    assert_eq!(first_counters, second_counters);

    // Extra workgroups are visited in the same fixed order and are idle, so
    // the bytes are identical while the counters grow deterministically.
    let (padded, padded_counters) = run_convolve([minimal[0] + 1, minimal[1] + 1, 2]);
    assert_eq!(first, padded);
    assert!(padded_counters.workgroups > first_counters.workgroups);
    assert_eq!(padded_counters.ssbo_writes, first_counters.ssbo_writes);

    // Repeated dispatch in one context is also stable.
    let (width, height) = (9u32, 7u32);
    let count = (width * height) as usize;
    let (expected, _) = run_convolve(minimal);
    let mut ctx = Context::new(8, 8).unwrap();
    let source = ctx.create_storage_buffer(count * 4).unwrap();
    let destination = ctx.create_storage_buffer(count * 4).unwrap();
    upload(&mut ctx, source, &image(width, height)).unwrap();
    ctx.bind_storage_buffer(0, source).unwrap();
    ctx.bind_storage_buffer(1, destination).unwrap();
    ctx.set_compute_uniforms(ComputeUniforms {
        input: 0,
        output: 1,
        width,
        height,
        kernel: [1, 0, -1, 2, 0, -2, 1, 0, -1],
        divisor: 2,
        bias: 5,
        image: None,
    })
    .unwrap();
    for _ in 0..3 {
        ctx.dispatch(minimal, ComputeProgram::Convolve3x3).unwrap();
        assert_eq!(download(&ctx, destination, count).unwrap(), expected);
    }
    assert_eq!(ctx.compute_counters().dispatches, 3);
}

#[test]
fn snapshot_between_dispatches_reproduces_output_and_counters() {
    let (width, height) = (7u32, 5u32);
    let count = (width * height) as usize;
    let input = image(width, height);
    let expected = convolve_reference(&input, width, height, [0, -1, 0, -1, 5, -1, 0, -1, 0], 1, 0);

    let mut ctx = Context::new(8, 8).unwrap();
    let source = ctx.create_storage_buffer(count * 4).unwrap();
    let destination = ctx.create_storage_buffer(count * 4).unwrap();
    upload(&mut ctx, source, &input).unwrap();
    ctx.bind_storage_buffer(0, source).unwrap();
    ctx.bind_storage_buffer(1, destination).unwrap();
    ctx.set_compute_uniforms(ComputeUniforms {
        input: 0,
        output: 1,
        width,
        height,
        kernel: [0, -1, 0, -1, 5, -1, 0, -1, 0],
        divisor: 1,
        bias: 0,
        image: None,
    })
    .unwrap();
    let counters = ctx
        .dispatch(groups_for(width, height), ComputeProgram::Convolve3x3)
        .unwrap();
    assert_eq!(download(&ctx, destination, count).unwrap(), expected);

    let snapshot = ctx.snapshot();

    // Destroy the live state after the snapshot.
    ctx.storage_write_u32(destination, 0, 0).unwrap();
    ctx.unbind_storage_buffer(0).unwrap();
    let mut changed = ctx.compute_uniforms();
    changed.width = 1;
    ctx.set_compute_uniforms(changed).unwrap();

    // Same context restore.
    ctx.restore(&snapshot).unwrap();
    assert_eq!(ctx.compute_counters(), counters);
    assert_eq!(ctx.compute_uniforms().width, width);
    assert_eq!(download(&ctx, destination, count).unwrap(), expected);

    // Fresh-context restore: object ids, hidden compute state and counters all
    // travel in the existing snapshot format.
    let mut restored = Context::new(8, 8).unwrap();
    restored.restore(&snapshot).unwrap();
    assert_eq!(restored.compute_counters(), counters);
    assert_eq!(download(&restored, destination, count).unwrap(), expected);

    // The restored context continues the command stream byte-identically.
    let resumed = restored
        .dispatch(groups_for(width, height), ComputeProgram::Convolve3x3)
        .unwrap();
    assert_eq!(resumed.dispatches, counters.dispatches + 1);
    assert_eq!(
        download(&restored, destination, count).unwrap(),
        expected,
        "restored dispatch differs"
    );
}
