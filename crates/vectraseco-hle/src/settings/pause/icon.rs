//! The Vectra row's icon: a car, seen from the front, in outline while the
//! row waits and solid while it is picked, as the title's own icons are.
//!
//! The row's resource names two pictures of the title's (`super::resources`).
//! When the title comes to show one of them, it is handed a shape of ours in
//! its place, through the title's own drawing calls. The row is told by the
//! event only it raises; any other picture goes on as it was, and so does
//! ours where something is not as expected: the row then keeps the title's
//! icon. The way of drawing is PengVIn's (`NOTICE.md`), the car is ours.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use vectraseco_loader::{LoadedImage, detour};

use super::title_hash;

type Point = (f32, f32);

/// The side of the square the car is drawn in.
const SIDE: f32 = 64.0;
/// The car's edge, clockwise; the holes go the other way round.
const EDGE: &[Point] = &[
    (21.0, 10.0),
    (43.0, 10.0),
    (47.0, 13.0),
    (51.5, 26.0),
    (58.0, 24.0),
    (60.0, 28.0),
    (55.5, 30.5),
    (58.0, 34.0),
    (58.0, 50.0),
    (54.0, 50.0),
    (54.0, 55.0),
    (51.0, 57.0),
    (46.0, 57.0),
    (43.0, 55.0),
    (43.0, 50.0),
    (21.0, 50.0),
    (21.0, 55.0),
    (18.0, 57.0),
    (13.0, 57.0),
    (10.0, 55.0),
    (10.0, 50.0),
    (6.0, 50.0),
    (6.0, 34.0),
    (8.5, 30.5),
    (4.0, 28.0),
    (6.0, 24.0),
    (12.5, 26.0),
    (17.0, 13.0),
];
const GLASS: &[Point] = &[(22.5, 14.5), (20.8, 15.8), (17.0, 27.5), (47.0, 27.5), (43.2, 15.8), (41.5, 14.5)];
/// The front, open but for the lights: the outline's.
const FRONT: &[Point] = &[
    (14.0, 32.0),
    (10.5, 35.5),
    (20.5, 37.5),
    (20.5, 42.0),
    (10.5, 42.0),
    (10.5, 45.5),
    (53.5, 45.5),
    (53.5, 42.0),
    (43.5, 42.0),
    (43.5, 37.5),
    (53.5, 35.5),
    (50.0, 32.0),
];
/// The lights and the grille: the solid car's.
const LIGHTS: [&[Point]; 3] = [
    &[(11.0, 36.0), (11.0, 41.0), (20.0, 41.0), (19.0, 38.0)],
    &[(45.0, 38.0), (44.0, 41.0), (53.0, 41.0), (53.0, 36.0)],
    &[(24.0, 41.0), (24.0, 45.0), (40.0, 45.0), (40.0, 41.0)],
];

/// The car as one closed line: each hole is reached from the nearest point of
/// the line so far and left the same way, which adds no area.
fn car(picked: bool) -> Vec<Point> {
    let mut line = EDGE.to_vec();
    let holes: Vec<&[Point]> = if picked { [&[GLASS][..], &LIGHTS].concat() } else { vec![GLASS, FRONT] };
    for hole in holes {
        let far = |a: Point, b: Point| (a.0 - b.0).hypot(a.1 - b.1);
        let mut near = (f32::MAX, 0, 0);
        for (i, &a) in line.iter().enumerate() {
            for (j, &b) in hole.iter().enumerate() {
                if far(a, b) < near.0 {
                    near = (far(a, b), i, j);
                }
            }
        }
        let (_, i, j) = near;
        let mut way: Vec<Point> = hole[j..].iter().chain(&hole[..=j]).copied().collect();
        way.push(line[i]);
        line.splice(i + 1..i + 1, way);
    }
    line
}

/// The picture node's update, the function detoured: (node, display object, what changed).
const UPDATE: u32 = 0x022c_aa20;
const UPDATE_STARTS: [u8; 13] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x58];
/// What the picture's update calls first, for every kind of node.
const NODE_UPDATE: u32 = 0x0059_1980;
const NODE_SIZE: u32 = 0x0059_3e30;
const DISPLAY_IS_VALID: u32 = 0x0530_d6f0;
const SET_SHAPE: u32 = 0x0059_8d50;
const RESIZE_FILLS: u32 = 0x0025_ea80;
const START_PATH: u32 = 0x0059_a140;
const MOVE_TO: u32 = 0x0059_adf0;
const LINE_TO: u32 = 0x0059_8eb0;
/// Data: the drawing heap's pointer, and the function tables of a shape and
/// of the component that turns a press into an event.
const HEAP: usize = 0x0abc_c310;
const SHAPE_TABLE: usize = 0x0663_ef50;
const PRESS_TABLE: usize = 0x061b_ed90;

