//! Host stand-in for the split session of `nvme_wolffs_smoke.rs`
//! (ADR-0238): the same changes, plan, power cut and output lines, run by
//! the real `wolffs.rs` on a disk image file instead of the NVMe namespace,
//! so the validator's predictions are tested against real WolfFS without
//! QEMU. Usage: wolffs_split_host IMAGE (the plan in its last block); it
//! prints the lines and writes the image back. Its constants must match
//! the kernel's, which the validator's tests check.
#[path = "../kernel/src/wolffs.rs"]
mod wolffs;
use wolffs::*;
use std::fmt::Write as _;

const SPLIT_FIRST_BOOT: u32 = 15;
const SPLIT_FILES: usize = 23;
const SPLIT_REMOVES: usize = SPLIT_FILES / 2;
const SPLIT_CHANGES: usize = SPLIT_FILES + SPLIT_REMOVES + 1;
const SPLIT_SMALL: usize = 500;
const SPLIT_LEN: usize = 5 * 512 - 3;
const SPLIT_SEED: u8 = 9;
const MAX_FILE: usize = 2560;

#[derive(Clone, Copy, PartialEq)] enum Tear { Nothing, FirstHalf, SecondHalf, Garbage, Whole }
fn tear_of(c: u32) -> Tear { [Tear::Nothing, Tear::FirstHalf, Tear::SecondHalf, Tear::Garbage, Tear::Whole][c as usize] }
fn tear_name(t: Tear) -> &'static str { match t { Tear::Nothing=>"nothing", Tear::FirstHalf=>"first_half", Tear::SecondHalf=>"second_half", Tear::Garbage=>"garbage", Tear::Whole=>"whole" } }

