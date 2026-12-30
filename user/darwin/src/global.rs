//! For what is shared with other programs of WolfOS (`font`): one thread at a
//! time has it, which `fonts` sees to.

use core::cell::{RefCell, RefMut};

use crate::{lock::Shared, sys::sys};
use wolfos_linuxabi::path::FONTS;

pub struct Global<T>(RefCell<T>);

// SAFETY: only `fonts` uses them, behind its lock.
unsafe impl<T> Sync for Global<T> {}

impl<T> Global<T> {
    pub const fn new(value: T) -> Self {
        Self(RefCell::new(value))
    }
    pub fn get(&self) -> RefMut<'_, T> {
        self.0.borrow_mut()
    }
}

static FILE: Shared<Option<i64>> = Shared::new(None);
/// A part of the file WolfLinux has them in.
pub fn fonts(offset: u64, to: &mut [u8]) -> Result<usize, i32> {
    let mut file = FILE.take();
    let file = match *file {
        Some(known) => known,
        None => {
            let path = alloc::format!("{FONTS}\0");
            let new = sys!(2, path.as_ptr(), 0x8_0000, 0)?;
            *file = Some(new as i64);
            new as i64
        }
    };
    sys!(17, file, to.as_mut_ptr(), to.len(), offset).map(|n| n as usize)
}
