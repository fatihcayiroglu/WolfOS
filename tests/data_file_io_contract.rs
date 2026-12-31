//! Host proof that user file calls reach `/data/` (WolfFS) through the
//! routed descriptor table, beside the in-memory VFS, with the same real
//! four-level page-table copies as `user_file_io_contract.rs`.
use crate::{user_file_io, vfs_data, data_file_io};

use data_file_io::{errno, with_data, DataFiles};
use user_file_io::*;
use wolfos_model::vfs::Vfs;
use vfs_data::wolffs::{format, IoError};
use vfs_data::{DataError, DataMount, Disk, FsError, Mode};

const ROOT: u64 = 0x1000;
const PATH_VA: u64 = 0x403000;
const OUT_VA: u64 = 0x403100;
const NOTES: &[u8] = b"WolfFS notes: kept across power cuts.\n";

#[derive(Clone)]
struct Guest {
    tables: [[u64; 512]; 4],
    data: [u8; 4096],
}
impl Guest {
    fn new() -> Self {
        let mut tables = [[0u64; 512]; 4];
        tables[0][0] = 0x2000 | 7;
        tables[1][0] = 0x3000 | 7;
        tables[2][2] = 0x4000 | 7;
        tables[3][1] = 0x5000 | 5; // RX user text, NOT writable
        tables[3][3] = 0x6000 | 7; // RW user data, PMM-owned
        Self { tables, data: [0; 4096] }
    }
    fn path(&mut self, path: &str) -> u64 {
        self.data[..64].fill(0);
        self.data[..path.len()].copy_from_slice(path.as_bytes());
        path.len() as u64
    }
}
fn pte(tables: &[[u64; 512]; 4], addr: u64) -> Option<u64> {
    let i = usize::try_from(addr.checked_sub(0x1000)? / 4096).ok()?;
    let slot = ((addr & 4095) / 8) as usize;
    tables.get(i)?.get(slot).copied()
}
fn read_owned(data: &[u8; 4096], phys: u64) -> Option<u8> {
    let offset = usize::try_from(phys.checked_sub(0x6000)?).ok()?;
    data.get(offset).copied()
}
fn access_owned(data: &mut [u8; 4096], phys: u64, write: Option<u8>) -> Option<u8> {
    let offset = usize::try_from(phys.checked_sub(0x6000)?).ok()?;
    let cell = data.get_mut(offset)?;
    if let Some(value) = write { *cell = value; }
    Some(*cell)
}

/// A RAM disk that counts writes and flushes, and can fail every write.
#[derive(Clone)]
struct Mem {
    disk: Vec<u8>,
    writes: usize,
    flushes: usize,
    broken: bool,
    /// Writes that still succeed before the disk breaks.
    budget: Option<usize>,
}
impl Disk for Mem {
    fn block_size(&self) -> usize { 512 }
    fn blocks(&self) -> u64 { (self.disk.len() / 512) as u64 }
    fn read(&mut self, lba: u64, block: &mut [u8]) -> Result<(), IoError> {
        let at = lba as usize * 512;
        block.copy_from_slice(self.disk.get(at..at + 512).ok_or(IoError)?);
        Ok(())
    }
    fn write(&mut self, lba: u64, block: &[u8]) -> Result<(), IoError> {
        if self.budget == Some(0) { self.broken = true }
        if self.broken { return Err(IoError) }
        self.budget = self.budget.map(|n| n - 1);
        let at = lba as usize * 512;
        self.disk.get_mut(at..at + 512).ok_or(IoError)?.copy_from_slice(block);
        self.writes += 1;
        Ok(())
    }
    fn flush(&mut self) -> Result<(), IoError> {
        if self.broken { return Err(IoError) }
        self.flushes += 1;
        Ok(())
    }
}

type Mount = DataMount<4, 512>;

struct World {
    tmp: Vfs<2, 64>,
    mount: Box<Mount>,
    dev: Mem,
    guest: Guest,
}