/// The component of a row that answers the confirm press.
const PRESS_CONFIRM: u32 = 0xc427_433c;
/// The event of our row (`super::resources`).
const ROW_EVENT: u32 = title_hash("to_vectra_menu");
/// The picture's name in the row while it is picked (`super::resources`).
const PICKED_NAME: u32 = title_hash("index_game_focus");

/// A drawing unit is a twentieth of a pixel.
const UNITS: f32 = 20.0;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
/// The row's two pictures, waiting and picked: the node, and the display object that has its car.
static OURS: [[AtomicUsize; 2]; 2] = [const { [const { AtomicUsize::new(0) }; 2] }; 2];
static SAID: AtomicBool = AtomicBool::new(false);

type Update = unsafe extern "system" fn(usize, usize, usize);

/// Puts the car in the Vectra row. An error leaves the row with the title's icon.
///
/// # Safety
///
/// The image must be the mapped, relocated Series 1.0.2.1 build, and no
/// title thread may run until this returns.
pub(super) unsafe fn install(image: &LoadedImage) -> Result<(), &'static str> {
    for rva in [NODE_UPDATE, NODE_SIZE, DISPLAY_IS_VALID, SET_SHAPE, RESIZE_FILLS, START_PATH, MOVE_TO, LINE_TO] {
        image.code_address(rva).map_err(|_| "invalid drawing function")?;
    }
    BASE.store(image.base(), Ordering::Release);
    let update = image.code_address(UPDATE).map_err(|_| "invalid picture update")?;
    // SAFETY: the title is stopped, and the displaced bytes are whole
    // instructions that hold no address.
    unsafe { detour(update, &UPDATE_STARTS, &[], updated as *const () as usize, &ORIGINAL) }
        .map_err(|_| "failed to hook the picture update")
}

/// The value at `at` in the title's memory, or `None` where nothing can be read.
pub(super) fn peek<T: Copy + Default>(at: usize) -> Option<T> {
    use windows_sys::Win32::System::{Diagnostics::Debug::ReadProcessMemory, Threading::GetCurrentProcess};
    if at < 0x1_0000 {
        return None;
    }
    let mut value = T::default();
    let mut done = 0;
    // SAFETY: the system checks the source; the target is `value`. Only plain
    // numbers and arrays of them are read, for which any bytes are a value.
    let read = unsafe {
        ReadProcessMemory(GetCurrentProcess(), at as *const _, (&raw mut value).cast(), size_of::<T>(), &mut done)
    };
    (read != 0 && done == size_of::<T>()).then_some(value)
}

/// Whether `bag`, the components of a node, hold the one that raises our row's event.
fn raises_our_event(bag: usize) -> bool {
    let Some([list, count]) = peek::<[usize; 2]>(bag) else { return false };
    let count = count & 0xffff;
    let table = BASE.load(Ordering::Relaxed) + PRESS_TABLE;
    count <= 32
        && (0..count).filter_map(|i| peek::<usize>(list + i * 8)).any(|component| {
            peek::<usize>(component) == Some(table)
                && peek::<u32>(component + 0x38) == Some(PRESS_CONFIRM)
                && peek::<u32>(component + 0x78) == Some(ROW_EVENT)
        })
}

/// Whether the picture `node` is in our row: the row is among those it is in.
fn in_our_row(node: usize) -> bool {
    let mut at = node;
    for _ in 0..8 {
        let Some([parent, bag]) = peek::<[usize; 2]>(at + 0x70) else { return false };
        if raises_our_event(bag) {
            return true;
        }
        at = parent;
    }
    false
}

