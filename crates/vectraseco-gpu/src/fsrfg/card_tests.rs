//! AMD's frame generation on a made scene whose middle frames are known: every
//! frame generated is measured against the true one. A camera that moves
//! sideways past a wall, a post near it and a car that goes the other way with
//! a shadow the motion vectors do not name (as the title's).

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::{Context, DEPTH_INVERTED, Frame};

const OUT: [u32; 2] = [1920, 1080];
const RENDER: [u32; 2] = [1280, 720];
const NEAR: f32 = 0.1;
const FAR: f32 = 1000.0;
/// Vertical, in radians.
const FOV: f32 = 0.9;
const WALL: f32 = 40.0;
const CAR: f32 = 20.0;
const POST: f32 = 8.0;
/// A frame's way, in the world's units.
const CAMERA_STEP: f32 = 0.5;
const CAR_STEP: f32 = -0.6;
const FRAMES: u32 = 12;

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Wall,
    Shadow,
    Car,
    Post,
}

fn hash(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    h = (h ^ (h >> 15)).wrapping_mul(0xC2B2_AE3D);
    ((h ^ (h >> 13)) & 0xFFFF) as f32 / 65535.0
}

fn noise(x: f32, y: f32) -> f32 {
    let (i, j) = (x.floor(), y.floor());
    let (u, v) = (x - i, y - j);
    let (i, j) = (i as i32, j as i32);
    let mix = |a: f32, b: f32, t: f32| a + (b - a) * t * t * (3.0 - 2.0 * t);
    mix(
        mix(hash(i, j), hash(i + 1, j), u),
        mix(hash(i, j + 1), hash(i + 1, j + 1), u),
        v,
    )
}

fn camera_at(time: f32) -> f32 {
    time * CAMERA_STEP
}

fn car_at(time: f32) -> f32 {
    // In sight, near the middle, over the last frames.
    camera_at(FRAMES as f32) + (time - FRAMES as f32) * CAR_STEP - 1.0
}

/// What a ray through the point (`x`, `y`: -1 to 1, up) meets at `time`: the
/// part, its distance and its colour.
fn seen(x: f32, y: f32, time: f32) -> (Part, f32, [f32; 3]) {
    let half = (FOV / 2.0).tan();
    let aspect = OUT[0] as f32 / OUT[1] as f32;
    let at = |z: f32| (camera_at(time) + x * half * aspect * z, y * half * z);
    let (px, _) = at(POST);
    if (px - (px / 6.0).round() * 6.0).abs() < 0.12 {
        let c = 0.25 + 0.3 * noise(px * 30.0, y * 9.0);
        return (Part::Post, POST, [c, c * 1.05, c * 1.1]);
    }
    let (cx, cy) = at(CAR);
    let (cx, cy) = (cx - car_at(time), cy + 2.0);
    if cx.abs() < 2.4 && cy.abs() < 0.8 {
        let glass = cy > 0.15 && cx.abs() < 1.5;
        let c = 0.75 + 0.25 * noise(cx * 8.0, cy * 8.0);
        return (
            Part::Car,
            CAR,
            if glass {
                [0.1, 0.15, 0.2]
            } else {
                [c, 0.12 * c, 0.1 * c]
            },
        );
    }
    let (wx, wy) = at(WALL);
    let n = 0.5 * noise(wx * 0.7, wy * 0.7)
        + 0.3 * noise(wx * 2.9, wy * 2.9)
        + 0.2 * noise(wx * 9.0, wy * 9.0);
    let brick = (wx * 0.5).fract().abs() < 0.06 || (wy * 1.0).fract().abs() < 0.08;
    let c = if brick { 0.25 } else { 0.35 + 0.5 * n };
    // Under the car, on the wall behind it, going with the car.
    let (sx, sy) = (
        wx - (camera_at(time) + (car_at(time) - camera_at(time)) * WALL / CAR),
        wy + 7.2,
    );
    if (sx / 6.0).powi(2) + (sy / 1.6).powi(2) < 1.0 {
        return (Part::Shadow, WALL, [c * 0.3, c * 0.3, c * 0.33]);
    }
    (Part::Wall, WALL, [c, c * 0.92, c * 0.8])
}

