//! Smooth model animations (issue #65). The game animates models by a frame number in their
//! draw record (+0x48, i16), changed by the logic every few game frames (37.5 a second or
//! fewer): with pictures in between (`fps.rs`) the actors glide, but their limbs still move in
//! steps. Here each record's pose is blended between its last two animation frames, as
//! Quake's models are, by the game time the picture shows (`fps::shown_time`).
//!
//! The two kinds of animated models (model_visible 0x4280f0, model_draw_polygons 0x4284b0):
//! - Not in parts: a vertex list per frame, [[model +0x1c] + 4 + 4 * frame] (u32 count, then
//!   x y z pad i16), normals the same from [model +0x20]. The blended lists are written to
//!   our own guest memory (`SCRATCH`) and the frame's table entries point there while it is
//!   drawn.
//! - In parts (model +0xc flag 0x2000000: the robot, soldiers...): 0x428380(part, info, table,
//!   frame) builds each part's matrix from six channels (Euler angles, 4096 a turn, and
//!   offsets) times its parent's. Its hook runs it for both frames and blends the two matrices.
//!
//! When a frame changes at game time t (noted in the game's own frame), the pose moves from the
//! old frame to the new over the time between the last two changes (at most `HOLD`), starting
//! a game frame before t: the frame's places are reached at t too (`fps.rs` shows each frame's
//! places at its game time). A change to another animation (a soldier starts to fall) is
//! blended the same way; another model in the record, or a record not drawn in the last frames,
//! starts without a blend.
//!
//! REG_DWORD `AnimationInterpolation` (default on), `FCOP_ANIM=0/1`; in the Advanced Graphics
//! dialog. Only with the higher frame rates (pictures between frames). `FCOP_ANIM_LOG=1` logs
//! how often frames change.

use super::light::Setting;
use super::{fps, mem};
use crate::rt::{Cpu, ESP, call_original};
use crate::ver::Us;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

pub const MODEL_DRAW: Us = Us(0x4280a0);
pub const PART_MATRIX: Us = Us(0x428380);

static SETTING: Setting = Setting::with_default("AnimationInterpolation", "FCOP_ANIM", true);

pub fn enabled() -> bool {
    SETTING.get()
}

/// The Advanced Graphics dialog's OK: saved, and used from the next picture on.
pub fn set_enabled(on: bool) {
    SETTING.set(on);
}

/// Guest memory of ours for the blended vertex and normal lists (mapped at start; beside the
/// thunks, not in the game's heap: savestates compare its blocks).
pub const SCRATCH: u32 = 0x7e00_0000;
pub const SCRATCH_SIZE: u32 = 0x4_0000;
/// The most vertices (or normals) a blended list may have: two lists fit.
const MAX_POINTS: u32 = (SCRATCH_SIZE / 2 - 4) / 8;

/// The model's flag for models in parts.
const IN_PARTS: u32 = 0x200_0000;
/// The ticks of a game frame (`fps.rs`).
const FRAME: f64 = 8.0;
/// The longest a change of frame takes (ticks): after a longer pause it takes as long as the
/// last change before (a walk that starts moves as fast as walks did).
const HOLD: f64 = 32.0;

/// One draw record's animation: its model, the last frame changes (game time, frame, how long
/// the move to it takes), the game time it was last drawn, and the last move's duration.
struct Track {
    model: u32,
    keys: VecDeque<(f64, i16, f64)>,
    seen: f64,
    last: f64,
}

static TRACKS: Mutex<Option<HashMap<u32, Track>>> = Mutex::new(None);

/// The blend of the record being drawn (from, to, fraction), for the part hook.
static BLEND: Mutex<Option<(i16, i16, f64)>> = Mutex::new(None);

/// A savestate was loaded (or a mission ends): the frames kept are of another time.
pub fn forget() {
    *TRACKS.lock().unwrap() = None;
}

fn logging() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("FCOP_ANIM_LOG").is_some_and(|v| v != "0"))
}

/// Durations of frame changes seen (ticks, rounded), logged every few seconds.
static STATS: Mutex<(u32, Vec<u32>)> = Mutex::new((0, Vec::new()));
/// Blended draws since the last log: models in parts, vertex lists.
static BLENDED: Mutex<[u32; 2]> = Mutex::new([0; 2]);

impl Track {
    fn new(model: u32, frame: i16, t: f64) -> Track {
        Track { model, keys: VecDeque::from([(t, frame, FRAME)]), seen: t, last: FRAME }
    }