/// Kernel-side setup: `/tmp/msg.txt` in memory, `/data/notes.txt` and a
/// too-large `/data/big.bin` committed on the WolfFS disk.
fn world() -> World {
    let mut dev = Mem { disk: vec![0; 512 * 48], writes: 0, flushes: 0, broken: false, budget: None };
    format(&mut dev, &mut [0; 512]).unwrap();
    let mut mount = Box::new(Mount::new());
    mount.mount(&mut dev).unwrap();
    for (path, bytes) in [("/data/notes.txt", NOTES.to_vec()), ("/data/big.bin", vec![7u8; 513])] {
        let fd = mount.open(&mut dev, 99, path, Mode::Create).unwrap();
        // The descriptor holds at most 512 bytes; store the big file in
        // two writes through a second mount with room for it.
        if bytes.len() <= 512 {
            mount.write(99, fd, &bytes).unwrap();
            mount.close(&mut dev, 99, fd).unwrap();
        } else {
            mount.discard(99, fd).unwrap();
            let mut wide = Box::new(DataMount::<1, 1024>::new());
            wide.mount(&mut dev).unwrap();
            let fd = wide.open(&mut dev, 99, path, Mode::Create).unwrap();
            wide.write(99, fd, &bytes).unwrap();
            wide.close(&mut dev, 99, fd).unwrap();
            mount.remount(&mut dev).unwrap();
        }
    }
    let mut tmp = Vfs::new();
    tmp.create("/tmp/msg.txt", b"FILE_OK\n", true).unwrap();
    dev.writes = 0;
    dev.flushes = 0;
    World { tmp, mount, dev, guest: Guest::new() }
}

impl World {
    fn open(&mut self, pid: u64, path: &str, authorized: &str) -> u64 {
        let len = self.guest.path(path);
        let tables = self.guest.tables;
        let data = self.guest.data;
        let mut files = DataFiles { mount: &mut self.mount, dev: &mut self.dev };
        let mut fs = with_data(&mut self.tmp, &mut files);
        open_read_only(&mut fs, pid, ROOT, PATH_VA, len, authorized,
            |a| pte(&tables, a), |a| read_owned(&data, a))
    }
    fn read_at(&mut self, pid: u64, fd: u64, addr: u64, count: u64) -> u64 {
        let tables = self.guest.tables;
        let guest = &mut self.guest.data;
        let mut files = DataFiles { mount: &mut self.mount, dev: &mut self.dev };
        let mut fs = with_data(&mut self.tmp, &mut files);
        read_into_user(&mut fs, pid, fd, ROOT, addr, count,
            |a| pte(&tables, a), |a, b| access_owned(guest, a, b))
    }
    fn read(&mut self, pid: u64, fd: u64, count: u64) -> Vec<u8> {
        let n = self.read_at(pid, fd, OUT_VA, count);
        assert!(n <= 256, "read failed with {}", n as i64);
        self.guest.data[256..256 + n as usize].to_vec()
    }
    fn target(&mut self, pid: u64, fd: u64) -> Result<String, u64> {
        let mut files = DataFiles { mount: &mut self.mount, dev: &mut self.dev };
        let fs = with_data(&mut self.tmp, &mut files);
        read_target_path(&fs, pid, fd).map(str::to_owned)
    }
    fn close(&mut self, pid: u64, fd: u64) -> u64 {
        let mut files = DataFiles { mount: &mut self.mount, dev: &mut self.dev };
        let mut fs = with_data(&mut self.tmp, &mut files);
        close_handle(&mut fs, pid, fd)
    }
    fn exit(&mut self, pid: u64) -> Result<usize, i64> {
        let mut files = DataFiles { mount: &mut self.mount, dev: &mut self.dev };
        let mut fs = with_data(&mut self.tmp, &mut files);
        fs.close_all(pid)
    }
    fn open_count(&self) -> (usize, usize) {
        (self.tmp.open_count(), self.mount.open_count())
    }
}

#[test]
fn a_data_file_is_read_through_the_walked_page_tables_and_closed() {
    let mut w = world();
    let fd = w.open(7, "/data/notes.txt", "/data/notes.txt");
    assert!((fd as i64) > 0, "open failed with {}", fd as i64);
    assert_eq!(fd & 255, 8, "the data mount's slots follow the VFS's eight");
    assert_eq!(w.target(7, fd).as_deref(), Ok("/data/notes.txt"));
    assert_eq!(w.read(7, fd, 6), b"WolfFS");
    assert_eq!(w.read(7, fd, 256), &NOTES[6..]);
    assert_eq!(w.read(7, fd, 16), b"", "end of file");
    assert_eq!(w.open_count(), (0, 1));
    assert_eq!(w.close(7, fd), 0);
    assert_eq!(w.close(7, fd), EBADF as u64);
    assert_eq!(w.read_at(7, fd, OUT_VA, 4), EBADF as u64);
    assert_eq!(w.open_count(), (0, 0));
    assert_eq!((w.dev.writes, w.dev.flushes), (0, 0), "reading never writes");
}