/// The picture at `time`, four samples a pixel, and what stands in each.
fn picture(time: f32) -> (Vec<u8>, Vec<Part>) {
    let [w, h] = OUT;
    let line = |j: u32| {
        let (mut out, mut parts) = (Vec::new(), Vec::new());
        for i in 0..w {
            let mut sum = [0.0f32; 3];
            for (dx, dy) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                let x = (i as f32 + dx) / w as f32 * 2.0 - 1.0;
                let y = 1.0 - (j as f32 + dy) / h as f32 * 2.0;
                let (part, _, c) = seen(x, y, time);
                if (dx, dy) == (0.25, 0.25) {
                    parts.push(part);
                }
                for k in 0..3 {
                    sum[k] += c[k] / 4.0;
                }
            }
            out.extend(sum.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8));
            out.push(255);
        }
        (out, parts)
    };
    let bands = in_bands(h, line);
    let (mut out, mut parts) = (Vec::new(), Vec::new());
    for (o, p) in bands {
        out.extend(o);
        parts.extend(p);
    }
    (out, parts)
}

/// What is given to the generator beside the pictures, and how.
#[derive(Clone, Copy)]
struct Case {
    name: &'static str,
    /// The scene's way in a frame, as a factor.
    step: f32,
    /// The depth and the vectors are drawn with the jitter of a temporal
    /// upscaler, which is named with this factor.
    jitter: Option<f32>,
    /// Each vector is the nearest surface's of the nine about it.
    dilated: bool,
    /// The shadow has vectors of its own.
    shadow: bool,
    frame_ms: f32,
    planes: [f32; 2],
}

const AS_TITLE: Case = Case {
    name: "as the title",
    step: 1.0,
    jitter: None,
    dilated: false,
    shadow: false,
    frame_ms: 25.0,
    planes: [FAR, NEAR],
};

/// The jitter of frame `n`, in render pixels.
fn jitter_of(n: u32) -> [f32; 2] {
    let halton = |base: u32| {
        let (mut i, mut f, mut r) = (n % 16 + 1, 1.0, 0.0);
        while i > 0 {
            f /= base as f32;
            r += f * (i % base) as f32;
            i /= base;
        }
        r - 0.5
    };
    [halton(2), halton(3)]
}

/// The depth and the motion vectors (to the frame before, in render pixels)
/// at `time`, drawn `jitter` render pixels to the right and down.
fn inputs(time: f32, case: &Case, jitter: [f32; 2]) -> (Vec<u8>, Vec<u8>) {
    let [w, h] = RENDER;
    let half = (FOV / 2.0).tan() * OUT[0] as f32 / OUT[1] as f32;
    let line = |j: u32| {
        let of = |i: u32| {
            let x = (i as f32 + 0.5 - jitter[0]) / w as f32 * 2.0 - 1.0;
            let y = 1.0 - (j as f32 + 0.5 - jitter[1]) / h as f32 * 2.0;
            let (part, z, _) = seen(x, y, time);
            let own = match part {
                Part::Car => CAR_STEP,
                // (the car's way on the screen, at the wall's distance)
                Part::Shadow if case.shadow => CAMERA_STEP + (CAR_STEP - CAMERA_STEP) * WALL / CAR,
                _ => 0.0,
            };
            // Where the point stood on the screen a frame ago, less where it stands.
            (
                z,
                case.step * (CAMERA_STEP - own) / (half * z) * w as f32 / 2.0,
            )
        };
        (0..w).map(of).collect::<Vec<_>>()
    };
    let lines = in_bands(h, line);
    let (mut depth, mut vectors) = (Vec::new(), Vec::new());
    for (j, row) in lines.iter().enumerate() {
        for (i, &(z, own)) in row.iter().enumerate() {
            let d = NEAR * FAR / (FAR - NEAR) / z - NEAR / (FAR - NEAR);
            depth.extend(d.to_le_bytes());
            let mut nearest = (z, own);
            if case.dilated {
                for row in &lines[j.saturating_sub(1)..(j + 2).min(lines.len())] {
                    for &about in &row[i.saturating_sub(1)..(i + 2).min(row.len())] {
                        if about.0 < nearest.0 {
                            nearest = about;
                        }
                    }
                }
            }
            vectors.extend(nearest.1.to_le_bytes());
            vectors.extend(0.0f32.to_le_bytes());
        }
    }
    (depth, vectors)
}