    /// The game's own frame drew this record with `frame` at game time `t`.
    fn note(&mut self, model: u32, frame: i16, t: f64) {
        // another model, a record not drawn in the last frames, a clock that started again
        if model != self.model || t > self.seen + 2.0 * FRAME + 0.5 || t < self.seen {
            *self = Track::new(model, frame, t);
            return;
        }
        self.seen = t;
        let &(t0, f0, _) = self.keys.back().unwrap();
        if frame == f0 || t <= t0 {
            return;
        }
        let interval = t - t0;
        if logging() {
            STATS.lock().unwrap().1.push(interval.round() as u32);
        }
        // after a pause as long as the last move
        let d = if interval <= HOLD { interval } else { self.last };
        self.last = d;
        self.keys.push_back((t, frame, d));
        if self.keys.len() > 3 {
            self.keys.pop_front();
        }
    }

    /// The pose at game time `s`: frames from and to, and how far between (0...1).
    fn pose(&self, s: f64) -> (i16, i16, f64) {
        // the latest change whose move has started (a frame before its time)
        let n = (1..self.keys.len()).rev().find(|&n| self.keys[n].0 - FRAME <= s);
        let Some(n) = n else {
            let f = self.keys[0].1;
            return (f, f, 0.0);
        };
        let (_, f0, _) = self.keys[n - 1];
        let (t1, f1, mut d) = self.keys[n];
        // the next change, when it is known, ends this one's move
        if let Some(&(t2, _, _)) = self.keys.get(n + 1) {
            d = d.min(t2 - t1);
        }
        let f = ((s - (t1 - FRAME)) / d.max(1.0)).clamp(0.0, 1.0);
        if f >= 1.0 { (f1, f1, 0.0) } else { (f0, f1, f) }
    }
}

/// The game's own frame drew a record: noted.
fn note(record: u32, model: u32, frame: i16, t: f64) {
    let mut tracks = TRACKS.lock().unwrap();
    let tracks = tracks.get_or_insert_with(HashMap::new);
    match tracks.get_mut(&record) {
        Some(tr) => tr.note(model, frame, t),
        None => {
            tracks.insert(record, Track::new(model, frame, t));
        }
    }
    // records not drawn for a while (destroyed things, places out of sight)
    if tracks.len() > 4096 {
        tracks.retain(|_, tr| tr.seen > t - 4.0 * HOLD);
    }
}

fn pose(record: u32, model: u32, s: f64) -> Option<(i16, i16, f64)> {
    let tracks = TRACKS.lock().unwrap();
    let tr = tracks.as_ref()?.get(&record)?;
    (tr.model == model).then(|| tr.pose(s))
}

fn lerp(a: i16, b: i16, f: f64) -> i16 {
    (a as f64 + (b as f64 - a as f64) * f).round() as i16
}

/// The list of `frame` in a model's table at `table` (u32 count, then 8-byte points).
fn list(table: u32, frame: i16) -> u32 {
    mem().rd32(table.wrapping_add(4 + 4 * frame as i32 as u32))
}

/// Blend list `a` into `b` at `out`; false when they do not match.
fn blend_list(a: u32, b: u32, f: f64, out: u32) -> bool {
    let m = mem();
    let n = m.rd32(a);
    if a == 0 || b == 0 || n != m.rd32(b) || n > MAX_POINTS {
        return false;
    }
    m.wr32(out, n);
    for k in 0..n {
        let (pa, pb, po) = (a + 4 + 8 * k, b + 4 + 8 * k, out + 4 + 8 * k);
        for i in 0..3 {
            m.wr16(po + 2 * i, lerp(m.rd16(pa + 2 * i) as i16, m.rd16(pb + 2 * i) as i16, f) as u16);
        }
        m.wr16(po + 6, m.rd16(pb + 6));
    }
    true
}

/// model_draw 0x4280a0(record, flags, mode).
pub fn model_draw(c: &mut Cpu) {
    let m = mem();
    let record = m.rd32(c.r[ESP] + 4);
    let model = if record != 0 { m.rd32(record) } else { 0 };
    let Some(s) = (model != 0 && enabled()).then(fps::shown_time).flatten() else {
        call_original(c, MODEL_DRAW.at());
        return;
    };
    let frame = m.rd16(record + 0x48) as i16;
    if fps::own_frame() {
        note(record, model, frame, fps::game_time());
    }
    let Some((from, to, f)) = pose(record, model, s) else {
        call_original(c, MODEL_DRAW.at());
        return;
    };
    m.wr16(record + 0x48, to as u16);
    // table entries pointed at our lists while drawn: (address, old value)
    let mut swapped = Vec::new();
    if f > 0.0 && from != to {
        if m.rd32(model + 0xc) & IN_PARTS != 0 {
            *BLEND.lock().unwrap() = Some((from, to, f));
            BLENDED.lock().unwrap()[0] += 1;
        } else {
            BLENDED.lock().unwrap()[1] += 1;
            for (k, field) in [0x1c, 0x20].into_iter().enumerate() {
                let table = m.rd32(model + field);
                let out = SCRATCH + k as u32 * SCRATCH_SIZE / 2;
                if table != 0 && blend_list(list(table, from), list(table, to), f, out) {
                    let at = table.wrapping_add(4 + 4 * to as i32 as u32);
                    swapped.push((at, m.rd32(at)));
                    m.wr32(at, out);
                }
            }
        }
    }
    call_original(c, MODEL_DRAW.at());
    *BLEND.lock().unwrap() = None;
    for &(at, old) in swapped.iter().rev() {
        m.wr32(at, old);
    }
    m.wr16(record + 0x48, frame as u16);
}

