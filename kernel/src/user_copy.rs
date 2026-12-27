//! P2 x86-64 user buffer validation, for a private 4-level 4-KiB CR3.
//!
//! Core page walk is pure and host-testable. Both read and write require
//! PRESENT+USER at ALL 4 levels; writes also require WRITABLE at ALL levels.
//! No huge pages, no supervisor high-half, no unchecked overflow, no
//! acceptance of noncanonical user addresses, no zero address, no partial
//! destination writes on a rejected multi-page range.
//!
//! The physical-memory reader/writer is supplied by the caller, not by
//! dereferencing an attacker-supplied user VA. A production implementation
//! must also pin page-table frames, validate owned physical leaf frames,
//! enforce task-CR3 identity, and exclude concurrent remap/unmap races.
//! The P2 QEMU experiment supplies such a *seven owned frames only*
//! allowlist and runs BSP-only with interrupts disabled.

#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
pub const MAX_COPY: usize = 256;
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
const PRESENT: u64 = 1;
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
const WRITE: u64 = 2;
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
const USER: u64 = 4;
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
const HUGE: u64 = 128;
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
const USER_START: u64 = 0x10000;
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
const USER_END: u64 = 0x0000_8000_0000_0000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
pub enum CopyError {
    InvalidRange, Oversized, InvalidPageTable, NotPresent,
    Supervisor, ReadOnly, UnsupportedHugePage, BadPhysical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
pub enum Access { Read, Write }

#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
fn checked_range(addr: u64, len: usize) -> Result<(), CopyError> {
    if len > MAX_COPY { return Err(CopyError::Oversized) }
    if addr < USER_START || addr >= USER_END {
        return Err(CopyError::InvalidRange)
    }
    let end = addr.checked_add(len as u64).ok_or(CopyError::InvalidRange)?;
    if end > USER_END { return Err(CopyError::InvalidRange) }
    Ok(())
}

/// Translate one user byte using current process's already-audited CR3.
/// Every table read is performed via an externally validated PHYSICAL
/// provider; the provider must not accept arbitrary unowned frames.
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke", wolfos_desktop))]
pub fn walk(
    root: u64,
    user_addr: u64,
    access: Access,
    mut entry: impl FnMut(u64) -> Option<u64>,
) -> Result<u64, CopyError> {
    checked_range(user_addr, 1)?;
    if root == 0 || root & 4095 != 0 || root >= (1u64 << 52) {
        return Err(CopyError::InvalidPageTable)
    }
    let mut table = root;
    for (level, shift) in [39u32, 30, 21, 12].into_iter().enumerate() {
        let idx = (user_addr >> shift) & 511;
        let ptr = table.checked_add(idx * 8).ok_or(CopyError::BadPhysical)?;
        let val = entry(ptr).ok_or(CopyError::BadPhysical)?;
        if val & PRESENT == 0 { return Err(CopyError::NotPresent) }
        if val & USER == 0 { return Err(CopyError::Supervisor) }
        if access == Access::Write && val & WRITE == 0 {
            return Err(CopyError::ReadOnly)
        }
        if level != 3 && val & HUGE != 0 {
            return Err(CopyError::UnsupportedHugePage)
        }
        table = val & ADDRESS;
        if table == 0 || table >= (1u64 << 52) {
            return Err(CopyError::BadPhysical)
        }
    }
    table.checked_add(user_addr & 4095).ok_or(CopyError::BadPhysical)
}

/// All physical memory reads/writes are performed through a caller owned
/// provider, never through the raw user VA. Staging prevents a failed later
/// translation or physical read from partly overwriting the destination.
#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke"))]
pub fn copy_from(
    root: u64,
    addr: u64,
    dst: &mut [u8],
    mut pte: impl FnMut(u64) -> Option<u64>,
    mut read: impl FnMut(u64) -> Option<u8>,
) -> Result<(), CopyError> {
    checked_range(addr, dst.len())?;
    let mut staged = [0u8; MAX_COPY];
    for (i, byte) in staged[..dst.len()].iter_mut().enumerate() {
        let phys = walk(root, addr + i as u64, Access::Read, &mut pte)?;
        *byte = read(phys).ok_or(CopyError::BadPhysical)?;
    }
    dst.copy_from_slice(&staged[..dst.len()]);
    Ok(())
}

#[cfg(any(test, feature = "user-copy-smoke", feature = "user-file-io-smoke"))]
pub fn copy_to(
    root: u64,
    addr: u64,
    src: &[u8],
    mut pte: impl FnMut(u64) -> Option<u64>,
    mut access: impl FnMut(u64, Option<u8>) -> Option<u8>,
) -> Result<(), CopyError> {
    checked_range(addr, src.len())?;
    for i in 0..src.len() {
        let phys = walk(root, addr + i as u64, Access::Write, &mut pte)?;
        if access(phys, None).is_none() { return Err(CopyError::BadPhysical) }
    }
    for (i, b) in src.iter().copied().enumerate() {
        let phys = walk(root, addr + i as u64, Access::Write, &mut pte)?;
        access(phys, Some(b)).ok_or(CopyError::BadPhysical)?;
    }
    Ok(())
}

/// The most bytes `locate` answers for: at most two pages' worth.
#[cfg(any(test, wolfos_desktop))]
pub const MAX_LOCATED: usize = 4096;

/// The one or two parts of `[addr, addr + len)`, each in one page, walked
/// once a page (ADR-0440). `own` gives the caller's handle on a part's first
/// byte, or `None` if the frame is not the process's; it is asked right
/// after that page's walk. Every part is found before any is returned, so a
/// range that is not wholly there is copied not at all.
#[cfg(any(test, wolfos_desktop))]
pub fn locate<P: Copy>(
    root: u64,
    addr: u64,
    len: usize,
    access: Access,
    mut entry: impl FnMut(u64) -> Option<u64>,
    mut own: impl FnMut(u64) -> Option<P>,
) -> Result<[Option<(P, usize)>; 2], CopyError> {
    if len > MAX_LOCATED { return Err(CopyError::Oversized) }
    checked_range(addr, 0)?;
    if addr.checked_add(len as u64).is_none_or(|end| end > USER_END) {
        return Err(CopyError::InvalidRange)
    }
    let mut parts = [None; 2];
    let (mut at, mut left) = (addr, len);
    for part in &mut parts {
        if left == 0 { break }
        let take = left.min(4096 - (at & 4095) as usize);
        let physical = walk(root, at, access, &mut entry)?;
        *part = Some((own(physical).ok_or(CopyError::BadPhysical)?, take));
        at += take as u64;
        left -= take;
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Pages { tables: [[u64;512];4], data: [u8;4096] }
    impl Pages {
        fn new() -> Self {
            let mut tables = [[0;512];4];
            tables[0][0] = 0x2000 | 7;
            tables[1][0] = 0x3000 | 7;
            tables[2][2] = 0x4000 | 7;
            tables[3][1] = 0x5000 | 5; // read-only text
            tables[3][3] = 0x6000 | 7; // RW data
            Self { tables, data: [0;4096] }
        }
        fn pte(&self, addr: u64) -> Option<u64> {
            if !(0x1000..0x5000).contains(&addr) { return None }
            let level = ((addr - 0x1000) / 4096) as usize;
            let slot = ((addr & 4095) / 8) as usize;
            self.tables.get(level)?.get(slot).copied()
        }
    }
    #[test]
    fn validates_every_level_and_all_permission_bits() {
        let mut p = Pages::new();
        assert_eq!(walk(0x1000,0x401000,Access::Read,|x|p.pte(x)),Ok(0x5000));
        assert_eq!(walk(0x1000,0x401000,Access::Write,|x|p.pte(x)),Err(CopyError::ReadOnly));
        assert_eq!(walk(0x1000,0x403000,Access::Write,|x|p.pte(x)),Ok(0x6000));
        for level in 0..4 {
            let loc = [0,0,2,3][level];
            let old = p.tables[level][loc];
            p.tables[level][loc] &= !USER;
            assert_eq!(walk(0x1000,0x403000,Access::Read,|x|p.pte(x)),Err(CopyError::Supervisor));
            p.tables[level][loc] = old;
            p.tables[level][loc] &= !WRITE;
            assert_eq!(walk(0x1000,0x403000,Access::Write,|x|p.pte(x)),Err(CopyError::ReadOnly));
            p.tables[level][loc] = old;
            p.tables[level][loc] &= !PRESENT;
            assert_eq!(walk(0x1000,0x403000,Access::Read,|x|p.pte(x)),Err(CopyError::NotPresent));
            p.tables[level][loc] = old;
        }
        p.tables[1][0] |= HUGE;
        assert_eq!(walk(0x1000,0x403000,Access::Read,|x|p.pte(x)),Err(CopyError::UnsupportedHugePage));
    }
    #[test]
    fn reject_supervisor_high_half_overflow_null_and_overlong() {
        let p = Pages::new();
        for x in [0,0x1000,0xffff_8000_0000_0000,u64::MAX,0x8000_0000_0000] {
            assert_eq!(walk(0x1000,x,Access::Read,|a|p.pte(a)),Err(CopyError::InvalidRange));
        }
        assert_eq!(walk(0,0x401000,Access::Read,|a|p.pte(a)),Err(CopyError::InvalidPageTable));
        assert_eq!(checked_range(0x7fff_ffff_ffff,2),Err(CopyError::InvalidRange));
        assert_eq!(checked_range(0x401000,MAX_COPY+1),Err(CopyError::Oversized));
    }
    #[test]
    fn invalid_second_page_is_checked_before_any_destination_mutation() {
        let p=Pages::new();
        let mut out=[0xa5u8;3];
        let result=copy_from(0x1000,0x401ffe,&mut out,|a|p.pte(a),|_|Some(55));
        assert_eq!(result,Err(CopyError::NotPresent));
        assert_eq!(out,[0xa5;3]);
    }
    #[test]
    fn late_physical_read_failure_leaves_destination_unchanged() {
        let p=Pages::new();
        let mut out=[0xa5u8;3];
        let mut reads=0;
        let result=copy_from(
            0x1000,
            0x403000,
            &mut out,
            |a|p.pte(a),
            |_| {
                reads+=1;
                if reads == 3 { None } else { Some(55) }
            },
        );
        assert_eq!(result,Err(CopyError::BadPhysical));
        assert_eq!(reads,3);
        assert_eq!(out,[0xa5;3]);
    }
    #[test]
    fn copy_from_crosses_page_boundary_atomically() {
        let mut p=Pages::new();
        p.tables[3][4]=0x7000|7;
        let read = |phys| match phys {
            0x6ffe => Some(b'a'),
            0x6fff => Some(b'b'),
            0x7000 => Some(b'c'),
            0x7001 => Some(b'd'),
            _ => None,
        };
        let mut out=[0u8;4];
        copy_from(0x1000,0x403ffe,&mut out,|a|p.pte(a),read).unwrap();
        assert_eq!(&out,b"abcd");

        let mut unchanged=[0xa5u8;4];
        let result=copy_from(
            0x1000,
            0x403ffe,
            &mut unchanged,
            |a|p.pte(a),
            |phys| if phys < 0x7000 { Some(b'x') } else { None },
        );
        assert_eq!(result,Err(CopyError::BadPhysical));
        assert_eq!(unchanged,[0xa5;4]);
    }
    #[test]
    fn copy_from_does_not_reread_after_validation() {
        let p=Pages::new();
        let mut out=[0xa5u8;3];
        let mut reads=0;
        // A provider permits the first three bytes and one extra read.
        // The former two-pass implementation then failed on read five,
        // after already overwriting dst[0].
        let result=copy_from(
            0x1000,0x403000,&mut out,|a|p.pte(a),
            |phys| {
                reads+=1;
                if reads > 4 { None } else { Some((phys-0x6000) as u8) }
            },
        );
        assert_eq!(result,Ok(()));
        assert_eq!(reads,3);
        assert_eq!(out,[0,1,2]);
    }
    #[test]
    fn copy_to_readonly_rejected_and_data_readback() {
        let mut p=Pages::new();
        let result=copy_to(0x1000,0x401000,b"oops",|a|p.pte(a),|_,_|Some(0));
        assert_eq!(result,Err(CopyError::ReadOnly));
        let ptes=p.tables;
        copy_to(0x1000,0x403000,b"safe",
            |a|{ let level=((a-0x1000)/4096) as usize;let slot=((a & 4095)/8) as usize;ptes.get(level)?.get(slot).copied() },
            |phys,write|{let idx=usize::try_from(phys.checked_sub(0x6000)?).ok()?;let cell=p.data.get_mut(idx)?;if let Some(byte)=write {*cell=byte};Some(*cell)}
        ).unwrap();
        let mut out=[0u8;4];
        copy_from(0x1000,0x403000,&mut out,|a|p.pte(a),
            |phys|p.data.get(usize::try_from(phys.checked_sub(0x6000)?).ok()?).copied()).unwrap();
        assert_eq!(&out,b"safe");
    }
    #[test]
    fn locate_walks_each_page_once_and_answers_only_for_a_whole_range() {
        let mut p=Pages::new();
        p.tables[3][4]=0x7000|7;
        let walks=core::cell::Cell::new(0);
        let find=|p: &Pages,addr,len,access| locate(0x1000,addr,len,access,
            |a|{walks.set(walks.get()+1);p.pte(a)},
            |phys| (0x6000..0x8000).contains(&phys).then_some(phys));
        assert_eq!(find(&p,0x403ffe,4096,Access::Write),Ok([Some((0x6ffe,2)),Some((0x7000,4094))]));
        assert_eq!(walks.get(),8);
        assert_eq!(find(&p,0x403000,4096,Access::Read),Ok([Some((0x6000,4096)),None]));
        assert_eq!(find(&p,0x403010,0,Access::Read),Ok([None,None]));
        // The next page is absent, not the process's, or read-only.
        assert_eq!(find(&p,0x404001,4096,Access::Read),Err(CopyError::NotPresent));
        p.tables[3][4]=0x9000|7;
        assert_eq!(find(&p,0x403ffe,3,Access::Read),Err(CopyError::BadPhysical));
        p.tables[3][4]=(0x7000|7)&!WRITE;
        assert_eq!(find(&p,0x403ffe,3,Access::Write),Err(CopyError::ReadOnly));
        assert!(find(&p,0x403ffe,3,Access::Read).is_ok());
        for (addr,len) in [(0x403000,4097),(0,1),(0x7fff_ffff_ffff,2),(0x8000_0000_0000,0),(u64::MAX,1)] {
            let want=if len>4096 {CopyError::Oversized} else {CopyError::InvalidRange};
            assert_eq!(find(&p,addr,len,Access::Read),Err(want),"{addr:#x}");
        }
    }
}