/// `line` of each of `h` lines, in order, a band of them a thread (slow
/// without the compiler's optimizations).
pub(crate) fn in_bands<T: Send>(h: u32, line: impl Fn(u32) -> T + Sync) -> Vec<T> {
    let band = h.div_ceil(12);
    std::thread::scope(|scope| {
        let line = &line;
        let running: Vec<_> = (0..12)
            .map(|b| {
                scope.spawn(move || {
                    (b * band..((b + 1) * band).min(h))
                        .map(line)
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        running
            .into_iter()
            .flat_map(|t| t.join().expect("drawn"))
            .collect()
    })
}

/// A device's own queue, list and fence, and textures filled and read back.
pub(crate) struct Bench {
    pub(crate) device: ID3D12Device,
    pub(crate) queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    pub(crate) list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    done: u64,
    pub(crate) ticks: ID3D12QueryHeap,
    pub(crate) ticks_out: ID3D12Resource,
}

pub(crate) const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

impl Bench {
    fn new() -> Bench {
        let device: ID3D12Device = crate::host::host()
            .expect("a D3D12 device")
            .device
            .cast()
            .expect("a device");
        // SAFETY: plain creation.
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())
                .expect("a queue");
            let allocator: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .expect("an allocator");
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
                .expect("a list");
            let fence = device
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .expect("a fence");
            let mut ticks = None;
            let of = D3D12_QUERY_HEAP_DESC {
                Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                Count: 2,
                NodeMask: 0,
            };
            device
                .CreateQueryHeap(&of, &mut ticks)
                .expect("a query heap");
            let ticks_out = buffer(&device, D3D12_HEAP_TYPE_READBACK, 16);
            Bench {
                device,
                queue,
                allocator,
                list,
                fence,
                done: 0,
                ticks: ticks.expect("made"),
                ticks_out,
            }
        }
    }

    pub(crate) fn texture(
        &self,
        size: [u32; 2],
        format: DXGI_FORMAT,
        flags: D3D12_RESOURCE_FLAGS,
        state: D3D12_RESOURCE_STATES,
    ) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(size[0]),
            Height: size[1],
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Flags: flags,
            ..Default::default()
        };
        super::super::dlssfg::texture(&desc, state).expect("a texture")
    }

    pub(crate) fn row(size: [u32; 2], texel: u32) -> u32 {
        (size[0] * texel).next_multiple_of(256)
    }

    pub(crate) fn place(
        of: &ID3D12Resource,
        size: [u32; 2],
        format: DXGI_FORMAT,
        texel: u32,
    ) -> D3D12_TEXTURE_COPY_LOCATION {
        D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: the same pointer, borrowed for the call it is made for.
            pResource: unsafe { std::mem::transmute_copy(of) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: size[0],
                        Height: size[1],
                        Depth: 1,
                        RowPitch: Self::row(size, texel),
                    },
                },
            },
        }
    }

    pub(crate) fn whole(of: &ID3D12Resource) -> D3D12_TEXTURE_COPY_LOCATION {
        D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: as in `place`.
            pResource: unsafe { std::mem::transmute_copy(of) },
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        }
    }

    /// Records the filling of `texture` (in [`READ`], and left so); the buffer
    /// lives until the list has run.
    pub(crate) fn fill(
        &self,
        texture: &ID3D12Resource,
        size: [u32; 2],
        format: DXGI_FORMAT,
        texel: u32,
        bytes: &[u8],
    ) -> ID3D12Resource {
        let row = Self::row(size, texel) as usize;
        let up = buffer(
            &self.device,
            D3D12_HEAP_TYPE_UPLOAD,
            (row * size[1] as usize) as u64,
        );
        // SAFETY: a mapped buffer of that size; an open list and live resources.
        unsafe {
            let mut at = std::ptr::null_mut();
            up.Map(0, None, Some(&mut at)).expect("mapped");
            for (j, line) in bytes.chunks_exact((size[0] * texel) as usize).enumerate() {
                std::ptr::copy_nonoverlapping(
                    line.as_ptr(),
                    at.cast::<u8>().add(j * row),
                    line.len(),
                );
            }
            up.Unmap(0, None);
            self.list.ResourceBarrier(&[crate::host::transition(
                texture,
                READ,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )]);
            self.list.CopyTextureRegion(
                &Self::whole(texture),
                0,
                0,
                0,
                &Self::place(&up, size, format, texel),
                None,
            );
            self.list.ResourceBarrier(&[crate::host::transition(
                texture,
                D3D12_RESOURCE_STATE_COPY_DEST,
                READ,
            )]);
        }
        up
    }

    /// Runs the list and waits; ten seconds without an end fail the test.
    pub(crate) fn run(&mut self) {
        self.done += 1;
        // SAFETY: our own objects; the list is closed, run, waited for, begun again.
        unsafe {
            self.list.Close().expect("closed");
            self.queue
                .ExecuteCommandLists(&[Some(self.list.cast().expect("a list"))]);
            self.queue
                .Signal(&self.fence, self.done)
                .expect("signalled");
            let since = std::time::Instant::now();
            while self.fence.GetCompletedValue() < self.done {
                assert!(since.elapsed().as_secs() < 10, "the card did not finish");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            self.device
                .GetDeviceRemovedReason()
                .expect("the device is still there");
            self.allocator.Reset().expect("reset");
            self.list.Reset(&self.allocator, None).expect("reset");
        }
    }
}

