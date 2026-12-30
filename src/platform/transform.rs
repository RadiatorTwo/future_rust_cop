//! A binding of its own for the transform (issue #67). The game transforms the robot while
//! Action and Change Target are both held: robot_physics 0x442120 tests the robot's control
//! bits 0x2000000 and 0x800000 (at 0x4421a3), which 0x4464e0 makes from read_controls'
//! 0x400000 (Action) and 0x800000 (Change Target).
//!
//! Each player's binding table (0x511c20 / 0x511ca0) has room for 16 (device, key) pairs and
//! the game uses 14; its profiles (0x48afb8 / 0x48b120, 0x78 bytes each) hold 15, the 15th
//! (0, 0), and controls_default 0x417aa0 copies all 15. The 15th pair is ours: Transform.
//! read_controls 0x416120 is hooked: while that binding is down (asked through binding_down,
//! so the pad's own bindings count too) both bits are set, as if both keys were held, so a
//! network game's packets carry it as they carry the two keys.
//!
//! controls.txt and gamepad.txt keep their 28 lines (14 per player, the game reads only those)
//! and get two more: player 1's Transform, then player 2's. A file without them gets the
//! chosen profile's. The Controller dialog shows a "Transform" row below Camera Key
//! (`extend.rs`, boxes `TRANSFORM_BOXES`): a click there makes it the box the game's key hook
//! and pad capture write into ([0x498cf8]); at OK its texts are kept and parsed into the table
//! when the game saves.

use crate::ver::Us;
use super::{alloc, cstr, dinput, free, game_dir, gamepad, guest_call, log, mem, put_cstr};
use crate::rt::{call_original, Cpu, EAX, ESP};
use std::sync::Mutex;

pub const READ_CONTROLS: Us = Us(0x416120);
pub const CONTROLS_DEFAULT: Us = Us(0x417aa0);
/// The players' binding tables, 0x80 bytes apart, and the Transform pair's place in each.
const BINDINGS: Us = Us(0x511c20);
const TABLE_SIZE: u32 = 0x80;
pub const SLOT: u32 = 14;
const OFFSET: u32 = 8 * SLOT;
/// read_controls' Action and Change Target bits.
const BITS: u32 = 0x40_0000 | 0x80_0000;
/// The game's profile choice per player.
const PROFILE_CHOICES: Us = Us(0x4a01b0);
const FILE: &str = "controls.txt";
/// The lines in controls.txt before ours.
pub const GAME_LINES: usize = 28;

/// Defaults: player 1's keyboard C, player 2's NumPad3 (keys neither keyboard profile uses),
/// every pad profile L3 (button 10, free in all of them).
pub const KEYBOARD: [u32; 2] = [b'C' as u32, 0x63];
pub const PAD_BUTTON: u32 = 10;
const PROFILES: [Us; 2] = [Us(0x48afb8), Us(0x48b120)];
const PROFILE_SIZE: u32 = 0x78;

/// The Controller dialog's two box texts at its OK, until the game saves.
static PENDING: Mutex<Option<[String; 2]>> = Mutex::new(None);

/// Player p's Transform pair in the game's table.
fn entry(p: u32) -> u32 {
    BINDINGS.at() + TABLE_SIZE * p + OFFSET
}

/// The Transform pair in the game's profiles (at start, as `user32::single_player_keys`).
pub fn set_profiles() {
    let m = mem();
    for (p, profiles) in PROFILES.into_iter().enumerate() {
        for choice in 0..3 {
            let b = profiles.at() + choice * PROFILE_SIZE + OFFSET;
            let (device, key) = if choice == 0 { (0, KEYBOARD[p]) } else { (1, PAD_BUTTON) };
            m.wr32(b, device);
            m.wr32(b + 4, key);
        }
    }
}

/// read_controls hook: the Transform binding held is Action and Change Target held.
pub fn read_controls(c: &mut Cpu) {
    let player = mem().rd32(c.r[ESP] + 4);
    call_original(c, READ_CONTROLS.at());
    if player > 1 {
        return;
    }
    let (registers, flags) = (c.r, (c.cf, c.pf, c.zf, c.sf, c.of, c.df));
    let down = guest_call(c, gamepad::BINDING_DOWN.at(), &[player, entry(player)]) & 0xff != 0;
    c.r = registers;
    (c.cf, c.pf, c.zf, c.sf, c.of, c.df) = flags;
    if down {
        c.r[EAX] |= BITS;
    }
    c.r[EAX] = map_pan(player, c.r[EAX]);
}

/// The map (issue #80): 0x405cb0 pans it left/right with Turn (0x10000000 left, 0x20000000
/// right) and up/down with Forward/Back. Our Xbox profile turns with the right stick, so the
/// map took one axis from each stick. While the player's map is open (robot data +0x310, which
/// the mission frame 0x407360 toggles at each map press; game logic waits meanwhile) Jink left
/// / right (0x100000 / 0x200000: the left stick's X there, A / D on the keyboard) pan too,
/// and the right stick in all four directions.
/// In a network game read_controls(0) is this computer's player, view [0x511fa0] & 0xf.
fn map_pan(player: u32, bits: u32) -> u32 {
    const PLAYERS: Us = Us(0x511fd0);
    const NET: Us = Us(0x511fa0);
    let m = mem();
    let net = m.rd32(NET.at()) as i32;
    let view = if net >= 0 { net as u32 & 0xf } else { player };
    let actor = m.rd32(PLAYERS.at() + 4 * view.min(1));
    let data = if actor != 0 { m.rd32(actor + 0xac) } else { 0 };
    if data == 0 || m.rd8(data + 0x310) == 0 {
        return bits;
    }
    let mut bits = bits;
    if bits & 0x10_0000 != 0 {
        bits |= 0x1000_0000;
    }
    if bits & 0x20_0000 != 0 {
        bits |= 0x2000_0000;
    }
    // the right stick pans both ways too, whatever it is bound to (y < 0 up: Forward)
    if let Some(pad) = dinput::player_pad(player) {
        const DEAD_ZONE: f32 = 0.25;
        let [_, _, x, y] = pad.stick;
        for (on, bit) in [(x < -DEAD_ZONE, 0x1000_0000), (x > DEAD_ZONE, 0x2000_0000),
                          (y < -DEAD_ZONE, 0x4000_0000), (y > DEAD_ZONE, 0x8000_0000)] {
            if on {
                bits |= bit;
            }
        }
    }
    bits
}

