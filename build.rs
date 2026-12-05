// macOS opens windows only on the main thread, so the game runs there: give it the 256 MB
// stack the other systems' game thread gets (main.rs).
// Windows: the icon (assets/fcop.rc) as a resource of fcop.exe.
fn main() {
    let os = std::env::var("CARGO_CFG_TARGET_OS");
    if os.as_deref() == Ok("macos") {
        println!("cargo:rustc-link-arg-bin=fcop=-Wl,-stack_size,0x10000000");
    }
    if os.as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=assets/fcop.ico");
        embed_resource::compile_for("assets/fcop.rc", ["fcop"], embed_resource::NONE).manifest_optional().unwrap();
    }
}
