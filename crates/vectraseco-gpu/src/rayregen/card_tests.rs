//! What Ray Regeneration costs on this card, and how near it comes to the true
//! reflection on a made scene: a camera that slides over a rough floor in which
//! a wall of lights is seen, one ray a pixel a frame, as the title's.

use super::*;
use crate::ffx::{STATE_COMPUTE_READ, STATE_UNORDERED_ACCESS};
use crate::fsrfg::card_tests::{Bench, bench, buffer, in_bands, read_back};

const NEAR: f32 = 0.1;
const FAR: f32 = 1000.0;
/// Vertical, in radians.
const FOV: f32 = 0.9;
const WALL: f32 = 30.0;
/// The floor, under the camera.
const FLOOR: f32 = -1.6;
/// The camera's way to the right in a frame.
const STEP: f32 = 0.06;
const MISS: f32 = 65504.0;
const SIZE: [u32; 2] = [640, 360];

/// How the inputs are given, to tell a wrong convention from the denoiser's limits.
#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    /// The camera's way in a frame, as a factor.
    step: f32,
    /// The camera's delta and the vectors, as factors.
    delta: f32,
    vectors: f32,
    /// The power of the roughness given.
    power: i32,
    /// The hit distance, as a factor.
    far: f32,
    /// The specular colour given, as its byte.
    albedo: u8,
    /// Settings of the denoiser's (`FfxApiConfigureDenoiserKey`) not left as they are.
    settings: &'static [(u64, f32)],
}

const AS_MEANT: Case = Case {
    name: "as meant",
    step: 1.0,
    delta: 1.0,
    vectors: 1.0,
    power: 1,
    far: 1.0,
    albedo: 128,
    settings: &[],
};

fn half_of(v: f32) -> u16 {
    let v = v.clamp(-MISS, MISS);
    let sign = if v < 0.0 { 0x8000 } else { 0 };
    let v = v.abs();
    if v < 6.2e-5 {
        return sign | (v * 16_777_216.0).round() as u16;
    }
    let bits = v.to_bits() + 0x1000;
    sign | (((bits >> 23) - 112) << 10) as u16 | ((bits >> 13) & 0x3FF) as u16
}

fn of_half(h: u16) -> f32 {
    let (e, m) = ((h >> 10) & 31, f32::from(h & 0x3FF));
    let v = match e {
        0 => m / 16_777_216.0,
        31 => f32::NAN,
        _ => (1.0 + m / 1024.0) * 2f32.powi(i32::from(e) - 15),
    };
    if h & 0x8000 == 0 { v } else { -v }
}

/// Two even numbers of 0 to 1 for sample `n` of a pixel.
fn chance(i: u32, j: u32, n: u32) -> [f32; 2] {
    let mut h = i
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add(j.wrapping_mul(0x85EB_CA77))
        .wrapping_add(n.wrapping_mul(0xC2B2_AE3D));
    [(); 2].map(|()| {
        h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
        h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
        h ^= h >> 15;
        (h >> 8) as f32 / 16_777_216.0
    })
}

/// The light a ray from (`x`, `FLOOR`, `z`) along `d` meets, and how far.
fn light(x: f32, z: f32, d: [f32; 3]) -> ([f32; 3], f32) {
    if d[2] <= 1e-3 {
        return ([0.25, 0.35, 0.5], MISS);
    }
    let t = (WALL - z) / d[2];
    let (wx, wy) = (x + d[0] * t, FLOOR + d[1] * t);
    if !(FLOOR..12.0).contains(&wy) {
        return ([0.25, 0.35, 0.5], MISS);
    }
    let (cx, cy) = ((wx / 3.0).floor(), (wy / 2.5).floor());
    let (fx, fy) = (wx / 3.0 - cx, wy / 2.5 - cy);
    let lit = chance(cx as i32 as u32, cy as i32 as u32, 7);
    let c = if (0.2..0.8).contains(&fx) && (0.25..0.75).contains(&fy) && lit[0] < 0.6 {
        [6.0, 6.0 * lit[1], 1.5]
    } else {
        [0.05, 0.05, 0.06]
    };
    (c, t)
}

