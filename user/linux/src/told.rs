//! What `/proc` says of this process and its machine (ADR-0563).

use alloc::{string::String, vec::Vec};
use core::arch::x86_64::{__cpuid, __cpuid_count, CpuidResult};

use crate::{files, linux::Linux};
use wolfos_linuxabi::{
    PAGE,
    proc::{Facts, Processor, Told},
};

/// The letters in some registers.
fn letters(registers: impl IntoIterator<Item = u32>) -> String {
    let bytes: Vec<u8> = registers.into_iter().flat_map(u32::to_le_bytes).take_while(|&b| b != 0).collect();
    String::from_utf8_lossy(&bytes).trim().into()
}

fn processor() -> Processor {
    let first = __cpuid(0);
    let one = __cpuid(1);
    let (family, model) = (one.eax >> 8 & 15, one.eax >> 4 & 15);
    let seven = if first.eax >= 7 { __cpuid_count(7, 0).ebx } else { 0 };
    let named = __cpuid(0x8000_0000).eax >= 0x8000_0004;
    let name = (0x8000_0002..=0x8000_0004).filter(|_| named).map(__cpuid).flat_map(|CpuidResult { eax, ebx, ecx, edx }| [eax, ebx, ecx, edx]);
    Processor {
        maker: letters([first.ebx, first.edx, first.ecx]),
        name: letters(name),
        family: if family == 15 { family + (one.eax >> 20 & 0xff) } else { family },
        model: if matches!(family, 6 | 15) { model | one.eax >> 12 & 0xf0 } else { model },
        stepping: one.eax & 15,
        can: [one.edx, one.ecx, seven],
    }
}

impl Linux {
    pub fn told(&self, what: Told) -> Vec<u8> {
        let regions: Vec<_> = self.space.each().collect();
        let program = files::program();
        Facts {
            processor: processor(),
            running: wolfos::ticks(),
            process: wolfos::pid(),
            parent: self.parent(),
            threads: self.threads.len(),
            program: &program,
            words: &self.words,
            most: wolfos::most_memory() / PAGE,
            used: self.space.present().iter().map(|(_, count)| count).sum(),
            regions: &regions,
        }
        .text(what)
    }
}
