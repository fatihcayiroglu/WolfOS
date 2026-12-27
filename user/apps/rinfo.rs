//! WolfOS desktop application "rinfo" (ADR-0356), in Rust: what the
//! program sees of the system.
//!
//! It prints its pid and arguments, the clock, the root folder's entries,
//! and the size of docs/readme.txt found with SEEK, then sums a buffer it
//! maps and a list it grows to 400 KB, and exits 0, or with the step that went wrong.
#![no_std]
#![no_main]

#[macro_use]
extern crate wolfos;

use wolfos::alloc::{format, string::String, vec::Vec};

fn main(args: wolfos::Args) -> i32 {
    print!("rinfo: pid {}, args", wolfos::pid());
    for i in 0..args.len() {
        print!(" {}", args.get(i).unwrap_or("?"));
    }
    println!();
    println!("rinfo: tick {}", wolfos::ticks());
    let (mut folders, mut files) = (0, 0);
    if wolfos::each_entry("/", |_, folder| if folder { folders += 1 } else { files += 1 }).is_err() {
        return 1;
    }
    println!("rinfo: root has {} folders and {} files", folders, files);
    let Ok(mut readme) = wolfos::File::open("docs/readme.txt") else { return 2 };
    let Ok(size) = readme.seek(0, 2) else { return 3 };
    println!("rinfo: readme is {} bytes", size);
    let Ok(page) = wolfos::map(2, true) else { return 4 };
    // SAFETY: two fresh, zeroed, writable pages that MEM_MAP gave us.
    let buf = unsafe { core::slice::from_raw_parts_mut(page, 8192) };
    if buf.iter().any(|&b| b != 0) {
        return 5;
    }
    for (i, b) in buf.iter_mut().enumerate() {
        *b = i as u8;
    }
    let sum: u64 = buf.iter().map(|&b| b as u64).sum();
    if sum != 32 * (255 * 256 / 2) {
        return 6;
    }
    if wolfos::unmap(page, 2).is_err() {
        return 7;
    }
    // A list of 400 KB grown one number at a time, and a sorted copy.
    let mut numbers = Vec::new();
    for i in 0..100_000u32 {
        numbers.push(i.wrapping_mul(2_654_435_761));
    }
    let mut sorted = numbers.clone();
    sorted.sort_unstable();
    if sorted.windows(2).any(|w| w[0] >= w[1]) || numbers[3] != 3u32.wrapping_mul(2_654_435_761) {
        return 8;
    }
    let text = numbers[..3].iter().map(|n| format!("{n}")).collect::<Vec<String>>().join(" ");
    println!("rinfo: {} numbers from {}", sorted.len(), text);
    println!("rinfo: ok");
    0
}

entry!(main);