/// A point of the floor.
struct Point {
    x: f32,
    z: f32,
    /// From the camera to it, one long.
    v: [f32; 3],
}

/// What pixel (`i`, `j`) sees of the floor; `None` for the wall.
fn floor_at(size: [u32; 2], i: u32, j: u32, camera: f32) -> Option<Point> {
    let half = (FOV / 2.0).tan();
    let x =
        ((i as f32 + 0.5) / size[0] as f32 * 2.0 - 1.0) * half * size[0] as f32 / size[1] as f32;
    let y = (1.0 - (j as f32 + 0.5) / size[1] as f32 * 2.0) * half;
    let z = FLOOR / y;
    (y < 0.0 && z < WALL).then(|| {
        let l = (x * x + y * y + 1.0).sqrt();
        Point {
            x: camera + x * z,
            z,
            v: [x / l, y / l, 1.0 / l],
        }
    })
}

/// One ray off the floor of `roughness` (GGX, about an upright normal).
fn ray(at: &Point, roughness: f32, u: [f32; 2]) -> ([f32; 3], f32) {
    let a = roughness * roughness;
    let cos = ((1.0 - u[0]) / (1.0 + (a * a - 1.0) * u[0])).sqrt();
    let sin = (1.0 - cos * cos).max(0.0).sqrt();
    let (s, c) = (u[1] * std::f32::consts::TAU).sin_cos();
    let h = [sin * c, cos, sin * s];
    let vh = at.v[0] * h[0] + at.v[1] * h[1] + at.v[2] * h[2];
    let d = [0, 1, 2].map(|k| at.v[k] - 2.0 * vh * h[k]);
    if d[1] <= 0.0 {
        return ([0.0; 3], 1.0);
    }
    light(at.x, at.z, d)
}

/// The true reflection: many rays a pixel. Zero off the floor.
fn truth(size: [u32; 2], roughness: f32, camera: f32) -> Vec<[f32; 3]> {
    const RAYS: u32 = 256;
    in_bands(size[1], |j| {
        (0..size[0])
            .map(|i| {
                let Some(at) = floor_at(size, i, j, camera) else {
                    return [0.0; 3];
                };
                let mut sum = [0.0; 3];
                for n in 0..RAYS {
                    let u = [
                        (n as f32 + 0.5) / RAYS as f32,
                        (n as f32 * 0.618_034).fract(),
                    ];
                    let (c, _) = ray(&at, roughness, u);
                    for k in 0..3 {
                        sum[k] += c[k] / RAYS as f32;
                    }
                }
                sum
            })
            .collect::<Vec<_>>()
    })
    .concat()
}

/// The five inputs of a frame, as bytes: depth, motion, normals, albedo, signal.
fn inputs(size: [u32; 2], roughness: f32, camera: f32, frame: u32, case: &Case) -> [Vec<u8>; 5] {
    let mut out: [Vec<u8>; 5] = Default::default();
    let lines = in_bands(size[1], |j| {
        let mut out: [Vec<u8>; 5] = Default::default();
        for i in 0..size[0] {
            let at = floor_at(size, i, j, camera);
            let z = at.as_ref().map_or(WALL, |p| p.z);
            // Up, or towards the camera, in octahedral form.
            let oct = if at.is_some() {
                [0.5f32, 1.0]
            } else {
                [0.0, 0.0]
            };
            let (signal, far) = at.as_ref().map_or(([0.0; 3], MISS), |p| {
                ray(p, roughness, chance(i, j, frame + 100))
            });
            out[0].extend(z.to_le_bytes());
            let across = case.vectors * case.step * STEP
                / (z * (FOV / 2.0).tan() * size[0] as f32 / size[1] as f32)
                / 2.0;
            for v in [across, 0.0, 0.0, 0.0] {
                out[1].extend(half_of(v).to_le_bytes());
            }
            let ten = |v: f32| (v * 1023.0).round() as u32;
            let n = ten(oct[0]) | (ten(oct[1]) << 10) | (ten(roughness.powi(case.power)) << 20);
            out[2].extend(n.to_le_bytes());
            out[3].extend([case.albedo, case.albedo, case.albedo, 255]);
            for v in [
                signal[0],
                signal[1],
                signal[2],
                if far < MISS { far * case.far } else { far },
            ] {
                out[4].extend(half_of(v).to_le_bytes());
            }
        }
        out
    });
    for line in lines {
        for (all, part) in out.iter_mut().zip(line) {
            all.extend(part);
        }
    }
    out
}

