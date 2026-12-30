//! Gamepads on Android. gilrs has no Android backend, and winit turns a pad's motion events
//! into touches. Our winit (`vendor/winit`, PATCH-NOTES.md) offers every input event to `hook`
//! first: events from a gamepad or joystick are taken here (sticks, triggers and hat from
//! motion events, buttons from key events) and `dinput` reads the pads with `pads`, as it reads
//! the DualSense over HID on Windows.
//!
//! Android sends nothing when a pad is unplugged: a pad stays listed (at rest) once it was used.

use std::sync::Mutex;
use winit::platform::android::activity::input::{Axis, InputEvent, KeyAction, Keycode, MotionAction, Source};

/// A pad seen: Android's device id, our number, its name, state, buttons pressed since `pads`.
struct Slot {
    device: i32,
    n: usize,
    name: &'static str,
    stick: [f32; 4],
    /// triggers from their axes (left, right), 0...1
    triggers: [f32; 2],
    /// the hat (D-pad as axes) as our buttons 11...14
    hat: u32,
    /// buttons from key events (our numbers, D-pad keys too)
    keys: u32,
    start: bool,
    pressed: u32,
}

impl Slot {
    fn buttons(&self) -> u32 {
        let t = |v: f32| (v > 0.3) as u32;
        t(self.triggers[1]) | t(self.triggers[0]) << 1 | self.hat | self.keys
    }
}

static SLOTS: Mutex<Vec<Slot>> = Mutex::new(Vec::new());

/// Our button for a key code (`dinput`'s order: 0 RT, 1 LT, 2 B, 3 A, 4 X, 5 Y, 6 LB, 7 RB,
/// 8 Back, 9 R3, 10 L3, 11...14 D-pad up, down, left, right); None for Start (and others).
fn button(k: Keycode) -> Option<u32> {
    Some(match k {
        Keycode::ButtonR2 => 0,
        Keycode::ButtonL2 => 1,
        Keycode::ButtonB => 2,
        Keycode::ButtonA => 3,
        Keycode::ButtonX => 4,
        Keycode::ButtonY => 5,
        Keycode::ButtonL1 => 6,
        Keycode::ButtonR1 => 7,
        Keycode::ButtonSelect => 8,
        Keycode::ButtonThumbr => 9,
        Keycode::ButtonThumbl => 10,
        Keycode::DpadUp => 11,
        Keycode::DpadDown => 12,
        Keycode::DpadLeft => 13,
        Keycode::DpadRight => 14,
        _ => return None,
    })
}

/// Android's SOURCE_GAMEPAD bit (gamepads' key events: their source is often gamepad and
/// keyboard together, which `Source` has no variant for).
const GAMEPAD: u32 = 0x400;

fn from_pad(s: Source) -> bool {
    u32::from(s) & GAMEPAD == GAMEPAD || s.is_joystick_class()
}

fn log_on() -> bool {
    std::env::var("FCOP_PAD_LOG").is_ok_and(|v| v != "0")
}

/// The slot of `device`, made at its first event.
fn slot(slots: &mut Vec<Slot>, device: i32) -> &mut Slot {
    if let Some(k) = slots.iter().position(|s| s.device == device) {
        return &mut slots[k];
    }
    let n = slots.len();
    let name: &'static str = Box::leak(format!("Gamepad {}", n + 1).into_boxed_str());
    super::log!("pad: Android gamepad, device {device}: {name}");
    slots.push(Slot { device, n, name, stick: [0.0; 4], triggers: [0.0; 2], hat: 0, keys: 0, start: false, pressed: 0 });
    slots.last_mut().unwrap()
}

/// winit's input hook: true when the event is a pad's (taken).
fn hook(e: &InputEvent<'_>) -> bool {
    match e {
        InputEvent::MotionEvent(m) if m.source().is_joystick_class() => {
            if m.action() != MotionAction::Move {
                return true;
            }
            let p = m.pointer_at_index(0);
            let a = |axis| p.axis_value(axis);
            let mut slots = SLOTS.lock().unwrap();
            let s = slot(&mut slots, m.device_id());
            s.stick = [a(Axis::X), a(Axis::Y), a(Axis::Z), a(Axis::Rz)];
            s.triggers = [a(Axis::Ltrigger).max(a(Axis::Brake)), a(Axis::Rtrigger).max(a(Axis::Gas))];
            let (hx, hy) = (a(Axis::HatX), a(Axis::HatY));
            s.hat = ((hy < -0.5) as u32) << 11 | ((hy > 0.5) as u32) << 12 | ((hx < -0.5) as u32) << 13 | ((hx > 0.5) as u32) << 14;
            s.pressed |= s.buttons();
            // a real pad in use: the touch controls step aside
            if s.buttons() != 0 || s.stick.iter().any(|v| v.abs() > 0.5) {
                super::touchpad::hide();
            }
            true
        }
        InputEvent::KeyEvent(k) if from_pad(k.source()) => {
            let code = k.key_code();
            // Back stays the phone's (Escape)
            if code == Keycode::Back {
                return false;
            }
            let down = match k.action() {
                KeyAction::Down => true,
                KeyAction::Up => false,
                _ => return true,
            };
            let mut slots = SLOTS.lock().unwrap();
            let s = slot(&mut slots, k.device_id());
            if log_on() && k.repeat_count() == 0 {
                super::log!("pad: device {} key {code:?} {}", k.device_id(), if down { "down" } else { "up" });
            }
            match (code, button(code)) {
                (Keycode::ButtonStart, _) => s.start = down,
                (_, Some(b)) if down => {
                    super::touchpad::hide();
                    s.keys |= 1 << b;
                    s.pressed |= 1 << b;
                }
                (_, Some(b)) => s.keys &= !(1 << b),
                // other keys of a pad (Mode, ...) go nowhere
                _ => {}
            }
            true
        }
        _ => false,
    }
}

/// Take pads' input from winit from now on (before the window opens).
pub fn start() {
    winit::platform::android::set_input_hook(hook);
}

/// The pads seen: number, name, state, buttons pressed since the last call (also those
/// released again).
pub fn pads() -> Vec<(usize, &'static str, super::dinput::Pad, u32)> {
    let mut slots = SLOTS.lock().unwrap();
    slots
        .iter_mut()
        .map(|s| {
            let pad = super::dinput::Pad { stick: s.stick, buttons: s.buttons(), start: s.start };
            (s.n, s.name, pad, std::mem::take(&mut s.pressed))
        })
        .collect()
}