#[test]
fn tmp_and_data_share_one_handle_space_without_crossing() {
    let mut w = world();
    let data = w.open(3, "/data/notes.txt", "/data/notes.txt");
    let tmp = w.open(3, "/tmp/msg.txt", "/tmp/msg.txt");
    assert_eq!((tmp & 255, data & 255), (0, 8));
    assert_eq!(w.target(3, tmp).as_deref(), Ok("/tmp/msg.txt"));
    assert_eq!(w.target(3, data).as_deref(), Ok("/data/notes.txt"));
    assert_eq!(w.read(3, tmp, 64), b"FILE_OK\n");
    assert_eq!(w.read(3, data, 6), b"WolfFS");
    assert_eq!(w.open_count(), (1, 1));
    // The same generation with another table's slot reaches nothing.
    let moved = (data & !255) | (tmp & 255);
    assert_eq!(w.read_at(3, moved, OUT_VA, 4), EBADF as u64);
    let moved = (tmp & !255) | (data & 255);
    assert_eq!(w.read_at(3, moved, OUT_VA, 4), EBADF as u64);
    // Slots past both tables are refused before any table is asked.
    for slot in [12, 13, 255] {
        assert_eq!(w.read_at(3, (data & !255) | slot, OUT_VA, 4), EBADF as u64);
        assert_eq!(w.target(3, (data & !255) | slot), Err(EBADF as u64));
    }
    assert_eq!(w.close(3, tmp), 0);
    assert_eq!(w.read(3, data, 3), b" no");
    assert_eq!(w.close(3, data), 0);
}

#[test]
fn a_reader_keeps_its_snapshot_while_the_kernel_rewrites_the_file() {
    let mut w = world();
    let fd = w.open(5, "/data/notes.txt", "/data/notes.txt");
    let writer = w.mount.open(&mut w.dev, 1, "/data/notes.txt", Mode::ReadWrite).unwrap();
    w.mount.truncate(1, writer, 0).unwrap();
    w.mount.write(1, writer, b"rewritten\n").unwrap();
    w.mount.close(&mut w.dev, 1, writer).unwrap();
    assert!(w.dev.writes > 0);
    assert_eq!(w.read(5, fd, 256), NOTES, "the open snapshot is unchanged");
    assert_eq!(w.close(5, fd), 0);
    let again = w.open(5, "/data/notes.txt", "/data/notes.txt");
    assert_eq!(w.read(5, again, 256), b"rewritten\n");
    assert_eq!(w.close(5, again), 0);
}

#[test]
fn other_processes_and_stale_handles_are_refused() {
    let mut w = world();
    let fd = w.open(11, "/data/notes.txt", "/data/notes.txt");
    assert_eq!(w.read_at(12, fd, OUT_VA, 3), EACCES as u64);
    assert_eq!(w.target(12, fd), Err(EACCES as u64));
    assert_eq!(w.close(12, fd), EACCES as u64);
    assert_eq!(w.read_at(0, fd, OUT_VA, 3), EINVAL as u64);
    assert_eq!(w.read_at(11, fd + 256, OUT_VA, 3), EBADF as u64, "a newer generation");
    assert_eq!(w.read_at(11, fd & 255, OUT_VA, 3), EBADF as u64, "generation zero");
    assert_eq!(w.close(11, fd), 0);
    let next = w.open(11, "/data/notes.txt", "/data/notes.txt");
    assert_eq!(next & 255, fd & 255, "the slot is reused");
    assert_ne!(next, fd);
    assert_eq!(w.read_at(11, fd, OUT_VA, 3), EBADF as u64, "the old handle stays dead");
    assert_eq!(w.read(11, next, 6), b"WolfFS");
    assert_eq!(w.close(11, next), 0);
}

#[test]
fn a_faulting_destination_leaves_the_data_cursor_where_it_was() {
    let mut w = world();
    let fd = w.open(1, "/data/notes.txt", "/data/notes.txt");
    assert_eq!(w.read(1, fd, 7), b"WolfFS ");
    for addr in [0, 0xffff_8000_0000_0000, 0x401000, 0x403ffe] {
        assert_eq!(w.read_at(1, fd, addr, 4), EFAULT as u64);
    }
    assert_eq!(w.read_at(1, fd, OUT_VA, 257), EINVAL as u64);
    assert_eq!(w.read(1, fd, 5), b"notes");
    assert_eq!(w.close(1, fd), 0);
}

