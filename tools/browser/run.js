const WIDTH = 1280, HEIGHT = 720, FRAME_BYTES = WIDTH * HEIGHT * 4;
const batches = [1, 2, 7, 16, 17, 128];
const names = ["unit", "alternating", "zero"];
const counterNames = ["imports", "import_bytes", "tile_loads", "weight_bytes", "compute_cycles", "cycles", "useful_macs"];
const WARMUP = 2, REPEATS = 5;
const now = () => performance.now();
const wait = ms => new Promise(resolve => setTimeout(resolve, ms));
const median = series => [...series].sort((a, b) => a - b)[series.length >> 1];
const sha = async bytes => Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)), n => n.toString(16).padStart(2, "0")).join("");
function check(value, reason) { if (!value) throw Error(reason); }
function same(actual, expected, reason) {
  check(JSON.stringify(actual) === JSON.stringify(expected), reason + ": " + JSON.stringify(actual));
}

function counters(w) {
  return Object.fromEntries(counterNames.map((n, i) => [n, Number(w.projection_counter(i))]));
}

function inputs(rows) {
  const a = new Float32Array(rows * 96);
  for (let row = 0; row < rows; row++) {
    const name = names[row % names.length];
    if (name === "unit") a[row * 96] = 1;
    if (name === "alternating") {
      for (let k = 0; k < 96; k++) a[row * 96 + k] = k % 2 ? -1 : 1;
    }
  }
  return a;
}

function importLayer(w, layer) {
  const pointer = w.transfer_buffer(layer.length);
  new Uint8Array(w.memory.buffer, pointer, layer.length).set(layer);
  check(w.projection_import(), "layer import");
}

function submit(w, values) {
  const ptr = w.projection_inputs(values.length);
  new Float32Array(w.memory.buffer, ptr, values.length).set(values);
  check(w.projection_start() && w.projection_finish(), "projection");
  // A host copy makes the timed result independent of future Wasm memory reuse.
  return new Int32Array(w.memory.buffer, w.projection_output(), values.length).slice();
}

async function verifyTensor(w, fixture, layer) {
  importLayer(w, layer);
  const a = inputs(3);
  const first = submit(w, a);
  const second = submit(w, a);
  same([...first], [...second], "repeated output");
  for (let row = 0; row < 3; row++) {
    const bytes = new Uint8Array(first.buffer, row * 384, 384);
    same(await sha(bytes), fixture.i32_le_output_sha256[names[row]], "integer fixture");
  }
  const stats = counters(w);
  check(stats.imports === 1 && stats.tile_loads === 72 && stats.weight_bytes === 18432, "two-sweep counters");

  check(w.projection_start(), "checkpoint start");
  // Capture inside tile two, after accumulation from the first tile.
  for (let i = 0; i < 69; i++) check(!w.projection_step(), "early completion");
  check(w.projection_save() && w.projection_finish(), "save tensor");
  const expected = counters(w);
  const expectedOutput = new Int32Array(w.memory.buffer, w.projection_output(), a.length).slice();
  check(w.projection_restore() && w.projection_finish(), "restore tensor");
  same(counters(w), expected, "restored completion tick and counters");
  same([...new Int32Array(w.memory.buffer, w.projection_output(), a.length)], [...expectedOutput], "restored output");
  return {
    two_submissions: stats, restored_completion_tick: expected.cycles,
    first: [...first], second: [...second],
  };
}