pub(crate) fn buffer(device: &ID3D12Device, kind: D3D12_HEAP_TYPE, bytes: u64) -> ID3D12Resource {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: kind,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let state = if kind == D3D12_HEAP_TYPE_UPLOAD {
        D3D12_RESOURCE_STATE_GENERIC_READ
    } else {
        D3D12_RESOURCE_STATE_COPY_DEST
    };
    let mut made = None;
    // SAFETY: plain creation.
    unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
    }
    .expect("a buffer");
    made.expect("made")
}

fn write_picture(name: &str, rgba: &[u8]) {
    let Some(folder) = vectraseco_core::env::var_os("VSECO_MENU_SHOT") else {
        return;
    };
    let mut ppm = format!("P6\n{} {}\n255\n", OUT[0], OUT[1]).into_bytes();
    ppm.extend(rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
    std::fs::write(std::path::Path::new(&folder).join(name), ppm).expect("written");
}

/// How far generated pixels are from the true ones, by where they stand:
/// squared error and count on the wall, near a part's edge, in the shadow and
/// inside a part; how many near an edge are plainly wrong, and how many in all.
#[derive(Clone, Copy, Default)]
struct Score {
    by: [(f64, u64); 4],
    wrong: u64,
    wrong_anywhere: u64,
    frames: u64,
}

impl Score {
    fn of(made: &[u8], (truth, parts): &(Vec<u8>, Vec<Part>)) -> Score {
        let mut score = Score {
            frames: 1,
            ..Score::default()
        };
        let w = OUT[0] as usize;
        // Near a part: within 24 pixels to its sides, where a ghost would stand.
        let mut near = vec![false; parts.len()];
        for (j, line) in parts.chunks_exact(w).enumerate() {
            for (i, &p) in line.iter().enumerate() {
                if matches!(p, Part::Car | Part::Post)
                    && (line.get(i + 1) != Some(&p) || i == 0 || line[i - 1] != p)
                {
                    near[j * w + i.saturating_sub(24)..j * w + (i + 24).min(w)].fill(true);
                }
            }
        }
        for (k, (a, t)) in made.chunks_exact(4).zip(truth.chunks_exact(4)).enumerate() {
            let mut e = 0.0;
            for c in 0..3 {
                e += (f64::from(a[c]) - f64::from(t[c])).powi(2) / 3.0;
            }
            let class = match parts[k] {
                _ if near[k] => 1,
                Part::Shadow => 2,
                Part::Car | Part::Post => 3,
                Part::Wall => 0,
            };
            score.by[class].0 += e;
            score.by[class].1 += 1;
            score.wrong += u64::from(near[k] && e > 30.0 * 30.0);
            score.wrong_anywhere += u64::from(e > 30.0 * 30.0);
        }
        score
    }

    fn add(&mut self, other: &Score) {
        for (a, b) in self.by.iter_mut().zip(other.by) {
            a.0 += b.0;
            a.1 += b.1;
        }
        self.wrong += other.wrong;
        self.wrong_anywhere += other.wrong_anywhere;
        self.frames += other.frames;
    }

    fn all(&self) -> f64 {
        Self::db(self.by.iter().fold((0.0, 0), |s, v| (s.0 + v.0, s.1 + v.1)))
    }

    fn db((e, n): (f64, u64)) -> f64 {
        10.0 * (255.0f64.powi(2) * n.max(1) as f64 / e.max(1e-9)).log10()
    }
}

impl std::fmt::Display for Score {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let [wall, edges, shadow, inside] = self.by.map(Self::db);
        write!(
            f,
            "dB: all {:.1}, wall {wall:.1}, edges {edges:.1}, shadow {shadow:.1}, inside {inside:.1}; wrong at edges {:.1}%, in all {} pixels a frame",
            self.all(),
            100.0 * self.wrong as f64 / self.by[1].1.max(1) as f64,
            self.wrong_anywhere / self.frames.max(1)
        )
    }
}

