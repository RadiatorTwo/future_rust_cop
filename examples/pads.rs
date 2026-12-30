//! Lists the gamepads gilrs finds and logs their input with the raw codes behind it:
//! `cargo run --release --example pads [seconds]` (default 30). For pads that do not work.

use gilrs::{EventType, Gilrs};
use std::time::{Duration, Instant};

fn main() {
    let secs: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(30);
    let mut g = Gilrs::new().expect("gilrs");
    let end = Instant::now() + Duration::from_secs(secs);
    let mut seen = std::collections::HashSet::new();
    println!("listening {secs} s, press buttons and move sticks");
    while Instant::now() < end {
        while let Some(e) = g.next_event() {
            let p = g.gamepad(e.id);
            if seen.insert(e.id) || matches!(e.event, EventType::Connected) {
                println!(
                    "pad {}: \"{}\" (os name \"{}\") USB {:04x}:{:04x} uuid {} mapping {:?} ({:?})",
                    e.id,
                    p.name(),
                    p.os_name(),
                    p.vendor_id().unwrap_or(0),
                    p.product_id().unwrap_or(0),
                    p.uuid().iter().map(|b| format!("{b:02x}")).collect::<String>(),
                    p.mapping_source(),
                    p.map_name(),
                );
            }
            match e.event {
                EventType::AxisChanged(_, v, _) | EventType::ButtonChanged(_, v, _) if v.abs() < 0.2 => {}
                ev => println!("  pad {}: {ev:?}", e.id),
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    for (id, p) in g.gamepads() {
        println!("still connected: pad {id} \"{}\" mapping {:?}", p.name(), p.mapping_source());
    }
}