/// controls_default hook: after the game read controls.txt (or took the profiles), ours from
/// its two extra lines, else from the chosen profiles.
pub fn controls_default(c: &mut Cpu) {
    call_original(c, CONTROLS_DEFAULT.at());
    let text = std::fs::read_to_string(game_dir().join(FILE)).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let m = mem();
    for p in 0..2 {
        match lines.get(GAME_LINES + p as usize) {
            Some(line) => parse(c, line, entry(p)),
            None => {
                let choice = m.rd32(PROFILE_CHOICES.at() + 4 * p);
                let from = dinput::profile_table(p, choice) + OFFSET;
                m.wr32(entry(p), m.rd32(from));
                m.wr32(entry(p) + 4, m.rd32(from + 4));
            }
        }
    }
}

/// Which pair line k of controls.txt or gamepad.txt is: (player, action), action `SLOT` ours.
pub fn line_slot(k: usize) -> Option<(u32, u32)> {
    match k {
        k if k < GAME_LINES => Some((k as u32 / SLOT, k as u32 % SLOT)),
        k if k < GAME_LINES + 2 => Some(((k - GAME_LINES) as u32, SLOT)),
        _ => None,
    }
}

/// Read a binding's text into a pair ("Unbound": none).
pub fn parse(c: &mut Cpu, text: &str, pair: u32) {
    let m = mem();
    if text.trim().eq_ignore_ascii_case("Unbound") {
        m.wr32(pair, 0);
        m.wr32(pair + 4, 0);
        return;
    }
    let buf = alloc(0x80);
    put_cstr(buf, text.trim(), 0x80);
    guest_call(c, dinput::BINDING_PARSE.at(), &[buf, pair]);
    free(buf);
}

/// A pair's text, as controls.txt has it ("Unbound": none).
pub fn name(c: &mut Cpu, pair: u32) -> String {
    let m = mem();
    if m.rd32(pair) == 0 && m.rd32(pair + 4) == 0 {
        return "Unbound".into();
    }
    cstr(guest_call(c, dinput::BINDING_NAME.at(), &[pair]))
}

/// The two Transform lines of a table pair (both players, `TABLE_SIZE` apart).
pub fn lines(c: &mut Cpu, table: u32) -> String {
    (0..2).map(|p| name(c, table + TABLE_SIZE * p + OFFSET) + "\r\n").collect()
}

/// The Controller dialog opened: nothing pending.
pub fn dialog_open() {
    *PENDING.lock().unwrap() = None;
}

/// Its OK: the boxes' texts, parsed when the game saves (`save`).
pub fn dialog_ok(texts: [String; 2]) {
    *PENDING.lock().unwrap() = Some(texts);
}

/// Before the game's controls are saved (controls.txt or ours): the dialog's texts into the
/// game's table.
pub fn apply_pending(c: &mut Cpu) {
    let Some(texts) = PENDING.lock().unwrap().take() else { return };
    let registers = c.r;
    for (p, text) in texts.iter().enumerate() {
        parse(c, text, entry(p as u32));
    }
    c.r = registers;
}

/// After the game wrote controls.txt: our two lines after its 28.
pub fn append_to_controls(c: &mut Cpu) {
    let registers = c.r;
    let extra = lines(c, BINDINGS.at());
    c.r = registers;
    let path = game_dir().join(FILE);
    let Ok(mut text) = std::fs::read_to_string(&path) else { return };
    if !text.is_empty() && !text.ends_with('\n') {
        text += "\r\n";
    }
    text += &extra;
    if let Err(e) = std::fs::write(&path, text) {
        log!("warn: cannot save {FILE}: {e}");
    }
}

/// The Controller dialog's box for player p shows the Transform pair of `table` (a player's
/// bindings or a profile, as the game's profile_apply shows the other 14).
pub fn show(c: &mut Cpu, dialog: u32, player: u32, table: u32) {
    if player > 1 || table == 0 {
        return;
    }
    let registers = c.r;
    let text = name(c, table + OFFSET);
    c.r = registers;
    super::dialog::with(dialog, |d, _| {
        if let Some(b) = d.control(super::dialog::extend::TRANSFORM_BOXES[player as usize]) {
            b.text = text;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{line_slot, SLOT};

    #[test]
    fn transform_lines_follow_the_games_28() {
        assert_eq!(line_slot(0), Some((0, 0)));
        assert_eq!(line_slot(13), Some((0, 13)));
        assert_eq!(line_slot(14), Some((1, 0)));
        assert_eq!(line_slot(27), Some((1, 13)));
        assert_eq!(line_slot(28), Some((0, SLOT)));
        assert_eq!(line_slot(29), Some((1, SLOT)));
        assert_eq!(line_slot(30), None);
    }
}