unsafe extern "system" fn updated(node: usize, display: usize, changed: usize) {
    let known = OURS.iter().position(|ours| ours[0].load(Ordering::Relaxed) == node);
    // The title looks at a picture's name again only with these bits set, so
    // a new one is asked about once and not at every frame.
    // SAFETY: the title passes a live node, and reads the same byte of it itself.
    let renewed = unsafe { *((node + 0x14d) as *const u8) } & 6 != 0;
    if (renewed || known.is_some())
        && in_our_row(node)
        // SAFETY: the title's call, on its thread, with its live node.
        && unsafe { draw(node, display, changed, renewed) }
    {
        return;
    }
    if let Some(which) = known {
        OURS[which][0].store(0, Ordering::Relaxed);
    }
    // SAFETY: the function the detour displaced, called as the title would.
    unsafe { std::mem::transmute::<usize, Update>(ORIGINAL.load(Ordering::Acquire))(node, display, changed) };
}

/// The update of one of our pictures. False if the title is to do it as ever.
///
/// # Safety
///
/// The arguments are those of the title's own call.
unsafe fn draw(node: usize, display: usize, changed: usize, renewed: bool) -> bool {
    let base = BASE.load(Ordering::Acquire);
    let Some(name) = peek::<u32>(node + 0x190) else { return false };
    let picked = name == PICKED_NAME;
    let at = |rva: u32| base + rva as usize;
    // SAFETY: the title's functions with their own arguments, as the picture's update calls them.
    let (valid, (w, h)) = unsafe {
        let update = std::mem::transmute::<usize, Update>(at(NODE_UPDATE));
        let valid = std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> u8>(at(DISPLAY_IS_VALID));
        let size = std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> *const [f32; 2]>(at(NODE_SIZE));
        update(node, display, changed);
        (display != 0 && valid(display) != 0, peek::<[f32; 2]>(size(node) as usize).map_or((0.0, 0.0), |s| (s[0], s[1])))
    };
    let [ours, drawn] = &OURS[usize::from(picked)];
    let same = ours.swap(node, Ordering::Relaxed) == node && drawn.load(Ordering::Relaxed) == display;
    if !valid || !(w > 1.0 && h > 1.0) || (same && !renewed) {
        // Nothing to draw on yet, or it is there already.
        return true;
    }
    // SAFETY: on the title's thread that draws its menu, with a valid display object.
    let Some(shape) = (unsafe { shape(base, w, h, picked) }) else { return false };
    // SAFETY: the display object is valid and takes the shape over.
    unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(usize, usize)>(at(SET_SHAPE))(display, shape) };
    drawn.store(display, Ordering::Relaxed);
    if !SAID.swap(true, Ordering::Relaxed) {
        tracing::info!(w, h, name = format_args!("{name:#x}"), "pause menu: the Vectra row has its own icon");
    }
    true
}

/// The car as a shape of the title's drawing library, `w` x `h` pixels large.
///
/// # Safety
///
/// `base` is the title's, whose drawing library is up, on a thread that may use it.
unsafe fn shape(base: usize, w: f32, h: f32, picked: bool) -> Option<usize> {
    type Allocate = unsafe extern "system" fn(usize, usize, usize) -> usize;
    let heap = peek::<usize>(base + HEAP)?;
    let [allocate, reallocate] = peek::<[usize; 2]>(peek::<usize>(heap)? + 0x50)?;
    if allocate == 0 || reallocate == 0 {
        return None;
    }
    let at = |rva: u32| base + rva as usize;
    // SAFETY: the heap's own functions and the shape's, as the title calls
    // them. The shape is 0x80 bytes: its function table, a count of its users,
    // the fills at 0x18, and at 0x68 the path's bytes, which 0x48 points to.
    unsafe {
        let allocate = std::mem::transmute::<usize, Allocate>(allocate);
        let shape = allocate(heap, 0x80, 0);
        if shape == 0 {
            return None;
        }
        std::ptr::write_bytes(shape as *mut u8, 0, 0x80);
        ((shape) as *mut usize).write(base + SHAPE_TABLE);
        ((shape + 0x08) as *mut u32).write(1);
        ((shape + 0x48) as *mut usize).write(shape + 0x68);

        // One fill: white while it waits, black over the picked row's light bar.
        let fills = shape + 0x18;
        std::mem::transmute::<usize, unsafe extern "system" fn(usize, usize, usize)>(at(RESIZE_FILLS))(fills, fills, 1);
        let fill = (fills as *const usize).read();
        if fill == 0 {
            return None;
        }
        (fill as *mut u32).write(if picked { 0xff00_0000 } else { 0xffff_ffff });
        ((fill + 8) as *mut usize).write(0);

        let start = std::mem::transmute::<usize, unsafe extern "system" fn(usize, u32, u32)>(at(START_PATH));
        let move_to = std::mem::transmute::<usize, unsafe extern "system" fn(usize, f32, f32)>(at(MOVE_TO));
        let line_to = std::mem::transmute::<usize, unsafe extern "system" fn(usize, f32, f32)>(at(LINE_TO));
        let line = car(picked);
        let place = |(x, y): Point| placed((x, y), w, h);
        start(shape, 1, 0);
        let (x, y) = place(line[0]);
        move_to(shape, x, y);
        for &point in line[1..].iter().chain(&line[..1]) {
            let (x, y) = place(point);
            line_to(shape, x, y);
        }

        // The path's end, which the library's reader looks for.
        let path = (shape + 0x68) as *mut usize;
        let (mut bytes, used, room) = (path.read(), path.add(1).read(), path.add(2).read());
        if room <= used {
            let room = (used + 1 + used / 4 + 3) & !3;
            bytes = match bytes {
                0 => allocate(heap, room, 0),
                bytes => std::mem::transmute::<usize, Allocate>(reallocate)(heap, bytes, room),
            };
            if bytes == 0 {
                return None;
            }
            path.write(bytes);
            path.add(2).write(room);
        }
        ((bytes + used) as *mut u8).write(6);
        path.add(1).write(used + 1);
        ((shape + 0x10) as *mut u32).write(5);
        Some(shape)
    }
}