async function benchTensor(w, layer, fixture) {
  const rows = [];
  for (const batch of batches) {
    const a = inputs(batch);
    let start = now();
    importLayer(w, layer);
    const setup = now() - start;
    start = now();
    const result = submit(w, a);
    const cold = now() - start;
    for (let r = 0; r < batch; r++) {
      same(await sha(new Uint8Array(result.buffer, r * 384, 384)),
        fixture.i32_le_output_sha256[names[r % 3]], "batch row parity");
    }
    for (let i = 0; i < WARMUP; i++) submit(w, a);
    const before = counters(w);
    const samples = [];
    for (let i = 0; i < REPEATS; i++) {
      start = now();
      submit(w, a);
      samples.push(now() - start);
    }
    const after = counters(w);
    const per = key => (after[key] - before[key]) / REPEATS;
    check(after.imports === 1 && after.import_bytes === layer.length, "persistent import");
    check(per("tile_loads") === 36 && per("useful_macs") === batch * 96 * 96, "tile work");
    rows.push({
      batch, setup_ms: setup, first_submit_ms: cold, warm_ms: samples, median_ms: median(samples),
      cycles: per("cycles"), cycles_per_vector: per("cycles") / batch, compute_cycles: per("compute_cycles"),
      compute_util_pct: 100 * per("useful_macs") / (256 * per("compute_cycles")),
      total_util_pct: 100 * per("useful_macs") / (256 * per("cycles")),
      imports: after.imports, import_bytes: after.import_bytes, tile_loads_per_submit: per("tile_loads"),
      weight_bytes_per_submit: per("weight_bytes"), input_copy_bytes: a.byteLength, output_copy_bytes: result.byteLength,
    });
  }
  return rows;
}

// Covers the public device operations separately from the native Checkers driver.
function verifyDrawing(w) {
  check(w.raster_create(2, 2), "create tiny surface");
  check(w.raster_fill(0, 0, 2, 2, 0x101010ff), "fill");
  const p = w.transfer_buffer(12);
  new Uint8Array(w.memory.buffer, p, 12).set([1,2,3,4, 0,0,0,0, 8,7,6,255]);
  check(w.raster_blit(3, 1, 0, 0, 3, 1, -1, 0, true, 0), "clipped color-key blit");
  same([...new Uint8Array(w.memory.buffer, w.raster_pixels(), 8)], [16,16,16,255, 8,7,6,255], "blitted pixels");
  same(w.raster_present(), 1, "dirty tile");
  same(w.raster_present(), 0, "idle present");
}

function present(w, ctx) {
  const count = w.raster_present();
  const regions = new Uint32Array(w.memory.buffer, w.raster_regions(), count * 4);
  const pixels = new Uint8ClampedArray(w.memory.buffer, w.raster_pixels(), FRAME_BYTES);
  const image = count ? new ImageData(pixels, WIDTH, HEIGHT) : null;
  const tiles = [];
  let bytes = 0;
  if (count === (WIDTH / 16) * (HEIGHT / 16)) {
    ctx.putImageData(image, 0, 0);
    bytes = FRAME_BYTES;
  } else {
    for (let i = 0; i < regions.length; i += 4) {
      const x = regions[i], y = regions[i+1], width = regions[i+2], height = regions[i+3];
      ctx.putImageData(image, 0, 0, x, y, width, height);
      tiles.push([x / 16, y / 16]);
      bytes += width * height * 4;
    }
  }
  return {count, tiles, bytes};
}

function expectedTiles(prev, tick) {
  const cells = new Set();
  for (const [move, tiles] of [[20, ["2,5", "3,4"]], [40, ["3,4", "4,3"]]]) {
    if (prev < move && move <= tick) tiles.forEach(t => cells.add(t));
  }
  return [...cells].sort();
}

async function verifyRaster(w, ctx, fixture) {
  const observations = [];
  verifyDrawing(w);
  for (const hz of [1, 10, 60]) {
    check(w.raster_create(WIDTH, HEIGHT), "create replay");
    const period = 600 / hz;
    for (let tick = 0; tick <= 600; tick += period) {
      check(w.raster_advance(tick), "advance");
      if (hz === 60 && tick === 20) check(w.raster_save(), "snapshot before present");
      const shown = present(w, ctx);
      const sample = {hz, tick, dirty_tiles: shown.tiles, dirty_count: shown.count};
      observations.push(sample);
      if (tick === 0) same(shown.bytes, FRAME_BYTES, "initial full frame");
      else same(shown.tiles.map(String).sort(), expectedTiles(tick - period, tick), "dirty regions");
      if ([0, 20, 40, 60, 600].includes(tick)) {
        const name = tick < 20 ? "initial" : tick < 40 ? "first_move" : "second_move";
        const frame = ctx.getImageData(0, 0, WIDTH, HEIGHT).data;
        sample.frame_sha256 = await sha(frame);
        same(sample.frame_sha256, fixture.rgba_frame_sha256[name], "canvas digest " + hz + " Hz tick " + tick);
      }
      if (hz === 60 && tick === 20) {
        check(w.raster_advance(40), "perturb raster");
        present(w, ctx);
        check(w.raster_restore(), "restore raster");
        const restored = present(w, ctx);
        same(restored, shown, "restored pending damage");
        // Host canvas state is external to a guest snapshot. Verify restored guest bytes.
        sample.restored_frame_sha256 = await sha(new Uint8Array(w.memory.buffer, w.raster_pixels(), FRAME_BYTES));
        sample.restored_tiles = restored.tiles;
        same(sample.restored_frame_sha256, fixture.rgba_frame_sha256.first_move, "restored frame");
        const bytes = new Uint8ClampedArray(w.memory.buffer, w.raster_pixels(), FRAME_BYTES);
        ctx.putImageData(new ImageData(bytes, WIDTH, HEIGHT), 0, 0);
      }
    }
  }
  return observations;
}

