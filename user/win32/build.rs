//! `win32` is `win` (user/win/src) built for the processors' 32-bit mode
//! (ADR-0545). Windows' own functions are called another way there, `stdcall`,
//! which no name of a calling convention in Rust means in both modes; so the
//! sources are taken over with that one word changed. The C library's say
//! `efiapi`, which is right in both.

use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=../win/src");
    println!("cargo:rerun-if-changed=build.rs");
    taken(Path::new("../win/src"), Path::new(&env::var("OUT_DIR").unwrap()));
}

fn taken(from: &Path, to: &Path) {
    for file in fs::read_dir(from).expect("the sources of win") {
        let (file, name) = file.map(|file| (file.path(), file.file_name())).expect("a source of win");
        if file.is_dir() {
            fs::create_dir_all(to.join(&name)).expect("a folder of sources");
            taken(&file, &to.join(&name));
            continue;
        }
        let mut text = fs::read_to_string(&file).expect("a source of win").replace("extern \"win64\"", "extern \"stdcall\"");
        let is_all = name == "lib.rs";
        if is_all {
            // Taken in by src/lib.rs, which says these itself.
            text = text.lines().filter(|line| !line.starts_with("//!") && !line.starts_with("#![")).collect::<Vec<_>>().join("\n");
        }
        fs::write(if is_all { to.join("all.rs") } else { to.join(name) }, text).expect("write a source");
    }
}