#[test]
fn bad_or_unauthorized_data_paths_open_nothing() {
    let mut w = world();
    let cases: &[(&str, &str, i64)] = &[
        ("/data/notes.txt", "/data/other.txt", EACCES),
        ("/data/notes.txt", "/data/notes.tx", EACCES),
        ("/data/missing", "/data/missing", ENOENT),
        ("/data/", "/data/", EINVAL),
        ("/data/a/b", "/data/a/b", ENOENT),
        ("/data/a//b", "/data/a//b", EINVAL),
        ("/data/a/./b", "/data/a/./b", EINVAL),
        ("/data/../tmp/msg.txt", "/data/../tmp/msg.txt", EINVAL),
        ("/data/big.bin", "/data/big.bin", EFBIG),
        // The mount root is a directory, not a regular file.
        ("/data", "/data", ENOENT),
        ("/database", "/database", ENOENT),
    ];
    for &(path, authorized, want) in cases {
        assert_eq!(w.open(4, path, authorized), want as u64, "{path}");
        assert_eq!(w.open_count(), (0, 0), "{path}");
    }
    // Names may be longer than 32 bytes (ADR-0564), a path here not than 63.
    for (len, want) in [(33, ENOENT), (57, ENOENT), (58, EINVAL)] {
        let path = format!("/data/{}", "n".repeat(len));
        assert_eq!(w.open(4, &path, &path), want as u64, "{len}");
    }
    assert_eq!(w.open(0, "/data/notes.txt", "/data/notes.txt"), EINVAL as u64);
}

#[test]
fn nested_file_is_reached_only_through_the_exact_mount_and_authorized_path() {
    let mut w = world();
    let mut scratch = [0u8; 512];
    let mut volume = vfs_data::wolffs::Volume::mount(&mut w.dev, &mut scratch).unwrap();
    volume.mkdir(&mut w.dev, &mut scratch, "docs").unwrap();
    volume.mkdir(&mut w.dev, &mut scratch, "docs/sub").unwrap();
    volume.write(&mut w.dev, &mut scratch, "docs/sub/file", b"nested").unwrap();
    w.mount.remount(&mut w.dev).unwrap();

    // A preexisting root entry at the mount root must not be opened.
    w.tmp.create("/data", b"shadow", true).unwrap();
    w.tmp.create("/database", b"root", true).unwrap();
    assert_eq!(w.open(4, "/data", "/data"), ENOENT as u64);
    assert_eq!(w.open(4, "/data/docs/sub/file", "/data/docs/file"), EACCES as u64);
    assert_eq!(w.open_count(), (0, 0));
    let fd = w.open(4, "/data/docs/sub/file", "/data/docs/sub/file");
    assert_eq!(w.target(4, fd).as_deref(), Ok("/data/docs/sub/file"));
    assert_eq!(w.read(4, fd, 10), b"nested");
    assert_eq!(w.close(4, fd), 0);
    let other = w.open(4, "/database", "/database");
    assert_eq!(w.read(4, other, 10), b"root");
    assert_eq!(w.close(4, other), 0);
}

#[test]
fn every_descriptor_slot_can_be_used_then_the_table_is_full() {
    let mut w = world();
    let fds: Vec<u64> = (0..4).map(|_| w.open(8, "/data/notes.txt", "/data/notes.txt")).collect();
    let slots: Vec<u64> = fds.iter().map(|fd| fd & 255).collect();
    assert_eq!(slots, [8, 9, 10, 11]);
    assert_eq!(w.open(8, "/data/notes.txt", "/data/notes.txt"), EMFILE as u64);
    assert_eq!(w.read(8, fds[3], 6), b"WolfFS");
    assert_eq!(w.open_count(), (0, 4));
    for fd in fds { assert_eq!(w.close(8, fd), 0); }
}