/// The parts' matrices 0x428380 writes (0x30 bytes a part): 3x3 in 16.16, then the place.
const PART_MATRICES: Us = Us(0x4a05c0);

/// 0x428380(part, info, table, frame): a part's matrix for the frame (local rotation and offset
/// from six channels, times its parent's). While a record's pose is blended it runs for both
/// frames and the two matrices are blended: rotations as quaternions (the channels are Euler
/// angles, many near half a turn: blended one by one, poses the same in both frames turned
/// wildly in between), places straight.
pub fn part_matrix(c: &mut Cpu) {
    let m = mem();
    let esp = c.r[ESP];
    let frame = m.rd32(esp + 0x10) as i16;
    let blend = *BLEND.lock().unwrap();
    let Some((from, _, f)) = blend.filter(|b| b.1 == frame) else {
        call_original(c, PART_MATRIX.at());
        return;
    };
    let part = m.rd32(esp + 4);
    let out = PART_MATRICES.at() + 0x30 * part;
    // the callee may write its argument slots: kept for the second run
    let regs = c.r;
    let stack: Vec<u32> = (0..5).map(|k| m.rd32(esp + 4 * k)).collect();
    m.wr32(esp + 0x10, from as i32 as u32);
    call_original(c, PART_MATRIX.at());
    let a: [i32; 12] = std::array::from_fn(|k| m.rd32(out + 4 * k as u32) as i32);
    c.r = regs;
    for (k, &v) in stack.iter().enumerate() {
        m.wr32(esp + 4 * k as u32, v);
    }
    call_original(c, PART_MATRIX.at());
    let b: [i32; 12] = std::array::from_fn(|k| m.rd32(out + 4 * k as u32) as i32);
    for (k, v) in blend_matrix(&a, &b, f).into_iter().enumerate() {
        m.wr32(out + 4 * k as u32, v as u32);
    }
}

/// A 3x3 matrix (16.16, rows) and place blended: the rotation by quaternions (with the scale
/// apart), the place straight.
fn blend_matrix(a: &[i32; 12], b: &[i32; 12], f: f64) -> [i32; 12] {
    let mat = |x: &[i32; 12]| -> [[f64; 3]; 3] { std::array::from_fn(|r| std::array::from_fn(|c| x[3 * r + c] as f64 / 65536.0)) };
    let (ma, mb) = (mat(a), mat(b));
    let scale = |m: &[[f64; 3]; 3]| (m.iter().map(|r| r.iter().map(|v| v * v).sum::<f64>().sqrt()).sum::<f64>() / 3.0).max(1e-9);
    let (sa, sb) = (scale(&ma), scale(&mb));
    let qa = quat(&ma.map(|r| r.map(|v| v / sa)));
    let mut qb = quat(&mb.map(|r| r.map(|v| v / sb)));
    if qa.iter().zip(&qb).map(|(x, y)| x * y).sum::<f64>() < 0.0 {
        qb = qb.map(|v| -v);
    }
    let q = slerp(qa, qb, f);
    let s = sa + (sb - sa) * f;
    let r = matrix(q);
    let mut out = [0; 12];
    for i in 0..9 {
        out[i] = (r[i / 3][i % 3] * s * 65536.0).round() as i32;
    }
    for i in 9..12 {
        out[i] = (a[i] as f64 + (b[i] as f64 - a[i] as f64) * f).round() as i32;
    }
    out
}