struct Made {
    context: ffx::Context,
}

impl Made {
    fn new(size: [u32; 2]) -> Made {
        let api = ffx::api(Library::Amd).expect("the runtime");
        let mut backend = ffx::backend().expect("a device");
        let mut of = Create {
            header: Header::new(CREATE_DENOISER),
            version: VERSION,
            max_render_size: size,
            signals: SIGNAL_INDIRECT_SPECULAR,
            checkerboard_signals: 0,
            flags: 0,
        };
        of.header.next = &mut backend.header;
        let mut context = std::ptr::null_mut();
        // SAFETY: a chain that lives through the call.
        let code = unsafe { (api.create)(&mut context, &mut of.header, std::ptr::null()) };
        assert_eq!(code, ffx::OK, "the denoiser was not made");
        Made { context }
    }

    fn set(&mut self, key: u64, value: f32) {
        let of = KeyValue {
            header: Header::new(CONFIGURE_KEYVALUE),
            key,
            count: 1,
            data: (&raw const value).cast_mut().cast(),
        };
        let api = ffx::api(Library::Amd).expect("the runtime");
        // SAFETY: a context of ours; one float, as the key says.
        let code = unsafe { (api.configure)(&mut self.context, &of.header) };
        assert_eq!(code, ffx::OK, "setting {key} refused");
    }

    fn default_of(&mut self, key: u64) -> f32 {
        let mut value = 0f32;
        let mut of = KeyValue {
            header: Header::new(QUERY_DEFAULT_KEYVALUE),
            key,
            count: 1,
            data: (&raw mut value).cast(),
        };
        let api = ffx::api(Library::Amd).expect("the runtime");
        // SAFETY: as in `set`; it writes the float.
        let code = unsafe { (api.query)(&mut self.context, &mut of.header) };
        assert_eq!(code, ffx::OK, "setting {key} not told");
        value
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let api = ffx::api(Library::Amd).expect("the runtime");
        // SAFETY: a context of ours the card is done with (each run is waited for).
        unsafe { (api.destroy)(&mut self.context, std::ptr::null()) };
    }
}

const FORMATS: [(DXGI_FORMAT, u32); 5] = [
    (DXGI_FORMAT_R32_FLOAT, 4),
    (DXGI_FORMAT_R16G16B16A16_FLOAT, 8),
    (DXGI_FORMAT_R10G10B10A2_UNORM, 4),
    (DXGI_FORMAT_R8G8B8A8_UNORM, 4),
    (DXGI_FORMAT_R16G16B16A16_FLOAT, 8),
];

