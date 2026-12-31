//! The memory a program shares with those it started (ADR-0542): `board` says
//! what is in it. It is made when the first one is to be started, by WolfOS's
//! `SHM_CREATE`, for all that will ever be started from there.

use core::sync::atomic::{AtomicU8, AtomicU32};

use crate::global::Global;
use wolfos::sys;
use wolfos_linuxabi::{
    errno::*,
    family::{BYTES, Board, NOBODY, PAGES, Stage, WORDS},
};

struct Family {
    board: Board<'static>,
    region: u64,
    /// Where this one is woken; 0 if there was none left.
    port: u64,
    /// When it was last seen after who has ended.
    looked: u64,
}

static FAMILY: Global<Option<Family>> = Global::new(None);

pub fn board() -> Option<Board<'static>> {
    FAMILY.get().as_ref().map(|family| family.board)
}
/// If there is anybody else.
pub fn others() -> Option<Board<'static>> {
    board().filter(|board| !board.is_alone())
}
pub fn region() -> u64 {
    FAMILY.get().as_ref().map_or(0, |family| family.region)
}

fn pause() {
    wolfos::call(sys::YIELD, 0, 0, 0);
}

fn attach(region: u64, me: usize) -> Result<(), u64> {
    let at = wolfos::shm_attach(region, true)?;
    // SAFETY: shared memory of so many pages, zero at first, that stays where it
    // is until this process ends. All of the family use it by atomics only.
    let (words, bytes) = unsafe { (core::slice::from_raw_parts(at.cast::<AtomicU32>(), WORDS), core::slice::from_raw_parts(at.add(WORDS * 4).cast::<AtomicU8>(), BYTES)) };
    let board = Board::new(words, bytes, me, pause).ok_or(EINVAL)?;
    let port = wolfos::port_create("").unwrap_or(0);
    board.set_port(port);
    *FAMILY.get() = Some(Family { board, region, port, looked: 0 });
    Ok(())
}

/// The family this process has, or a new one.
pub fn found() -> Result<Board<'static>, u64> {
    if let Some(board) = board() {
        return Ok(board);
    }
    let region = wolfos::shm_create(PAGES as u64).map_err(|_| EAGAIN)?;
    wolfos::shm_grant(region, 0, Some(true))?;
    attach(region, 0)?;
    let board = board().ok_or(EAGAIN)?;
    crate::terminal::is_shared(&board.terminal());
    board.enter(NOBODY, 0, 0);
    board.is(0, wolfos::pid() as u32);
    board.set_stage(Stage::Own);
    Ok(board)
}

/// The one this process was made for.
pub fn join(region: u64, me: usize) -> Result<Board<'static>, u64> {
    attach(region, me)?;
    board().ok_or(EINVAL)
}

/// Something changed that others may wait for.
pub fn tell() {
    if let Some(board) = board() {
        board.tells();
        for port in board.sleepers() {
            // A full one is awake already.
            let _ = wolfos::port_send(port, b"!");
        }
    }
}

/// Once a tick: is it time to see who has ended?
pub fn is_time() -> bool {
    let now = wolfos::ticks();
    FAMILY.get().as_mut().is_some_and(|family| core::mem::replace(&mut family.looked, now) != now)
}

/// What was known of the world and of the family when everything was looked at last.
static KNOWN: Global<(u64, u32)> = Global::new((0, 0));

/// Rest until something happens to this process, or so many ticks (ADR-0567).
/// Everything is looked at after it.
pub fn rest(ticks: u64) {
    let port = FAMILY.get().as_ref().map_or(0, |family| family.port);
    let known = &mut *KNOWN.get();
    let Some(board) = others() else {
        known.0 = wolfos::rest(ticks, known.0);
        return;
    };
    // Without a port nobody can wake it.
    let ticks = if port == 0 { 1 } else { ticks };
    board.sleeps(true);
    if board.news() == known.1 {
        known.0 = wolfos::rest(ticks, known.0);
    }
    if board.sleeps(false) {
        let mut word = [0; 64];
        while let Ok(Some(_)) = wolfos::port_receive(port, &mut word, 0) {}
    }
    known.1 = board.news();
}