/// A rotation matrix's quaternion (w, x, y, z).
fn quat(m: &[[f64; 3]; 3]) -> [f64; 4] {
    let t = m[0][0] + m[1][1] + m[2][2];
    let q = if t > 0.0 {
        let s = (t + 1.0).sqrt() * 2.0;
        [0.25 * s, (m[2][1] - m[1][2]) / s, (m[0][2] - m[2][0]) / s, (m[1][0] - m[0][1]) / s]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [(m[2][1] - m[1][2]) / s, 0.25 * s, (m[0][1] + m[1][0]) / s, (m[0][2] + m[2][0]) / s]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [(m[0][2] - m[2][0]) / s, (m[0][1] + m[1][0]) / s, 0.25 * s, (m[1][2] + m[2][1]) / s]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [(m[1][0] - m[0][1]) / s, (m[0][2] + m[2][0]) / s, (m[1][2] + m[2][1]) / s, 0.25 * s]
    };
    let n = q.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-12);
    q.map(|v| v / n)
}

fn matrix([w, x, y, z]: [f64; 4]) -> [[f64; 3]; 3] {
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
        [2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x)],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

fn slerp(a: [f64; 4], b: [f64; 4], f: f64) -> [f64; 4] {
    let dot = a.iter().zip(&b).map(|(x, y)| x * y).sum::<f64>().clamp(-1.0, 1.0);
    let (wa, wb) = if dot > 0.9995 {
        (1.0 - f, f)
    } else {
        let th = dot.acos();
        (((1.0 - f) * th).sin() / th.sin(), (f * th).sin() / th.sin())
    };
    let q: [f64; 4] = std::array::from_fn(|i| a[i] * wa + b[i] * wb);
    let n = q.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-12);
    q.map(|v| v / n)
}

/// `FCOP_ANIM_LOG=1`: how long frames last (ticks), every few seconds (called each own frame).
pub fn log_frame() {
    if !logging() {
        return;
    }
    let mut s = STATS.lock().unwrap();
    s.0 += 1;
    if s.0 >= 300 {
        let mut hist: std::collections::BTreeMap<u32, u32> = Default::default();
        for &d in &s.1 {
            *hist.entry(d).or_default() += 1;
        }
        let tracks = TRACKS.lock().unwrap().as_ref().map_or(0, |t| t.len());
        let blended = std::mem::take(&mut *BLENDED.lock().unwrap());
        eprintln!("anim: {tracks} records, blended draws (parts, lists) {blended:?}, frame changes by ticks: {hist:?}");
        *s = (0, Vec::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(keys: &[(f64, i16)]) -> Track {
        let mut tr = Track::new(1, keys[0].1, keys[0].0);
        for &(t, f) in &keys[1..] {
            // drawn every frame in between
            let mut s = tr.seen + FRAME;
            while s < t {
                tr.note(1, tr.keys.back().unwrap().1, s);
                s += FRAME;
            }
            tr.note(1, f, t);
        }
        tr
    }

    #[test]
    fn every_frame_moves_with_the_places() {
        let tr = track(&[(0.0, 0), (8.0, 1), (16.0, 2)]);
        // the move to frame 2 runs from game time 8 to 16, as the places do
        assert_eq!(tr.pose(12.0), (1, 2, 0.5));
        assert_eq!(tr.pose(16.0), (2, 2, 0.0));
        assert_eq!(tr.pose(4.0), (0, 1, 0.5));
    }

    #[test]
    fn slow_frames_take_their_time() {
        let tr = track(&[(0.0, 0), (24.0, 1), (48.0, 2)]);
        // from 40 (a frame before 48) over 24 ticks
        assert_eq!(tr.pose(52.0), (1, 2, 0.5));
        assert_eq!(tr.pose(64.0), (2, 2, 0.0));
    }

    #[test]
    fn a_known_next_change_ends_the_move() {
        let tr = track(&[(0.0, 0), (24.0, 1), (32.0, 2)]);
        // the move to 1 (from 16, 24 ticks) is cut to the 8 ticks before the next starts
        assert_eq!(tr.pose(20.0), (0, 1, 0.5));
    }

    #[test]
    fn after_a_pause_as_fast_as_before() {
        let tr = track(&[(0.0, 0), (16.0, 1), (200.0, 2)]);
        assert_eq!(tr.pose(200.0), (1, 2, 0.5));
    }

    #[test]
    fn matrices_blend_as_rotations() {
        // a quarter turn about y, written as two Euler forms would be the same matrix
        let one = 65536;
        let id = [one, 0, 0, 0, one, 0, 0, 0, one, 0, 0, 0];
        let quarter = [0, 0, one, 0, one, 0, -one, 0, 0, 160, 0, 0];
        let half = blend_matrix(&id, &quarter, 0.5);
        let c = (0.5f64.sqrt() * 65536.0).round() as i32;
        assert_eq!(half[..9], [c, 0, c, 0, one, 0, -c, 0, c]);
        assert_eq!(half[9..], [80, 0, 0]);
        assert_eq!(blend_matrix(&quarter, &quarter, 0.3)[..9], quarter[..9]);
    }
}
