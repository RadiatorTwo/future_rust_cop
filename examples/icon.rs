//! The macOS app's icon (`tools/macos-app.sh`): the largest picture of `assets/fcop.ico`.
//! `cargo run --release --example icon -- icon.png` writes it.
fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "icon.png".into());
    std::fs::write(&out, fcop::icon::png().expect("no PNG in assets/fcop.ico")).unwrap();
}
