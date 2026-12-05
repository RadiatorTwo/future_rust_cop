// Windows: the game's icon (../assets/fcop.rc) as a resource of fcop-launcher.exe.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../assets/fcop.ico");
        embed_resource::compile("../assets/fcop.rc", embed_resource::NONE).manifest_optional().unwrap();
    }
}
