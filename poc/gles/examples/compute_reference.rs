//! M2 reference run: integer 3x3 convolution on a small deterministic image.
//!
//! Prints one JSON object per line: the workload description, the expected and
//! observed pixel arrays, the counters, and the browser-path note. Exits
//! non-zero if the observed bytes differ from the scalar reference.
//!
//! Browser path: this is native / WebGPU compute. It is never WebGL2.

use lodolite_gles::compute::{ComputeProgram, ComputeUniforms, LOCAL_SIZE};
use lodolite_gles::Context;

const WIDTH: u32 = 4;
const HEIGHT: u32 = 3;
const KERNEL: [i32; 9] = [1, 2, 1, 0, 0, 0, -1, -2, -1];
const DIVISOR: i32 = 3;
const BIAS: i32 = 4;

fn channel(pixel: u32, channel: usize) -> u32 {
    (pixel >> (24 - channel * 8)) & 0xff
}

fn pack(r: u32, g: u32, b: u32, a: u32) -> u32 {
    (r << 24) | (g << 16) | (b << 8) | a
}

fn input_image() -> Vec<u32> {
    let mut pixels = Vec::new();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let r = 10 + x * 40 + y * 3;
            let g = 200 - x * 17 - y * 9;
            let b = 50 + x * 5 + y * 61;
            let a = 255 - x * 2 - y;
            pixels.push(pack(r, g, b, a));
        }
    }
    pixels
}

fn convolve_reference(input: &[u32]) -> Vec<u32> {
    let mut output = vec![0u32; input.len()];
    for y in 0..HEIGHT as i32 {
        for x in 0..WIDTH as i32 {
            let mut sums = [0i64; 3];
            for ky in -1..=1 {
                for kx in -1..=1 {
                    let sx = (x + kx).clamp(0, WIDTH as i32 - 1) as u32;
                    let sy = (y + ky).clamp(0, HEIGHT as i32 - 1) as u32;
                    let sample = input[(sy * WIDTH + sx) as usize];
                    let weight = KERNEL[((ky + 1) * 3 + (kx + 1)) as usize] as i64;
                    for (slot, sum) in sums.iter_mut().enumerate() {
                        *sum += weight * channel(sample, slot) as i64;
                    }
                }
            }
            let mut channels = [0u32; 3];
            for (slot, sum) in sums.iter().enumerate() {
                channels[slot] = ((sum + BIAS as i64) / DIVISOR as i64).clamp(0, 255) as u32;
            }
            let centre = input[(y as u32 * WIDTH + x as u32) as usize];
            output[(y as u32 * WIDTH + x as u32) as usize] =
                pack(channels[0], channels[1], channels[2], channel(centre, 3));
        }
    }
    output
}

fn json_ints(values: &[i32]) -> String {
    let values: Vec<String> = values.iter().map(|value| format!("{value}")).collect();
    format!("[{}]", values.join(","))
}

fn json_pixels(pixels: &[u32]) -> String {
    let values: Vec<String> = pixels.iter().map(|pixel| format!("{pixel}")).collect();
    format!("[{}]", values.join(","))
}

fn main() {
    let input = input_image();
    let expected = convolve_reference(&input);
    let count = (WIDTH * HEIGHT) as usize;

    let mut ctx = Context::new(8, 8).expect("create context");
    let source = ctx.create_storage_buffer(count * 4).expect("source");
    let destination = ctx.create_storage_buffer(count * 4).expect("destination");
    for (index, &pixel) in input.iter().enumerate() {
        ctx.storage_write_u32(source, index as u32, pixel)
            .expect("upload");
    }
    ctx.bind_storage_buffer(0, source).expect("bind source");
    ctx.bind_storage_buffer(1, destination)
        .expect("bind destination");
    ctx.set_compute_uniforms(ComputeUniforms {
        input: 0,
        output: 1,
        width: WIDTH,
        height: HEIGHT,
        kernel: KERNEL,
        divisor: DIVISOR,
        bias: BIAS,
        image: None,
    })
    .expect("uniforms");

    let groups = [
        WIDTH.div_ceil(LOCAL_SIZE[0]),
        HEIGHT.div_ceil(LOCAL_SIZE[1]),
        1,
    ];
    let counters = ctx
        .dispatch(groups, ComputeProgram::Convolve3x3)
        .expect("dispatch");

    let mut observed = Vec::with_capacity(count);
    for index in 0..count {
        observed.push(
            ctx.storage_read_u32(destination, index as u32)
                .expect("readback"),
        );
    }

    println!(
        "{{\"workload\":\"convolve3x3\",\"width\":{WIDTH},\"height\":{HEIGHT},\"groups\":[{},{},{}],\"kernel\":{},\"divisor\":{DIVISOR},\"bias\":{BIAS}}}",
        groups[0],
        groups[1],
        groups[2],
        json_ints(&KERNEL)
    );
    println!("{{\"input\":{}}}", json_pixels(&input));
    println!("{{\"expected\":{}}}", json_pixels(&expected));
    println!("{{\"observed\":{}}}", json_pixels(&observed));
    println!(
        "{{\"counters\":{{\"dispatches\":{},\"workgroups\":{},\"invocations\":{},\"ssbo_reads\":{},\"ssbo_writes\":{},\"texture_samples\":{},\"image_stores\":{},\"bytes_written\":{},\"cycles\":{}}}}}",
        counters.dispatches,
        counters.workgroups,
        counters.invocations,
        counters.ssbo_reads,
        counters.ssbo_writes,
        counters.texture_samples,
        counters.image_stores,
        counters.bytes_written,
        counters.cycles
    );
    println!(
        "{{\"browser\":\"native/WebGPU\",\"webgl2\":false,\"note\":\"compute is a native/WebGPU feature and is never WebGL2\"}}"
    );

    assert_eq!(observed, expected, "compute output differs from reference");
    println!("{{\"status\":\"PASS\"}}");
}