struct Dev { bytes: Vec<u8>, reads: u64, writes: u64, flushes: u64 }
impl Dev {
    fn read(&mut self, lba: u64, b: &mut [u8]) { self.reads += 1; let a = lba as usize*512; b.copy_from_slice(&self.bytes[a..a+512]); }
    fn write(&mut self, lba: u64, b: &[u8]) { self.writes += 1; let a = lba as usize*512; self.bytes[a..a+512].copy_from_slice(b); }
    fn flush(&mut self) { self.flushes += 1; }
}
struct Cut { dev: Dev, blocks: u64, armed: Option<(u32, Tear)>, change_writes: u32, off: bool, torn_lba: u64 }
impl Disk for Cut {
    fn block_size(&self) -> usize { 512 }
    fn blocks(&self) -> u64 { self.blocks }
    fn read(&mut self, lba: u64, b: &mut [u8]) -> Result<(), IoError> { if self.off || lba >= self.blocks { return Err(IoError) } self.dev.read(lba, b); Ok(()) }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        if self.off || lba >= self.blocks { return Err(IoError) }
        if let Some((at, tear)) = self.armed && at == self.change_writes {
            self.off = true; self.torn_lba = lba;
            let mut landed = vec![0u8; 512];
            if tear != Tear::Nothing {
                self.dev.read(lba, &mut landed);
                match tear { Tear::FirstHalf => landed[..256].copy_from_slice(&block[..256]), Tear::SecondHalf => landed[256..].copy_from_slice(&block[256..]), Tear::Garbage => landed.fill(0xa5), _ => landed.copy_from_slice(block) }
                self.dev.write(lba, &landed); self.dev.flush();
            }
            return Err(IoError);
        }
        self.dev.write(lba, block); self.change_writes += 1; Ok(())
    }
    fn flush(&mut self) -> Result<(), IoError> { if self.off { return Err(IoError) } self.dev.flush(); Ok(()) }
}
fn pattern_byte(i: usize, seed: u8) -> u8 { (i as u8).wrapping_mul(31).wrapping_add(seed) }
fn fill(out: &mut [u8], seed: u8) { for (i, b) in out.iter_mut().enumerate() { *b = pattern_byte(i, seed) } }
fn matches(b: &[u8], seed: u8) -> bool { b.iter().enumerate().all(|(i, &x)| x == pattern_byte(i, seed)) }
fn path(f: usize) -> String { format!("f{f:02}") }
fn split_state(done: usize) -> (u32, bool) {
    let written = done.min(SPLIT_FILES); let mut p = (1u32 << written) - 1;
    let removed = done.saturating_sub(SPLIT_FILES);
    for k in 0..removed.min(SPLIT_REMOVES) { p &= !(1 << (2*k+1)); }
    (p, done == SPLIT_CHANGES)
}
fn split_done(d: &mut Cut, s: &mut [u8], v: &Volume) -> Result<usize, &'static str> {
    let mut present = 0u32;
    for f in 0..SPLIT_FILES { if v.find(&path(f)).is_some() { present |= 1 << f; } }
    let split = v.find("split").is_some();
    let others = v.entries().count() - present.count_ones() as usize - usize::from(split);
    let done = (0..=SPLIT_CHANGES).find(|&x| split_state(x) == (present, split)).filter(|_| others == 0).ok_or("split_state_unknown")?;
    let mut data = [0u8; MAX_FILE];
    for f in (0..SPLIT_FILES).filter(|f| present & (1 << f) != 0) {
        let r = v.read(d, s, &path(f), &mut data).map_err(|_| "read")?;
        if r != SPLIT_SMALL || !matches(&data[..r], f as u8) { return Err("split_contents_mismatch") }
    }
    if split { let r = v.read(d, s, "split", &mut data).map_err(|_| "read")?; if r != SPLIT_LEN || !matches(&data[..r], SPLIT_SEED) { return Err("split_contents_mismatch") } }
    Ok(done)
}
fn apply(d: &mut Cut, s: &mut [u8], v: &mut Volume, n: usize) -> Result<(), Error> {
    d.change_writes = 0; let mut data = [0u8; MAX_FILE];
    if n <= SPLIT_FILES { fill(&mut data[..SPLIT_SMALL], (n-1) as u8); v.write(d, s, &path(n-1), &data[..SPLIT_SMALL]) }
    else if n <= SPLIT_FILES + SPLIT_REMOVES { v.remove(d, s, &path(2*(n-SPLIT_FILES)-1)) }
    else { fill(&mut data[..SPLIT_LEN], SPLIT_SEED); v.write(d, s, "split", &data[..SPLIT_LEN]) }
}
fn ename(e: Error) -> &'static str { match e { Error::Io => "io", Error::Remount => "remount", _ => "other" } }
fn u32_at(b: &[u8], a: usize) -> u32 { u32::from_le_bytes(b[a..a+4].try_into().unwrap()) }
fn main() {
    let img = std::env::args().nth(1).unwrap();
    let mut bytes = std::fs::read(&img).unwrap();
    let nblocks = (bytes.len() / 512) as u64;
    let plan = bytes[(nblocks as usize - 1)*512..].to_vec();
    let (boot, cut_change, cut_write, tear) = (u32_at(&plan, 8), u32_at(&plan, 12), u32_at(&plan, 16), tear_of(u32_at(&plan, 20)));
    // As the kernel's `parse_plan` requires: the split session's value, and
    // only from its first boot on.
    assert!(&plan[..8] == b"WOLFCTL1" && u32_at(&plan, 24) == 4 && boot >= SPLIT_FIRST_BOOT, "plan_range");
    let mut out = String::new();
    let mut d = Cut { dev: Dev { bytes: std::mem::take(&mut bytes), reads: 1, writes: 0, flushes: 0 }, blocks: nblocks - 1, armed: None, change_writes: 0, off: false, torn_lba: 0 };
    writeln!(out, "WOLFOS_WOLFFS_PLAN boot={boot} cut_change={cut_change} cut_write={cut_write} tear={}", tear_name(tear)).unwrap();
    let mut s = vec![0u8; 512];
    let fresh = boot == SPLIT_FIRST_BOOT;
    let mut v = match Volume::mount(&mut d, &mut s) {
        Ok(v) if !fresh => v,
        Err(Error::NotFormatted) if fresh => { format(&mut d, &mut s).unwrap(); Volume::mount(&mut d, &mut s).unwrap() }
        _ => panic!("mount"),
    };
    let mounted = v.generation();
    let done = split_done(&mut d, &mut s, &v).unwrap();
    let verified = v.verify(&mut d, &mut s, |_, _| {}).unwrap();
    writeln!(out, "WOLFOS_WOLFFS_SPLIT_MOUNT boot={boot} generation={mounted} done={done} files={} dirs={} verified={} verify_bad={}", verified.files, v.entries().filter(|e| e.is_dir()).count(), verified.files, verified.bad).unwrap();
    let mut cut = None;
    for n in done + 1..=SPLIT_CHANGES {
        if n as u32 == cut_change { d.armed = Some((cut_write, tear)); }
        match apply(&mut d, &mut s, &mut v, n) {
            Ok(()) if d.armed.is_none() => {}
            Ok(()) => panic!("cut_after_last_write"),
            Err(e) if d.off => { cut = Some((n, d.change_writes, e, d.torn_lba, v.generation())); break; }
            Err(e) => panic!("{e:?}"),
        }
    }
    let final_done = if cut.is_some() { done } else { split_done(&mut d, &mut s, &v).unwrap() };
    writeln!(out, "WOLFOS_WOLFFS_DISK block_bytes=512 volume_blocks={} reads={} writes={} flushes={}", d.blocks, d.dev.reads, d.dev.writes, d.dev.flushes).unwrap();
    match cut {
        Some((n, w, e, lba, held)) => writeln!(out, "WOLFOS_WOLFFS_SPLIT_CUT boot={boot} change={n} write={w} lba={lba} tear={} result={} held_generation={held} mounted_generation={mounted}", tear_name(tear), ename(e)).unwrap(),
        None => writeln!(out, "WOLFOS_WOLFFS_SPLIT_OK boot={boot} mounted_generation={mounted} generation={} done={final_done} files={} dirs={} records={}", v.generation(), v.files().count(), v.entries().filter(|e| e.is_dir()).count(), v.extent_records()).unwrap(),
    }
    std::fs::write(&img, &d.dev.bytes).unwrap();
    print!("{out}");
}
