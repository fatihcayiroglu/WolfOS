//! Links WolfStart above the kernels it starts, and puts the public keys it
//! trusts into its image: those in `boot/image-keys.txt`, or in the file that
//! `WOLFOS_IMAGE_KEYS` names, for a build of one's own.
use std::{env, fs, path::PathBuf};

const SECTOR: usize = 512;
const MAX_KEYS: usize = 13;

fn main() {
    println!("cargo:rustc-link-arg-bin=wolfos-start=--defsym=WOLFOS_BASE=0xffffffffc0000000");
    println!("cargo:rustc-link-arg-bin=wolfos-start=--strip-all");
    println!("cargo:rerun-if-changed=../kernel/arch/x86_64/linker.ld");
    println!("cargo:rerun-if-env-changed=WOLFOS_IMAGE_KEYS");
    let path = env::var("WOLFOS_IMAGE_KEYS").unwrap_or_else(|_| "../boot/image-keys.txt".into());
    println!("cargo:rerun-if-changed={path}");
    let text = fs::read_to_string(&path).unwrap_or_else(|why| panic!("{path}: {why}"));
    // As `wolfos_image::Keys` reads it.
    let mut sector = b"WolfStart keys 1\0\0\0\0".to_vec();
    let mut numbers = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        let (number, key) = line.split_once(' ').unwrap_or_else(|| panic!("{path}: {line:?} is not a number and a key"));
        let number: u32 = number.parse().unwrap_or_else(|_| panic!("{path}: {number:?} is no number"));
        let key = key.trim();
        assert!(key.len() == 64 && key.bytes().all(|digit| digit.is_ascii_hexdigit()), "{path}: {key:?} is not 64 hexadecimal digits");
        assert!(number != 0 && !numbers.contains(&number), "{path}: key number {number} is 0 or there twice");
        numbers.push(number);
        sector.extend(number.to_le_bytes());
        sector.extend((0..32).map(|at| u8::from_str_radix(&key[2 * at..2 * at + 2], 16).unwrap()));
    }
    assert!(numbers.len() <= MAX_KEYS, "{path}: more than {MAX_KEYS} keys");
    sector[16..20].copy_from_slice(&(numbers.len() as u32).to_le_bytes());
    sector.resize(SECTOR, 0);
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("keys.bin"), sector).unwrap();
}