#[test]
fn exit_releases_descriptors_in_both_tables_and_drops_unsynced_changes() {
    let mut w = world();
    let a = w.open(21, "/tmp/msg.txt", "/tmp/msg.txt");
    let b = w.open(21, "/data/notes.txt", "/data/notes.txt");
    let other = w.open(22, "/data/notes.txt", "/data/notes.txt");
    // A kernel-side writer on behalf of pid 21 that never syncs.
    let draft = w.mount.open(&mut w.dev, 21, "/data/draft", Mode::Create).unwrap();
    w.mount.write(21, draft, b"unsaved").unwrap();
    assert_eq!(w.open_count(), (1, 3));
    assert_eq!(w.exit(21), Ok(3));
    assert_eq!(w.open_count(), (0, 1));
    assert_eq!((w.dev.writes, w.dev.flushes), (0, 0), "the draft is never stored");
    assert_eq!(w.open(21, "/data/draft", "/data/draft"), ENOENT as u64);
    for fd in [a, b] { assert_eq!(w.read_at(21, fd, OUT_VA, 1), EBADF as u64); }
    assert_eq!(w.read(22, other, 6), b"WolfFS");
    assert_eq!(w.exit(21), Ok(0));
    assert_eq!(w.exit(0), Err(EINVAL));
}

#[test]
fn an_unmounted_or_untrustworthy_disk_is_reported_not_guessed() {
    let mut w = world();
    let fd = w.open(2, "/data/notes.txt", "/data/notes.txt");
    // Break the disk at each write of a sync until the superblock write is
    // the one that fails: then nobody knows which version is on the disk,
    // and the mount refuses until it reads the disk again.
    let failing = (0..16).find(|&budget| {
        let mut dev = w.dev.clone();
        dev.budget = Some(budget);
        let mut mount = Box::new(Mount::new());
        mount.mount(&mut dev).unwrap();
        let writer = mount.open(&mut dev, 1, "/data/notes.txt", Mode::ReadWrite).unwrap();
        mount.write(1, writer, b"x").unwrap();
        mount.sync(&mut dev, 1, writer) == Err(DataError::Fs(FsError::Remount))
    });
    w.dev.budget = Some(failing.expect("no write position gave Remount"));
    let writer = w.mount.open(&mut w.dev, 1, "/data/notes.txt", Mode::ReadWrite).unwrap();
    w.mount.write(1, writer, b"x").unwrap();
    assert_eq!(w.mount.sync(&mut w.dev, 1, writer), Err(DataError::Fs(FsError::Remount)));
    w.mount.discard(1, writer).unwrap();
    let refused = w.open(2, "/data/notes.txt", "/data/notes.txt");
    assert_eq!(refused, EIO as u64, "open on an untrusted disk");
    assert_eq!(w.open_count(), (0, 1));
    assert_eq!(w.read(2, fd, 6), b"WolfFS", "an open snapshot is still readable");
    assert_eq!(w.close(2, fd), 0, "a clean close needs no disk");
    w.dev.broken = false;
    w.dev.budget = None;
    w.mount.remount(&mut w.dev).unwrap();
    let fd = w.open(2, "/data/notes.txt", "/data/notes.txt");
    assert_eq!(w.read(2, fd, 6), b"WolfFS");
    assert_eq!(w.close(2, fd), 0);
    let mut empty = World { mount: Box::new(Mount::new()), ..world() };
    assert_eq!(empty.open(2, "/data/notes.txt", "/data/notes.txt"), ENODEV as u64);
    assert_eq!(empty.open(2, "/tmp/msg.txt", "/tmp/msg.txt") & 255, 0, "/tmp/ still works");
}

#[test]
fn errno_values_are_distinct_and_negative() {
    let all = [
        (DataError::InvalidPid, EINVAL), (DataError::InvalidPath, EINVAL),
        (DataError::InvalidSeek, EINVAL), (DataError::StaleDescriptor, EBADF),
        (DataError::PermissionDenied, EACCES), (DataError::Full, EMFILE),
        (DataError::GenerationExhausted, EMFILE), (DataError::Busy, EBUSY),
        (DataError::TooLarge, EFBIG), (DataError::NotMounted, ENODEV),
        (DataError::Fs(FsError::NotFound), ENOENT), (DataError::Fs(FsError::BadName), EINVAL),
        (DataError::Fs(FsError::Remount), EIO), (DataError::Fs(FsError::Corrupt), EIO),
        (DataError::Fs(FsError::Io), EIO), (DataError::Fs(FsError::Ejected), EIO),
    ];
    for (error, want) in all {
        assert_eq!(errno(error), want, "{error:?}");
        assert!(want < 0);
    }
}