/// Records one denoising of `inputs` into `output`.
fn record(
    b: &Bench,
    made: &mut Made,
    size: [u32; 2],
    inputs: &[ID3D12Resource; 5],
    output: &ID3D12Resource,
    camera: f32,
    frame: u32,
    case: &Case,
) {
    let read = |n: usize| ffx::resource(&inputs[n], STATE_COMPUTE_READ);
    let mut signal = IndirectSpecular {
        header: Header::new(DISPATCH_INDIRECT_SPECULAR),
        input: read(4),
        output: ffx::resource(output, STATE_UNORDERED_ACCESS),
        checkerboard_origin: 0,
    };
    let up = 1.0 / (FOV / 2.0).tan();
    let across = up * size[1] as f32 / size[0] as f32;
    let mut of = Dispatch {
        header: Header::new(DISPATCH_DENOISER),
        list: b.list.as_raw(),
        linear_depth: read(0),
        motion_vectors: read(1),
        normals: read(2),
        specular_albedo: read(3),
        diffuse_albedo: Resource::NONE,
        motion_vector_scale: [1.0; 3],
        jitter: [0.0; 2],
        camera_position_delta: [-STEP * case.step * case.delta, 0.0, 0.0],
        view: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [-camera, 0.0, 0.0, 1.0],
        ],
        projection: [
            [across, 0.0, 0.0, 0.0],
            [0.0, up, 0.0, 0.0],
            [0.0, 0.0, -NEAR / (FAR - NEAR), 1.0],
            [0.0, 0.0, NEAR * FAR / (FAR - NEAR), 0.0],
        ],
        linear_depth_bounds: [NEAR, FAR],
        render_size: size,
        frame_index: frame,
        flags: if frame == 0 { DISPATCH_RESET } else { 0 },
    };
    of.header.next = &mut signal.header;
    let api = ffx::api(Library::Amd).expect("the runtime");
    // SAFETY: an open list, live resources in the states named, a living chain.
    let code = unsafe { (api.dispatch)(&mut made.context, &of.header) };
    assert_eq!(code, ffx::OK, "the denoiser refused frame {frame}");
}

/// How far `made` is from `truth` on the floor, in dB, as a screen shows them.
fn near(size: [u32; 2], made: &[[f32; 3]], truth: &[[f32; 3]]) -> f64 {
    let shown = |v: f32| f64::from((v.max(0.0) / (1.0 + v.max(0.0))).powf(1.0 / 2.2));
    let (mut sum, mut count) = (0.0, 0u32);
    for (n, (m, t)) in made.iter().zip(truth).enumerate() {
        if floor_at(size, n as u32 % size[0], n as u32 / size[0], 0.0).is_some() {
            for k in 0..3 {
                sum += (shown(m[k]) - shown(t[k])).powi(2);
                count += 1;
            }
        }
    }
    -10.0 * (sum / f64::from(count)).log10()
}

fn texels(bytes: &[u8]) -> Vec<[f32; 3]> {
    bytes
        .chunks_exact(8)
        .map(|p| [0, 2, 4].map(|k| of_half(u16::from_le_bytes([p[k], p[k + 1]]))))
        .collect()
}

fn write_picture(name: &str, size: [u32; 2], of: &[[f32; 3]]) {
    let Some(folder) = vectraseco_core::env::var_os("VSECO_MENU_SHOT") else {
        return;
    };
    let mut ppm = format!("P6\n{} {}\n255\n", size[0], size[1]).into_bytes();
    ppm.extend(of.iter().flatten().map(|v| {
        let v = v.max(0.0);
        ((v / (1.0 + v)).powf(1.0 / 2.2) * 255.0).round() as u8
    }));
    std::fs::write(std::path::Path::new(&folder).join(name), ppm).expect("written");
}

/// Runs `VSECO_FSR_PATH=<folder with the loader and the denoiser> cargo test
/// -p vectraseco-gpu ray_regeneration -- --ignored --nocapture`.
#[test]
#[ignore = "requires an RX 9000 card and AMD's denoiser; run alone, with the card free"]
fn ray_regeneration_is_measured() {
    let mut b = bench();
    println!(
        "versions: {:?}",
        ffx::versions(Library::Amd, CREATE_DENOISER)
    );
    // SAFETY: our queue.
    let tick = unsafe { b.queue.GetTimestampFrequency() }.expect("a frequency") as f64;
    for size in [SIZE, [960, 540], [1280, 720]] {
        cost(&mut b, size, tick);
    }
    for roughness in [0.1, 0.25, 0.45] {
        quality(&mut b, roughness, &AS_MEANT);
    }
}

