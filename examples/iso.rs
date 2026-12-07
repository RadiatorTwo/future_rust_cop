//! Lists the files of a CD image: `cargo run --release --example iso -- <file.iso|.bin>`;
//! with a file's path in the image (folders by `/`) and a path, copies that file out instead.

use fcop::iso::{Entry, Iso};

fn show(iso: &mut Iso, dir: &Entry, indent: usize) {
    for e in iso.list(dir).expect("cannot read the image") {
        println!("{:indent$}{}{} {}", "", e.name, if e.dir { "/" } else { "" }, e.size);
        if e.dir {
            show(iso, &e, indent + 2);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = args.first().expect("usage: iso <image> [<name> <out>]");
    let mut iso = Iso::open(path.as_ref()).expect("not a CD image");
    let root = iso.root();
    if let [_, name, out] = args.as_slice() {
        let mut f = root;
        for part in name.split('/') {
            f = iso.get(&f, part).expect("no such file");
        }
        let mut w = std::fs::File::create(out).expect("cannot write");
        iso.read(&f, &mut w).expect("cannot read the image");
        return;
    }
    show(&mut iso, &root, 0);
}
