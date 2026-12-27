//! What Limine loaded beside the kernel: the files that make another disk
//! start WolfOS (ADR-0437). They come from the medium this kernel came from,
//! a CD image or an installed disk, and are as trustworthy as the kernel.
//!
//! None of them is required: a medium without them starts as before, and
//! only `disk install` is refused.

use limine::file::File;
use limine::module::InternalModule;
use limine::request::{ExecutableFileRequest, ModulesRequest};
use wolfos_model::system_disk::{Files, Slot};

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
]);

/// The fonts, if the medium has any (ADR-0449): the CD's own file, or on an
/// installed disk the one its configuration names beside this kernel.
pub fn fonts() -> Option<&'static [u8]> {
    modules().iter().find(|file| file.path().ends_with(".ttc") || file.path().ends_with(".TTC")).map(|file| file.data())
}

fn modules() -> &'static [&'static File] {
    MODULES_REQUEST.response().map_or(&[][..], |response| response.modules())
}

/// The files, if all of them came, and the slot of an installed disk this
/// kernel was started from.
pub fn find() -> (Option<Files<'static>>, Option<Slot>) {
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
        })
    })();
    (files, slot)
}