/// The scene's frames by time, each drawn once.
type Drawn = std::collections::HashMap<u32, (Vec<u8>, Vec<Part>)>;

fn drawn(all: &mut Drawn, time: f32) -> &(Vec<u8>, Vec<Part>) {
    all.entry(time.to_bits()).or_insert_with(|| picture(time))
}

/// Generates the frames of `case` with a context of its own; the last
/// `scored` of them measured, each handed to `each` with its score, the
/// card's milliseconds and the true frame.
fn run_case(
    b: &mut Bench,
    all: &mut Drawn,
    case: &Case,
    scored: u32,
    mut each: impl FnMut(&Context, u32, f64, Score, &[u8], &[u8]),
) {
    let none = D3D12_RESOURCE_FLAG_NONE;
    let format = DXGI_FORMAT_R8G8B8A8_UNORM;
    let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
    let depth = b.texture(RENDER, DXGI_FORMAT_R32_FLOAT, none, READ);
    let vectors = b.texture(RENDER, DXGI_FORMAT_R32G32_FLOAT, none, READ);
    let shown = b.texture(OUT, format, none, READ);
    let output = b.texture(OUT, format, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, uav);
    let row = Bench::row(OUT, 4);
    let back = buffer(&b.device, D3D12_HEAP_TYPE_READBACK, u64::from(row * OUT[1]));
    let context = Context::make(
        crate::ffx::Library::Amd,
        OUT,
        format,
        RENDER,
        DEPTH_INVERTED,
    )
    .expect("a context");
    // SAFETY: our queue.
    let tick = unsafe { b.queue.GetTimestampFrequency() }.expect("a frequency") as f64;
    for n in 1..=FRAMES {
        let time = FRAMES as f32 - (FRAMES - n) as f32 * case.step;
        let jitter = case.jitter.map_or([0.0; 2], |_| jitter_of(n));
        let (d, v) = inputs(time, case, jitter);
        let _held = [
            b.fill(&shown, OUT, format, 4, &drawn(all, time).0),
            b.fill(&depth, RENDER, DXGI_FORMAT_R32_FLOAT, 4, &d),
            b.fill(&vectors, RENDER, DXGI_FORMAT_R32G32_FLOAT, 8, &v),
        ];
        // SAFETY: an open list and live objects.
        unsafe { b.list.EndQuery(&b.ticks, D3D12_QUERY_TYPE_TIMESTAMP, 0) };
        let frame = Frame {
            swap_chain: std::ptr::null_mut(),
            depth: &depth,
            vectors: &vectors,
            picture: &shown,
            output: Some(&output),
            rect: [0, 0, OUT[0] as i32, OUT[1] as i32],
            format,
            render: RENDER,
            jitter: jitter.map(|v| v * case.jitter.unwrap_or(0.0)),
            vectors_scale: [1.0; 2],
            planes: case.planes,
            fov: FOV,
            frame_ms: case.frame_ms,
            reset: n == 1,
            position: [camera_at(time), 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            right: [1.0, 0.0, 0.0],
            forward: [0.0, 0.0, -1.0],
            hudless: None,
        };
        context.generate(&b.list, &frame).expect("generated");
        let source = D3D12_RESOURCE_STATE_COPY_SOURCE;
        let to = Bench::place(&back, OUT, format, 4);
        // SAFETY: as above.
        unsafe {
            b.list.EndQuery(&b.ticks, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            b.list
                .ResolveQueryData(&b.ticks, D3D12_QUERY_TYPE_TIMESTAMP, 0, 2, &b.ticks_out, 0);
            b.list
                .ResourceBarrier(&[crate::host::transition(&output, uav, source)]);
            b.list
                .CopyTextureRegion(&to, 0, 0, 0, &Bench::whole(&output), None);
            b.list
                .ResourceBarrier(&[crate::host::transition(&output, source, uav)]);
        }
        b.run();
        if n + scored <= FRAMES {
            continue;
        }
        let ticks = read_back(&b.ticks_out, 16);
        let at = |i: usize| u64::from_le_bytes(ticks[i * 8..i * 8 + 8].try_into().expect("eight"));
        let ms = at(1).wrapping_sub(at(0)) as f64 * 1000.0 / tick;
        let padded = read_back(&back, (row * OUT[1]) as usize);
        let mut made = Vec::with_capacity((OUT[0] * OUT[1] * 4) as usize);
        for line in padded.chunks_exact(row as usize) {
            made.extend_from_slice(&line[..OUT[0] as usize * 4]);
        }
        let truth = drawn(all, time - case.step / 2.0);
        each(&context, n, ms, Score::of(&made, truth), &made, &truth.0);
    }
}

/// `bytes` of a readback buffer at least that long, the card done with it.
pub(crate) fn read_back(from: &ID3D12Resource, bytes: usize) -> Vec<u8> {
    let mut at = std::ptr::null_mut();
    // SAFETY: as said.
    unsafe {
        from.Map(0, None, Some(&mut at)).expect("mapped");
        let out = std::slice::from_raw_parts(at.cast::<u8>(), bytes).to_vec();
        from.Unmap(0, None);
        out
    }
}

pub(crate) fn bench() -> Bench {
    let runtime = crate::ffx::prepare(crate::ffx::Library::Amd).expect("AMD's runtime");
    println!("runtime: {runtime}");
    Bench::new()
}

/// Run once for each version, each in its own process:
/// `VSECO_FSR_PATH=<fsr folder> VSECO_FSR_FG_VERSION=3.1 cargo test ... -- --ignored --nocapture generated_frames`.
#[test]
#[ignore = "requires an AMD card and AMD's runtime; run alone, with the card free"]
fn generated_frames_are_measured_against_the_true_ones() {
    let mut b = bench();
    let mut worst = f64::MAX;
    run_case(
        &mut b,
        &mut Drawn::new(),
        &AS_TITLE,
        4,
        |context, n, ms, score, made, truth| {
            println!(
                "{} frame {n}: {ms:.2} ms of the card; {score}",
                context.provider
            );
            worst = worst.min(score.all());
            let version = context.provider.replace(['.', ' '], "_");
            write_picture(&format!("fg-{version}-{n}.ppm"), made);
            write_picture(&format!("fg-true-{n}.ppm"), truth);
        },
    );
    assert!(
        worst > 15.0,
        "the generated frames are not of this scene: {worst}"
    );
}

/// What each input is worth to the generator, as [`Case`]s of the same scene.
#[test]
#[ignore = "requires an AMD card and AMD's runtime; run alone, with the card free"]
fn generation_inputs_are_measured() {
    let mut b = bench();
    let mut all = Drawn::new();
    let of = |name| Case { name, ..AS_TITLE };
    let cases = [
        AS_TITLE,
        Case {
            jitter: Some(1.0),
            ..of("jitter, as the upscaler's")
        },
        Case {
            jitter: Some(-1.0),
            ..of("jitter, its sign turned")
        },
        Case {
            jitter: Some(0.0),
            ..of("jitter, not named")
        },
        Case {
            dilated: true,
            ..of("vectors dilated")
        },
        Case {
            jitter: Some(1.0),
            dilated: true,
            ..of("jitter and vectors dilated")
        },
        Case {
            shadow: true,
            ..of("shadow's own vectors")
        },
        Case {
            frame_ms: 50.0,
            ..of("twice the frame time")
        },
        Case {
            planes: [NEAR, FAR],
            ..of("planes the other way round")
        },
        // (Whole pixels of the wall's way to the middle frame, as at 1.0: 5 and 10 for 7.)
        Case {
            step: 5.0 / 7.0,
            ..of("56 real frames for 40")
        },
        Case {
            step: 10.0 / 7.0,
            ..of("28 real frames for 40")
        },
    ];
    for case in &cases {
        let mut sum = Score::default();
        run_case(&mut b, &mut all, case, 6, |_, _, _, score, _, _| {
            sum.add(&score)
        });
        println!("{:>28}: {sum}", case.name);
        // (Kept for the next case where it has the same frames.)
        if case.step != 1.0 {
            all.clear();
        }
    }
}

/// The version under test on AMD's swap chain, as the title's frames are shown:
/// the context made, run and destroyed three times, on a window of its own.
/// `VSECO_FSR_PATH=<fsr folder> VSECO_FSR_FG_VERSION=4.0 cargo test ... -- --ignored --nocapture amd_swap_chain`.
#[test]
#[ignore = "requires an AMD card, AMD's runtime and a desktop; run alone, with the card free"]
fn amd_swap_chain_shows_real_and_generated_frames() {
    use windows::Win32::Graphics::Dxgi::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    const CYCLES: u32 = 3;
    const EACH: u32 = 200;
    const DRAWN: usize = 8;
    println!(
        "runtime: {}",
        crate::ffx::prepare(crate::ffx::Library::Amd).expect("AMD's runtime")
    );
    let mut b = Bench::new();
    // SAFETY: a predefined class, no parent, menu or creation data.
    let window = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE,
            windows::core::w!("STATIC"),
            windows::core::w!("VectraSeco frame generation test"),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            OUT[0] as i32,
            OUT[1] as i32,
            None,
            None,
            None,
            None,
        )
    }
    .expect("a window");
    let format = DXGI_FORMAT_R8G8B8A8_UNORM;
    let desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: OUT[0],
        Height: OUT[1],
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 3,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        ..Default::default()
    };
    // SAFETY: a live queue and window.
    let plain: IDXGISwapChain3 = unsafe {
        let factory: IDXGIFactory2 = CreateDXGIFactory1().expect("a factory");
        factory
            .CreateSwapChainForHwnd(&b.queue, window, &desc, None, None)
            .expect("a swap chain")
            .cast()
            .expect("version 3")
    };
    let Ok(chain) = super::wrap(plain, &b.queue) else {
        panic!("AMD's swap chain was not made")
    };
    // The scene's last frames, once each, then from the first of them again with a reset.
    let none = D3D12_RESOURCE_FLAG_NONE;
    let scenes: Vec<_> = (0..DRAWN)
        .map(|k| {
            let time = (FRAMES as usize - DRAWN + 1 + k) as f32;
            let shown = b.texture(OUT, format, none, READ);
            let depth = b.texture(RENDER, DXGI_FORMAT_R32_FLOAT, none, READ);
            let vectors = b.texture(RENDER, DXGI_FORMAT_R32G32_FLOAT, none, READ);
            let (d, v) = inputs(time, &AS_TITLE, [0.0; 2]);
            let _held = [
                b.fill(&shown, OUT, format, 4, &picture(time).0),
                b.fill(&depth, RENDER, DXGI_FORMAT_R32_FLOAT, 4, &d),
                b.fill(&vectors, RENDER, DXGI_FORMAT_R32G32_FLOAT, 8, &v),
            ];
            b.run();
            (time, shown, depth, vectors)
        })
        .collect();
    for cycle in 0..CYCLES {
        let before = super::SHOWN.load(super::Relaxed);
        // Made on another thread, as the layer does, with the title's frames
        // presented as they are until then: none of them waits for it.
        let making = std::thread::spawn(move || {
            let start = std::time::Instant::now();
            let made = Context::make(crate::ffx::Library::Amd, OUT, format, RENDER, DEPTH_INVERTED);
            (made.expect("a context"), start.elapsed())
        });
        let (mut plain, mut longest) = (0u32, std::time::Duration::ZERO);
        while !making.is_finished() {
            let start = std::time::Instant::now();
            // SAFETY: our swap chain, an open list, live textures; this thread's window.
            unsafe {
                let back: ID3D12Resource = chain
                    .GetBuffer(chain.GetCurrentBackBufferIndex())
                    .expect("a buffer");
                let shown = &scenes[plain as usize % DRAWN].1;
                let present = D3D12_RESOURCE_STATE_PRESENT;
                b.list.ResourceBarrier(&[
                    crate::host::transition(shown, READ, D3D12_RESOURCE_STATE_COPY_SOURCE),
                    crate::host::transition(&back, present, D3D12_RESOURCE_STATE_COPY_DEST),
                ]);
                b.list.CopyResource(&back, shown);
                b.list.ResourceBarrier(&[
                    crate::host::transition(shown, D3D12_RESOURCE_STATE_COPY_SOURCE, READ),
                    crate::host::transition(&back, D3D12_RESOURCE_STATE_COPY_DEST, present),
                ]);
                b.run();
                chain.Present(0, DXGI_PRESENT(0)).ok().expect("presented");
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
            }
            longest = longest.max(start.elapsed());
            plain += 1;
            std::thread::sleep(std::time::Duration::from_millis(16).saturating_sub(start.elapsed()));
        }
        let (context, took) = making.join().expect("made");
        println!("made in {:.2} s beside {plain} frames, the longest {:.1} ms", took.as_secs_f64(), longest.as_secs_f64() * 1e3);
        assert!(longest.as_millis() < 250, "a frame waited for the context");
        let started = std::time::Instant::now();
        for n in 0..EACH {
            let due = started + std::time::Duration::from_millis(u64::from(n) * 25);
            std::thread::sleep(due.saturating_duration_since(std::time::Instant::now()));
            let (time, shown, depth, vectors) = &scenes[n as usize % DRAWN];
            let frame = Frame {
                swap_chain: chain.as_raw(),
                depth,
                vectors,
                picture: shown,
                output: None,
                rect: [0, 0, OUT[0] as i32, OUT[1] as i32],
                format,
                render: RENDER,
                jitter: [0.0; 2],
                vectors_scale: [1.0; 2],
                planes: [FAR, NEAR],
                fov: FOV,
                frame_ms: 25.0,
                reset: n as usize % DRAWN == 0,
                position: [camera_at(*time), 0.0, 0.0],
                up: [0.0, 1.0, 0.0],
                right: [1.0, 0.0, 0.0],
                forward: [0.0, 0.0, -1.0],
                hudless: None,
            };
            context.generate(&b.list, &frame).expect("prepared");
            // SAFETY: our swap chain, an open list, live textures; this thread's window.
            unsafe {
                let back: ID3D12Resource = chain
                    .GetBuffer(chain.GetCurrentBackBufferIndex())
                    .expect("a buffer");
                let present = D3D12_RESOURCE_STATE_PRESENT;
                b.list.ResourceBarrier(&[
                    crate::host::transition(shown, READ, D3D12_RESOURCE_STATE_COPY_SOURCE),
                    crate::host::transition(&back, present, D3D12_RESOURCE_STATE_COPY_DEST),
                ]);
                b.list.CopyResource(&back, shown);
                b.list.ResourceBarrier(&[
                    crate::host::transition(shown, D3D12_RESOURCE_STATE_COPY_SOURCE, READ),
                    crate::host::transition(&back, D3D12_RESOURCE_STATE_COPY_DEST, present),
                ]);
                b.run();
                chain.Present(0, DXGI_PRESENT(0)).ok().expect("presented");
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
            }
        }
        let provider = context.provider.clone();
        drop(context);
        let shown = super::SHOWN.load(super::Relaxed) - before;
        println!(
            "cycle {}: version {provider}, {EACH} frames given, {shown} pictures shown",
            cycle + 1
        );
        assert!(
            shown > u64::from(EACH) * 3 / 2,
            "too few generated pictures were shown"
        );
    }
    // SAFETY: our device.
    unsafe { b.device.GetDeviceRemovedReason() }.expect("the device is still there");
    // (AMD's swap chain is kept for the run, as in the layer.)
    std::mem::forget(chain);
}

/// How long the generator takes to be made. The driver keeps the shaders it
/// translated by the program's name: a copy of the test program under a new
/// name shows the first time on a PC (7.5 to 8.3 s, then 0.1).
#[test]
#[ignore = "requires an AMD card and AMD's runtime; run alone, with the card free"]
fn making_the_generator_is_timed() {
    let _device = bench();
    let make = |what: &str| {
        let start = std::time::Instant::now();
        let made = Context::make(crate::ffx::Library::Amd, OUT, DXGI_FORMAT_R8G8B8A8_UNORM, RENDER, DEPTH_INVERTED);
        println!("{what}: {:.2} s, {}", start.elapsed().as_secs_f64(), made.expect("a context").provider);
    };
    make("first in this process");
    make("again");
}