/// The same scene with one input given another way.
#[test]
#[ignore = "requires an RX 9000 card and AMD's denoiser; run alone, with the card free"]
fn ray_regeneration_inputs_are_told_apart() {
    let mut b = bench();
    let mut made = Made::new(SIZE);
    println!(
        "settings 1 to 6: {:?}",
        [1, 2, 3, 4, 5, 6].map(|k| made.default_of(k))
    );
    drop(made);
    const STILL: Case = Case {
        step: 0.0,
        ..AS_MEANT
    };
    // (its stability is 1 unless said: it mixes the lights of a smooth floor)
    const QUICK: Case = Case {
        name: "stability 0",
        settings: &[(2, 0.0)],
        ..AS_MEANT
    };
    for (roughness, case) in [
        (0.1, QUICK),
        (0.25, QUICK),
        (0.45, QUICK),
        (
            0.1,
            Case {
                name: "stability 0.5",
                settings: &[(2, 0.5)],
                ..AS_MEANT
            },
        ),
        (
            0.1,
            Case {
                name: "still camera",
                ..STILL
            },
        ),
        (
            0.1,
            Case {
                name: "stability 0, vectors reversed",
                vectors: -1.0,
                ..QUICK
            },
        ),
        (
            0.1,
            Case {
                name: "stability 0, no hit distance",
                far: 0.0,
                ..QUICK
            },
        ),
        (
            0.25,
            Case {
                name: "stability 0, specular colour of 4%",
                albedo: 51,
                ..QUICK
            },
        ),
        (
            0.25,
            Case {
                name: "stability 0, specular colour of 1",
                albedo: 255,
                ..QUICK
            },
        ),
        (
            0.25,
            Case {
                name: "stability 0, no specular colour",
                albedo: 0,
                ..QUICK
            },
        ),
    ] {
        quality(&mut b, roughness, &case);
    }
}

fn textures(b: &Bench, size: [u32; 2]) -> ([ID3D12Resource; 5], ID3D12Resource) {
    (
        FORMATS.map(|(f, _)| b.texture(size, f, D3D12_RESOURCE_FLAG_NONE, READ)),
        b.texture(
            size,
            DXGI_FORMAT_R16G16B16A16_FLOAT,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        ),
    )
}

fn fill(
    b: &Bench,
    size: [u32; 2],
    to: &[ID3D12Resource; 5],
    with: &[Vec<u8>; 5],
) -> Vec<ID3D12Resource> {
    (0..5)
        .map(|n| b.fill(&to[n], size, FORMATS[n].0, FORMATS[n].1, &with[n]))
        .collect()
}

