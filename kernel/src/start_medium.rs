//! What Limine loaded beside the kernel: the files that make another disk
//! start WolfOS (ADR-0437). They come from the medium this kernel came from,
//! a CD image or an installed disk, and are as trustworthy as the kernel.
//!
//! None of them is required: a medium without them starts as before, and
//! only `disk install` is refused.

use limine::file::File;
use limine::module::InternalModule;
use limine::request::{ExecutableFileRequest, FirmwareTypeRequest, ModulesRequest};
use wolfos_image::{Keys, Measurement};
use wolfos_model::boot_slots::Manifest;
use wolfos_model::system_disk::{Files, SIGNATURE, Slot};

#[used]
#[unsafe(link_section = ".requests")]
static EXECUTABLE_FILE_REQUEST: ExecutableFileRequest = ExecutableFileRequest::new();

#[used]
#[unsafe(link_section = ".requests")]
static MODULES_REQUEST: ModulesRequest = ModulesRequest::new_rev1(&[
    &InternalModule::new(c"/boot/limine/limine-bios.sys", c"", 0),
    &InternalModule::new(c"/boot/limine/limine-bios-hdd.bin", c"", 0),
    &InternalModule::new(c"/EFI/BOOT/BOOTX64.EFI", c"", 0),
    &InternalModule::new(c"/boot/wolf-fonts.ttc", c"", 0),
    &InternalModule::new(c"/boot/wolfos-start", c"", 0),
    &InternalModule::new(c"/boot/wolfos-kernel.sig", c"", 0),
]);

#[used]
#[unsafe(link_section = ".requests")]
static FIRMWARE_TYPE_REQUEST: FirmwareTypeRequest = FirmwareTypeRequest::new();

/// The fonts, if the medium has any (ADR-0449): the CD's own file, or on an
/// installed disk the one its configuration names beside this kernel.
pub fn fonts() -> Option<&'static [u8]> {
    modules().iter().find(|file| file.path().ends_with(".ttc") || file.path().ends_with(".TTC")).map(|file| file.data())
}

fn modules() -> &'static [&'static File] {
    MODULES_REQUEST.response().map_or(&[][..], |response| response.modules())
}

/// This kernel's own file.
#[cfg(protected_desktop)]
pub fn kernel() -> Option<&'static [u8]> {
    EXECUTABLE_FILE_REQUEST.response().map(|response| response.executable_file().data())
}

/// Whether UEFI started the machine, and not a BIOS.
pub fn by_uefi() -> bool {
    FIRMWARE_TYPE_REQUEST.response().is_some_and(|response| matches!(response.firmware_type, 1 | 2))
}

/// The identifier of the disk it was read from, if that has one.
pub fn disk() -> Option<[u8; 16]> {
    // The protocol has it behind five words of 8 bytes and six of 4. The
    // crate's `File` leaves out one of the six, which nobody uses, and does
    // not promise the order in which its `Uuid` lies in memory.
    const AT: usize = 5 * 8 + 6 * 4;
    const _: () = assert!(size_of::<File>() >= AT + 16);
    let file = core::ptr::from_ref(EXECUTABLE_FILE_REQUEST.response()?.executable_file()).cast::<u8>();
    // SAFETY: inside the file's description, which stays where it is; any
    // bytes are an identifier.
    let id = unsafe { file.add(AT).cast::<[u8; 16]>().read() };
    (id != [0; 16]).then_some(id)
}

/// The files, if all of them came, and the slot of an installed disk this
/// kernel was started from, with whether it is on trial there.
pub fn find() -> (Option<Files<'static>>, Option<(Slot, bool)>) {
    let Some(kernel) = EXECUTABLE_FILE_REQUEST.response().map(|response| response.executable_file()) else {
        return (None, None);
    };
    // The strings and the files stay: they lie in memory that Limine
    // reports as executable and modules, which nobody frees.
    let slot = Slot::from_command_line(kernel.cmdline());
    let named = |name: &str| modules().iter().find(|file| file.path().ends_with(name)).map(|file| file.data());
    let files = (|| {
        Some(Files {
            kernel: kernel.data(),
            bios_sys: named("/limine-bios.sys")?,
            bios_stages: named("/limine-bios-hdd.bin")?,
            uefi: named("/BOOTX64.EFI")?,
            fonts: fonts().unwrap_or(&[]),
            start: named("/wolfos-start")?,
            signature: named("/wolfos-kernel.sig").unwrap_or(&[]),
        })
    })();
    (files, slot)
}

/// Whether a WolfStart with the keys in `keys`, a sector of its file, would
/// start this kernel. It decides again itself at every start: this only says
/// so before anything is written.
pub fn accepts(keys: &[u8], kernel: &Manifest, bytes: u64, signature: &[u8; SIGNATURE]) -> bool {
    let measured = Measurement { sha256: kernel.digest, len: bytes };
    Keys::parse(keys).is_some_and(|keys| wolfos_image::accept(keys.list(), kernel, signature, measured).is_ok())
}