/// Where a point of the car is in a picture of `w` x `h` pixels, in drawing units.
fn placed((x, y): Point, w: f32, h: f32) -> Point {
    let scale = w.min(h) / SIDE;
    (((w - SIDE * scale) * 0.5 + x * scale) * UNITS, ((h - SIDE * scale) * 0.5 + y * scale) * UNITS)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether a point is inside a closed line, by both rules a drawing library may use.
    fn inside(line: &[Point], (x, y): Point) -> bool {
        let (mut crossed, mut turns) = (0, 0);
        for (i, &(ax, ay)) in line.iter().enumerate() {
            let (bx, by) = line[(i + 1) % line.len()];
            if (ay > y) != (by > y) && x < ax + (y - ay) * (bx - ax) / (by - ay) {
                crossed += 1;
                turns += if by > ay { 1 } else { -1 };
            }
        }
        assert_eq!(crossed % 2 == 1, turns != 0, "the two rules differ at {x}, {y}");
        crossed % 2 == 1
    }

    #[test]
    fn the_car_has_its_glass_and_front_open() {
        for picked in [false, true] {
            let line = car(picked);
            // The roof, a door mirror, a wheel and a light's surround are filled.
            for point in [(32.1, 12.3), (57.2, 26.1), (15.3, 54.2), (32.1, 48.7)] {
                assert!(inside(&line, point), "{picked} {point:?}");
            }
            // The glass, and what is beside the car, are not.
            for point in [(32.1, 21.3), (32.1, 53.2), (2.1, 40.3), (32.1, 4.2)] {
                assert!(!inside(&line, point), "{picked} {point:?}");
            }
            // The bonnet is filled only in the solid car, a light only in the outlined one.
            assert_eq!(inside(&line, (32.1, 35.2)), picked);
            assert_eq!(inside(&line, (14.3, 39.1)), !picked);
        }
    }

    #[test]
    fn the_car_stays_whole_and_centred_in_its_picture() {
        let points: Vec<_> = car(false).into_iter().map(|p| placed(p, 48.0, 32.0)).collect();
        assert!(points.iter().all(|&(x, y)| (0.0..=48.0 * UNITS).contains(&x) && (0.0..=32.0 * UNITS).contains(&y)));
        let (left, right) = points.iter().fold((f32::MAX, 0.0f32), |(l, r), p| (l.min(p.0), r.max(p.0)));
        assert!((left + right - 48.0 * UNITS).abs() < 0.1);
    }

    #[test]
    fn nothing_is_read_where_there_is_nothing() {
        assert_eq!(peek::<u32>(0), None);
        assert_eq!(peek::<usize>(0x1_0000 - 8), None);
        let here = 0x1234_5678u32;
        assert_eq!(peek::<u32>(&raw const here as usize), Some(here));
        assert!(!in_our_row(0));
        assert!(!raises_our_event(0));
    }
}
