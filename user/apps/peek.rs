//! WolfOS desktop application "peek" (ADR-0357), in Rust: the client of
//! `board`.
//!
//! It finds the port "board", sends it the id of a port of its own, and
//! gets back the id of a region board granted it. It attaches the region
//! read-only and prints the note in it, checks that asking for write
//! access is refused, detaches and tells board it is done. Exit 0, or the
//! step that went wrong.
#![no_std]
#![no_main]

#[macro_use]
extern crate wolfos;

/// EACCES: the region is not ours to write.
const EACCES: u64 = 13;

fn main(_args: wolfos::Args) -> i32 {
    // board may still be starting: look for its port for a second.
    let mut board = Err(0);
    for _ in 0..10 {
        board = wolfos::port_lookup("board");
        if board.is_ok() {
            break;
        }
        wolfos::sleep(10);
    }
    let Ok(board) = board else { return 1 };
    let Ok(mine) = wolfos::port_create("") else { return 2 };
    if wolfos::port_send(board, &mine.to_le_bytes()).is_err() {
        return 3;
    }
    let mut message = [0u8; 64];
    let region = match wolfos::port_receive(mine, &mut message, 500) {
        Ok(Some((_, 8))) => u64::from_le_bytes(message[..8].try_into().unwrap_or([0; 8])),
        _ => return 4,
    };
    if wolfos::shm_attach(region, true) != Err(EACCES) {
        return 5;
    }
    let Ok(at) = wolfos::shm_attach(region, false) else { return 6 };
    // SAFETY: the kernel attached one readable page at `at`.
    let page = unsafe { core::slice::from_raw_parts(at, 4096) };
    let len = page.iter().position(|&b| b == 0).unwrap_or(0);
    let Ok(note) = core::str::from_utf8(&page[..len]) else { return 7 };
    println!("peek: region {:x} says \"{}\"", region, note);
    println!("peek: write access refused");
    if wolfos::shm_detach(at).is_err() || wolfos::port_send(board, b"done").is_err() {
        return 8;
    }
    if wolfos::port_close(mine).is_err() {
        return 9;
    }
    0
}

entry!(main);