async function benchRaster(w, ctx, hz) {
  check(w.raster_create(WIDTH, HEIGHT), "create paced replay");
  const period = 1000 / hz, start = now();
  const ends = [], lateness = [];
  let copied = 0, changed = 0;
  // Two seconds include two full 1 Hz intervals (three presentations).
  for (let i = 0; i <= 2 * hz; i++) {
    const target = start + i * period;
    while (now() < target) await wait(Math.max(1, target - now()));
    check(w.raster_advance(i * (600 / hz)), "paced advance");
    const shown = present(w, ctx);
    copied += shown.bytes;
    changed += Number(shown.count !== 0);
    ends.push(now());
    lateness.push(ends[ends.length - 1] - target);
  }
  const duration = ends[ends.length - 1] - ends[0];
  return {requested_hz: hz, achieved_present_hz: (ends.length - 1) * 1000 / duration,
    intervals_ms: duration, presentations: ends.length, changed_presentations: changed,
    pixels_written: Number(w.raster_pixels_written()), canvas_region_bytes: copied,
    max_completion_lateness_ms: Math.max(...lateness)};
}

async function resource(path) {
  const response = await fetch(path);
  check(response.ok, "fetch " + path);
  return response;
}

async function run() {
  const fixture = await (await resource("/tensor.json")).json();
  const trace = await (await resource("/checkers.json")).json();
  const model = new Uint8Array(await (await resource("/model")).arrayBuffer());
  same(await sha(model), fixture.model_sha256, "model digest");
  const layer = model.subarray(fixture.offset, fixture.offset + fixture.length);
  same(await sha(layer), fixture.layer_sha256, "layer digest");
  const binary = await (await resource("/core.wasm")).arrayBuffer();
  const started = now();
  const {instance} = await WebAssembly.instantiate(binary, {});
  const instantiate_ms = now() - started;
  const w = instance.exports;
  const canvas = document.querySelector("canvas");
  const ctx = canvas.getContext("2d", {willReadFrequently: true});
  const parity = await verifyTensor(w, fixture, layer);
  const frames = await verifyRaster(w, ctx, trace);
  const benchmark = new URLSearchParams(location.search).has("benchmark");
  const tensor = benchmark ? await benchTensor(w, layer, fixture) : [];
  const raster = [];
  if (benchmark) {
    for (const hz of [10, 1, 60]) raster.push(await benchRaster(w, ctx, hz));
  }
  return {browser_user_agent: navigator.userAgent, model_sha256: fixture.model_sha256,
    wasm_sha256: await sha(binary), wasm_bytes: binary.byteLength, instantiate_ms,
    mode: benchmark ? "benchmark" : "quick", warmup: benchmark ? WARMUP : 0, repeats: benchmark ? REPEATS : 0, parity, frames, tensor, raster};
}

try {
  const report = await run();
  document.querySelector("#status").textContent = "Passed";
  await fetch("/result", {method: "POST", body: JSON.stringify(report)});
} catch (e) {
  document.querySelector("#status").textContent = e.stack;
  await fetch("/result", {method: "POST", body: JSON.stringify({error: e.stack})});
}