fn cost(b: &mut Bench, size: [u32; 2], tick: f64) {
    let mut usage = [0u64; 2];
    let mut q = MemoryUsage {
        header: Header::new(QUERY_GPU_MEMORY_USAGE),
        device: b.device.as_raw(),
        max_render_size: size,
        signals: SIGNAL_INDIRECT_SPECULAR,
        checkerboard_signals: 0,
        flags: 0,
        usage: &mut usage,
    };
    let start = std::time::Instant::now();
    let mut made = Made::new(size);
    let making = start.elapsed().as_secs_f64();
    let api = ffx::api(Library::Amd).expect("the runtime");
    // SAFETY: a context of ours; it writes `usage`.
    let code = unsafe { (api.query)(&mut made.context, &mut q.header) };
    let (to, output) = textures(b, size);
    let held = fill(b, size, &to, &inputs(size, 0.25, 0.0, 0, &AS_MEANT));
    b.run();
    drop(held);
    let (mut times, mut recording) = (Vec::new(), Vec::new());
    for frame in 0..400 {
        // (the clocks of an idle card are low: many in a row, the later ones kept)
        // SAFETY: an open list and live objects.
        unsafe { b.list.EndQuery(&b.ticks, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
        let start = std::time::Instant::now();
        record(
            b,
            &mut made,
            size,
            &to,
            &output,
            frame as f32 * STEP,
            frame,
            &AS_MEANT,
        );
        recording.push(start.elapsed().as_secs_f64() * 1000.0);
        // SAFETY: as above.
        unsafe {
            b.list.EndQuery(&b.ticks, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            b.list
                .ResolveQueryData(&b.ticks, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &b.ticks_out, 0);
        }
        b.run();
        let ticks = read_back(&b.ticks_out, 16);
        let at = |i: usize| u64::from_le_bytes(ticks[i * 8..i * 8 + 8].try_into().expect("eight"));
        times.push(at(1).wrapping_sub(at(0)) as f64 * 1000.0 / tick);
    }
    let mut late = times.split_off(100);
    late.sort_by(f64::total_cmp);
    let mut recording = recording.split_off(100);
    recording.sort_by(f64::total_cmp);
    println!(
        "{}x{}: card {:.3} ms (fastest {:.3}, 95% {:.3}); recording {:.3} ms; made in {making:.2} s; \
         memory {:.1} MB, {:.1} shareable (code {code})",
        size[0],
        size[1],
        late[150],
        late[0],
        late[285],
        recording[150],
        usage[0] as f64 / 1e6,
        usage[1] as f64 / 1e6,
    );
}

fn quality(b: &mut Bench, roughness: f32, case: &Case) {
    const FRAMES: u32 = 40;
    let mut made = Made::new(SIZE);
    for &(key, value) in case.settings {
        made.set(key, value);
    }
    let (to, output) = textures(b, SIZE);
    let row = Bench::row(SIZE, 8);
    let back = buffer(
        &b.device,
        D3D12_HEAP_TYPE_READBACK,
        u64::from(row * SIZE[1]),
    );
    let mut before: Option<[Vec<[f32; 3]>; 3]> = None;
    for frame in 0..FRAMES {
        let camera = frame as f32 * STEP * case.step;
        let given = inputs(SIZE, roughness, camera, frame, case);
        let _held = fill(b, SIZE, &to, &given);
        record(b, &mut made, SIZE, &to, &output, camera, frame, case);
        let (uav, source) = (
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        );
        // SAFETY: an open list and live resources.
        unsafe {
            b.list
                .ResourceBarrier(&[crate::host::transition(&output, uav, source)]);
            b.list.CopyTextureRegion(
                &Bench::place(&back, SIZE, FORMATS[4].0, 8),
                0,
                0,
                0,
                &Bench::whole(&output),
                None,
            );
            b.list
                .ResourceBarrier(&[crate::host::transition(&output, source, uav)]);
        }
        b.run();
        if ![0, 7, FRAMES - 2, FRAMES - 1].contains(&frame) {
            continue;
        }
        let padded = read_back(&back, (row * SIZE[1]) as usize);
        let bytes: Vec<u8> = padded
            .chunks_exact(row as usize)
            .flat_map(|l| &l[..SIZE[0] as usize * 8])
            .copied()
            .collect();
        let out = texels(&bytes);
        let noisy = texels(&given[4]);
        let real = truth(SIZE, roughness, camera);
        let bad = out.iter().flatten().filter(|v| !v.is_finite()).count();
        println!(
            "{}, roughness {roughness}, frame {frame}: given {:.1} dB, denoised {:.1} dB of the truth; {bad} not numbers",
            case.name,
            near(SIZE, &noisy, &real),
            near(SIZE, &out, &real),
        );
        if frame == FRAMES - 1 {
            let r = (roughness * 100.0) as u32;
            write_picture(&format!("rr-{}-{r}-given.ppm", case.name), SIZE, &noisy);
            write_picture(&format!("rr-{}-{r}-made.ppm", case.name), SIZE, &out);
            write_picture(&format!("rr-{}-{r}-true.ppm", case.name), SIZE, &real);
            if let Some([n, o, t]) = &before {
                println!(
                    "roughness {roughness}, one frame to the next: given {:.1} dB, denoised {:.1} dB, truth {:.1} dB",
                    near(SIZE, &noisy, n),
                    near(SIZE, &out, o),
                    near(SIZE, &real, t),
                );
            }
        }
        before = Some([noisy, out, real]);
    }
}

/// The made scene in the title's form, a full-size picture of twice [`SIZE`]:
/// the six textures of [`super::INPUTS`]. Every eleventh column has no ray, and
/// holds a light no scene has.
fn title_inputs(roughness: f32, camera: f32, frame: u32) -> [Vec<u8>; 6] {
    const FULL: [u32; 2] = [SIZE[0] * 2, SIZE[1] * 2];
    let mut out: [Vec<u8>; 6] = Default::default();
    // R11G11B10: the exponent and the top of the mantissa of a half.
    let small = |v: f32, bits: u32| u32::from(half_of(v.max(0.0))) >> (10 - bits);
    for j in 0..SIZE[1] {
        for i in 0..SIZE[0] {
            let pick = (chance(i, j, frame)[0] * 4.0) as u32;
            let at = floor_at(FULL, i * 2 + (pick & 1), j * 2 + (pick >> 1), camera);
            let traced = i % 11 != 5;
            let (light, far) = match &at {
                _ if !traced => ([9.0; 3], -1.0),
                None => ([0.0; 3], -1.0),
                Some(p) => self::ray(p, roughness, chance(i, j, frame + 100)),
            };
            let far = if far >= MISS { -1.0 } else { far };
            let c = small(light[0], 6) | small(light[1], 6) << 11 | small(light[2], 5) << 22;
            out[0].extend(c.to_le_bytes());
            out[1].extend(half_of(far).to_le_bytes());
            out[1].extend(half_of(1.0).to_le_bytes());
            let direction = pick << 24 | if traced { 0 } else { 1 << 29 } | 0x123456;
            out[2].extend(direction.to_le_bytes());
            out[4].extend(at.map_or(WALL, |p| p.z).to_le_bytes());
        }
    }
    for j in 0..FULL[1] {
        for i in 0..FULL[0] {
            let at = floor_at(FULL, i, j, camera);
            // Up is the title's third axis: the middle of the octahedron.
            let oct: [u32; 2] = if at.is_some() {
                [2048, 2048]
            } else {
                [2048, 0]
            };
            let n = oct[0] | oct[1] << 12;
            // (blue first in memory)
            let a = (roughness * 255.0).round() as u8;
            out[3].extend([(n >> 16) as u8, (n >> 8) as u8, n as u8, a]);
            let z = at.map_or(WALL, |p| p.z);
            let wide = (FOV / 2.0).tan() * SIZE[0] as f32 / SIZE[1] as f32;
            let across = STEP / (z * wide) / 2.0 * FULL[0] as f32;
            out[5].extend(half_of(across).to_le_bytes());
            out[5].extend(half_of(0.0).to_le_bytes());
        }
    }
    out
}

/// The whole way the game takes: textures in the title's form, the title's
/// axes, our conversion, the denoiser as the program sets it, and the light in
/// the title's form again.
#[test]
#[ignore = "requires an RX 9000 card and AMD's denoiser; run alone, with the card free"]
fn ray_regeneration_goes_through_the_titles_form() {
    const FRAMES: u32 = 16;
    let mut b = bench();
    // SAFETY: our queue.
    let tick = unsafe { b.queue.GetTimestampFrequency() }.expect("a frequency") as f64;
    let row = Bench::row(SIZE, 4);
    let back = buffer(
        &b.device,
        D3D12_HEAP_TYPE_READBACK,
        u64::from(row * SIZE[1]),
    );
    let full = SIZE.map(|v| v * 2);
    let small = |v: u32, bits: u32| of_half(((v & ((32 << bits) - 1)) << (10 - bits)) as u16);
    for (roughness, least) in [(0.1, 23.0), (0.25, 27.0), (0.45, 29.0)] {
        let made = Runtime::make(SIZE).expect("a context");
        let sizes = [SIZE, SIZE, SIZE, full, SIZE, full];
        let to: [ID3D12Resource; 6] = std::array::from_fn(|n| {
            b.texture(sizes[n], INPUTS[n].1, D3D12_RESOURCE_FLAG_NONE, READ)
        });
        for frame in 0..FRAMES {
            let camera = frame as f32 * STEP;
            let given = title_inputs(roughness, camera, frame);
            let _held: Vec<_> = (0..6)
                .map(|n| b.fill(&to[n], sizes[n], INPUTS[n].1, 4, &given[n]))
                .collect();
            let up = 1.0 / (FOV / 2.0).tan();
            let wide = up * SIZE[1] as f32 / SIZE[0] as f32;
            // The scene's right, up and forward are the title's first, third and
            // second axes; far from the middle of the world, as in play.
            let m = [
                [wide, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
                [0.0, up, 0.0, 0.0],
                [0.0, 0.0, NEAR, 0.0],
            ];
            let eye = Eye::of(&m, [2500.0 + camera, -1200.0, 30.0], [NEAR, FAR]).expect("a view");
            let inputs: [&ID3D12Resource; 6] = std::array::from_fn(|n| &to[n]);
            // SAFETY: an open list and live objects.
            unsafe { b.list.EndQuery(&b.ticks, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
            made.record(&b.list, &inputs, full, &eye, Instant::now())
                .expect("recorded");
            // SAFETY: as above.
            unsafe {
                b.list.EndQuery(&b.ticks, D3D12_QUERY_TYPE_TIMESTAMP, 1);
                b.list.ResolveQueryData(
                    &b.ticks,
                    D3D12_QUERY_TYPE_TIMESTAMP,
                    0,
                    2,
                    &b.ticks_out,
                    0,
                );
                b.list.CopyTextureRegion(
                    &Bench::place(&back, SIZE, INPUTS[0].1, 4),
                    0,
                    0,
                    0,
                    &Bench::whole(&made.out),
                    None,
                );
            }
            b.run();
            if frame != FRAMES - 1 {
                continue;
            }
            let ticks = read_back(&b.ticks_out, 16);
            let at =
                |i: usize| u64::from_le_bytes(ticks[i * 8..i * 8 + 8].try_into().expect("eight"));
            let ms = at(1).wrapping_sub(at(0)) as f64 * 1000.0 / tick;
            let colours = |bytes: &[u8]| -> Vec<[f32; 3]> {
                bytes
                    .chunks_exact(4)
                    .map(|p| {
                        let v = u32::from_le_bytes(p.try_into().expect("four"));
                        [small(v, 6), small(v >> 11, 6), small(v >> 22, 5)]
                    })
                    .collect()
            };
            let padded = read_back(&back, (row * SIZE[1]) as usize);
            let bytes: Vec<u8> = padded
                .chunks_exact(row as usize)
                .flat_map(|l| &l[..SIZE[0] as usize * 4])
                .copied()
                .collect();
            let (mut out, mut noisy) = (colours(&bytes), colours(&given[0]));
            let real = truth(SIZE, roughness, camera);
            // Without a ray a texel keeps what it had, and gives none of it away.
            for n in (0..out.len()).filter(|n| n % SIZE[0] as usize % 11 == 5) {
                assert_eq!(out[n], [9.0; 3], "texel {n} without a ray");
                (out[n], noisy[n]) = (real[n], real[n]);
            }
            let (from, now) = (near(SIZE, &noisy, &real), near(SIZE, &out, &real));
            println!(
                "roughness {roughness}: given {from:.1} dB, given back {now:.1} dB; card {ms:.3} ms"
            );
            write_picture(&format!("rr-title-{roughness}-made.ppm"), SIZE, &out);
            assert!(now > least, "only {now:.1} dB of the truth");
        }
    }
}
