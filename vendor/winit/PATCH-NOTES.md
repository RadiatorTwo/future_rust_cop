# winit 0.30.13, patched for fcop (Android only)

Used only by the Android build (`android/Cargo.toml`, `[patch.crates-io]`). The desktop builds
use winit from crates.io.

The change: `winit::platform::android::set_input_hook` lets the application see each input
event before winit does. When the hook returns true, winit drops the event. fcop uses it for
gamepads (`src/platform/android_pad.rs`). Without it, winit turns a stick's motion events into
touches and the pad's axes are lost.

Changed files: `src/platform/android.rs` (the function), `src/platform_impl/android/mod.rs`
(`INPUT_HOOK`, asked first in `handle_input_event`). Removed: examples, tests and docs (and
their entries in Cargo.toml).