#[test]
fn a_prefix_without_a_trailing_slash_is_refused() {
    let mut w = world();
    let mut files = DataFiles { mount: &mut w.mount, dev: &mut w.dev };
    let mut fs = Routed { root: &mut w.tmp, mount: &mut files, prefix: "/data" };
    assert_eq!(fs.open_read(1, "/data/notes.txt"), Err(EINVAL));
    assert_eq!(fs.open_read(1, "/tmp/msg.txt"), Err(EINVAL));
    assert_eq!(<Routed<'_, Vfs<2, 64>, DataFiles<'_, Mem, 4, 512>> as FileTable>::SLOTS, 12);
}

#[test]
fn routing_refuses_slots_past_both_tables_even_when_asked_directly() {
    let mut w = world();
    let fd = w.open(6, "/data/notes.txt", "/data/notes.txt");
    let generation = fd >> 8;
    let mut files = DataFiles { mount: &mut w.mount, dev: &mut w.dev };
    let mut fs = with_data(&mut w.tmp, &mut files);
    let live = Descriptor { slot: 8, generation };
    assert_eq!(fs.path(6, live), Ok("/data/notes.txt"));
    for slot in [12, 13, 200, usize::MAX] {
        let past = Descriptor { slot, generation };
        assert_eq!(fs.path(6, past), Err(EBADF));
        assert_eq!(fs.tell(6, past), Err(EBADF));
        assert_eq!(fs.seek(6, past, 0), Err(EBADF));
        assert_eq!(fs.read(6, past, &mut [0; 4]), Err(EBADF));
        assert_eq!(fs.close(6, past), Err(EBADF));
    }
    assert_eq!(fs.seek(6, live, 6), Ok(()));
    assert_eq!(fs.tell(6, live), Ok(6));
    assert_eq!(fs.close(6, live), Ok(()));
}

/// A table whose exit cleanup always fails, to show the other table is
/// still cleaned.
struct Failing;
impl FileTable for Failing {
    const SLOTS: usize = 1;
    fn open_read(&mut self, _: u64, _: &str) -> Result<Descriptor, i64> { Err(EIO) }
    fn path(&self, _: u64, _: Descriptor) -> Result<&str, i64> { Err(EIO) }
    fn tell(&self, _: u64, _: Descriptor) -> Result<usize, i64> { Err(EIO) }
    fn seek(&mut self, _: u64, _: Descriptor, _: usize) -> Result<(), i64> { Err(EIO) }
    fn read(&mut self, _: u64, _: Descriptor, _: &mut [u8]) -> Result<usize, i64> { Err(EIO) }
    fn close(&mut self, _: u64, _: Descriptor) -> Result<(), i64> { Err(EIO) }
    fn close_all(&mut self, _: u64) -> Result<usize, i64> { Err(EIO) }
}

#[test]
fn exit_cleans_the_mount_even_when_the_root_table_fails() {
    let mut w = world();
    let fd = w.mount.open(&mut w.dev, 31, "/data/notes.txt", Mode::Read).unwrap();
    let mut failing = Failing;
    let mut files = DataFiles { mount: &mut w.mount, dev: &mut w.dev };
    let mut fs = Routed { root: &mut failing, mount: &mut files, prefix: "/data/" };
    assert_eq!(fs.close_all(31), Err(EIO));
    assert_eq!(w.mount.open_count(), 0);
    assert_eq!(w.mount.tell(31, fd), Err(DataError::StaleDescriptor));
}

#[test]
fn a_handle_past_a_table_never_reaches_that_table() {
    // `Failing` answers EIO to anything it is asked, so EBADF shows that
    // the handle was refused before it was asked.
    let mut table = Failing;
    let in_range = (1 << 8) | 0;
    let past = (1 << 8) | 1;
    assert_eq!(read_target_path(&table, 1, in_range), Err(EIO as u64));
    assert_eq!(read_target_path(&table, 1, past), Err(EBADF as u64));
    assert_eq!(close_handle(&mut table, 1, past), EBADF as u64);
    let mut w = world();
    let mut failing = Failing;
    let mut fs = Routed { root: &mut w.tmp, mount: &mut failing, prefix: "/data/" };
    assert_eq!(fs.path(1, Descriptor { slot: 8, generation: 1 }), Err(EIO));
    for slot in [9, 10, 255] {
        assert_eq!(fs.path(1, Descriptor { slot, generation: 1 }), Err(EBADF));
        assert_eq!(fs.close(1, Descriptor { slot, generation: 1 }), Err(EBADF));
    }
}
