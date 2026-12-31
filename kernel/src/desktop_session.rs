//! WolfDesktop on the normal boot (ADR-0328): after WOLFOS_BOOT_OK the
//! kernel shows the desktop, a status bar and the WolfShell terminal
//! window, in the boot framebuffer and takes the PS/2 keyboard (IRQ1) and,
//! when the controller has one, the PS/2 mouse (IRQ12) as its input.
//!
//! Composition, routing, the shell and the arrow are the host-tested
//! modules this file only connects: `terminal_window::desk`,
//! `desktop_shell`, `ps2_set1_hid`, `ps2_mouse` and `desktop_cursor`. This
//! file owns the framebuffer copy, the input loop and the shell's actions.
//!
//! Boot CPU only. Nothing here maps memory, starts a driver or touches
//! DMA; the framebuffer is the one Limine mapped, or one `desktop_screens`
//! did, written with volatile stores inside bounds checked beforehand.

use crate::desktop_output::Shown;
use crate::hid_keymap::Layout;
use crate::desktop_screens::{Adapters, Frame, Shared};
use crate::desktop_shell::{Action, CoreState, CoreTicks, DeviceInfo, Facts, SmpReport, NetConnection, NetConsent, NetInfo, DevicePlace, NetState, SoundChange, SoundInfo, ProcInfo, ProcState, Processes, RunEnd, Volume};
use crate::ps2_set1_hid::Set1;
use crate::taskbar::State;
use crate::terminal_window::desk::{self, Desk, Outcome};
use crate::wolf_editor::Editor;
use crate::wolf_files::{self, Files};
use wolfos_model::words::{Reader, Words};
use wolfos_model::audio_mixer::{Mixer, Queues};
use wolfos_model::audio_service::{self, Backend, Controls};
use wolfos_model::app_permissions::PermissionError;
use wolfos_model::net_policy::Policy;
use wolfos_model::net_service;
use wolfos_model::{wolfgpu, wolfgpu_memory};
use wolfos_model::display_viewport::{AUTO, Viewport};
use wolfos_model::pixel_order::Order;
use wolfos_model::process_calls;
use wolfos_model::camera_service;
use wolfos_model::clipboard;
use wolfos_model::console_input;
use wolfos_model::questions;
use wolfos_model::power_policy;
use wolfos_model::{font_service, part_service, random_service, rest};
use wolfos_model::screen_modes::SCREENS;
use wolfos_model::screenshot::Shot;
use wolfos_model::speech::Speaker;
use wolfos_model::wolfgpu_backend::Report;
use wolfos_model::boot_slots::SlotState;
use wolfos_model::system_disk;
use crate::{
    acpi_walk, ap_desktop, app_files, app_windows, ipc_ports, ps2_irq, ps2_mouse, serial, shared_memory, user_app, user_heap,
    win_calls,
};
use crate::user_app::{Demand, cycles};
use crate::user_copy::MAX_COPY;
use core::cell::RefCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicU64, Ordering};

/// What the shell's facts are read from, fixed at boot.
pub struct Boot {
    /// Limine's memory map.
    pub entries: &'static [&'static limine::memmap::Entry],
    pub framebuffer: *mut u8,
    pub width: u64,
    pub height: u64,
    pub pitch: u64,
    /// How large its screen says it is.
    pub millimetres: Option<(u32, u32)>,
    pub shifts: (u8, u8, u8),
    pub cpus: usize,
    pub pci: crate::pci::PciSummary,
    pub power: Option<acpi_walk::PowerPlan>,
    /// What kind of machine it is (ADR-0469).
    pub device: wolfos_model::device_profile::Seen,
    /// Where the firmware's tables are.
    pub acpi: crate::acpi_layout::RsdpInfo,
    /// Limine's higher-half direct map, for Ring 3 program launches.
    pub hhdm: u64,
    /// The fonts file the start-up medium brings (ADR-0449).
    pub fonts: Option<&'static [u8]>,
    /// The files that make a disk start WolfOS, and the slot of such a disk
    /// that this kernel came from.
    pub medium: (Option<system_disk::Files<'static>>, Option<(system_disk::Slot, bool)>),
}

impl Boot {
    /// The screens. Called once: it maps the adapters it finds.
    pub fn adapters(&self) -> Adapters {
        let frame = Frame {
            pixels: self.framebuffer.cast::<u32>(),
            stride: (self.pitch / 4) as usize,
            width: self.width as u32,
            height: self.height as u32,
            // `desktop` refuses any other layout before it draws.
            order: Order::of(self.shifts).unwrap_or(Order::BlueFirst),
        };
        Adapters::find(frame, self.millimetres, self.hhdm, self.entries)
    }
}

/// The legacy IDE disk, which a live start never touches (ADR-0604).
#[cfg(not(feature = "live-usb"))]
mod legacy_disk {
    use super::*;
    use crate::ata_pio;
    use wolfos_model::write_behind::{Command, Drive, Failure};

    /// The persistent disk, when a legacy IDE channel has one (ADR-0342).
    struct AtaDisk(ata_pio::Ata<ata_pio::LegacyPorts>, Command);

    fn ata_failure(error: ata_pio::AtaError) -> Failure {
        match error {
            ata_pio::AtaError::Timeout => Failure::Broken("command_timeout"),
            _ => Failure::Refused,
        }
    }

    /// One command at a time, moved by the processor itself.
    impl Drive for AtaDisk {
        fn blocks(&self) -> u64 {
            self.0.sectors()
        }
        fn start_read(&mut self, _: usize, lba: u64, count: usize) -> Result<(), Failure> {
            self.1 = Command::Read(0);
            self.0.start_read(lba, count).map_err(ata_failure)
        }
        fn take(&mut self, _: usize, blocks: &mut [u8]) {
            self.0.take(blocks);
        }
        fn start_write(&mut self, _: usize, lba: u64, blocks: &[u8], _: bool) -> Result<(), Failure> {
            self.1 = Command::Write(0);
            self.0.start_write(lba, blocks).map_err(ata_failure)
        }
        fn start_flush(&mut self) -> Result<(), Failure> {
            self.1 = Command::Flush;
            self.0.start_flush().map_err(ata_failure)
        }
        fn finished(&mut self) -> Option<(Command, Result<(), Failure>)> {
            Some((self.1, self.0.finished()?.map_err(ata_failure)))
        }
        fn restart(&mut self) -> Result<(), &'static str> {
            self.0.restart();
            Ok(())
        }
    }

    static mut ATA_DISK: Option<AtaDisk> = None;

    /// A disk on the primary channel of a PCI IDE controller in
    /// compatibility mode. No port is touched unless PCI reports one, and no
    /// DMA or PCI command register is ever written.
    pub(super) fn find_disk() -> Option<&'static mut dyn wolf_files::Disk> {
        let mut legacy = None;
        crate::pci::for_each_function(|address| {
            let id = crate::pci::function_identity(address);
            if ata_pio::legacy_primary(id.class, id.subclass, id.programming_interface) {
                legacy = legacy.or(Some(address));
            }
        });
        let Some(controller) = legacy else {
            serial::write_line("WOLFOS_DISK_NONE reason=no_legacy_ide_channel");
            return None;
        };
        match ata_pio::Ata::probe(ata_pio::LegacyPorts, ata_pio::PRIMARY, ata_pio::PRIMARY_CONTROL) {
            Ok(ata) => {
                serial::write_fmt(format_args!("WOLFOS_DISK_FOUND bus=ata_pio sectors={} dma=0\n", ata.sectors()));
                crate::device_watch::claim(controller, "ATA PIO", false);
                // SAFETY: boot CPU only, once, before the desk exists.
                let slot = unsafe { &mut *(&raw mut ATA_DISK) };
                Some(crate::desktop_disk::lend(slot.insert(AtaDisk(ata, Command::Flush))))
            }
            Err(error) => {
                serial::write_fmt(format_args!("WOLFOS_DISK_NONE reason={error:?}\n"));
                None
            }
        }
    }
}
#[cfg(not(feature = "live-usb"))]
use legacy_disk::find_disk;

/// The HHDM offset launches need; fixed before the desk starts.
static HHDM: AtomicU64 = AtomicU64::new(0);

/// The kernel's process table (`user_app`), as the shell and desk use it.
struct KernelProcs<'s, 'd> {
    services: &'s RefCell<Services<'d>>,
}

fn info(info: &user_app::Info) -> ProcInfo {
    let state = match info.state {
        user_app::State::Ready => ProcState::Ready,
        user_app::State::Sleeping(_) => ProcState::Sleeping,
        user_app::State::Ended(exit) => ProcState::Ended(match exit {
            user_app::Exit::Status(status) => RunEnd::Exited(status),
            user_app::Exit::Fault { vector, rip, .. } => RunEnd::Fault { vector, rip },
            user_app::Exit::Killed => RunEnd::Killed,
            user_app::Exit::BadFrame => RunEnd::BadFrame,
            user_app::Exit::CpuLost => RunEnd::CpuLost,
        }),
    };
    let frames = if matches!(info.state, user_app::State::Ended(_)) { info.freed } else { info.frames };
    ProcInfo {
        pid: info.pid,
        name: info.name,
        state,
        ticks: info.ticks,
        syscalls: info.syscalls,
        frames,
        priority: info.priority,
        cpu: info.cpu,
        affinity: info.affinity,
        migrations: info.migrations,
    }
}

/// Every program's open files: 8 at most in all, 2 of them being written.
static mut APP_FILES: MaybeUninit<app_files::AppFiles<8, 2, 2048>> = MaybeUninit::uninit();

/// `run` made it, before any program could start.
///
/// # Safety
/// Boot CPU only, and no other borrow of it may be alive.
unsafe fn open_files() -> &'static mut app_files::AppFiles<8, 2, 2048> {
    // SAFETY: as the caller promises.
    unsafe { (*(&raw mut APP_FILES)).assume_init_mut() }
}
/// Message ports between programs (ADR-0351).
static mut PORTS: ipc_ports::Ports = ipc_ports::Ports::new();
/// Which program started which (ADR-0439).
static mut CHILDREN: process_calls::Children<{ user_app::MAX * process_calls::PER_PARENT }> = process_calls::Children::new();
/// Programs that wait until what they saved is on the disk (ADR-0482).
static mut SYNCS: app_files::Syncs<{ user_app::MAX }> = app_files::Syncs::new();
/// Who may use audio, and the queues between programs and the device: too
/// large for the stack. `run` alone borrows them, once.
static mut AUDIO: audio_service::Service<32> = audio_service::Service::new();
static mut AUDIO_QUEUES: Queues = Queues::new();
static mut NETWORK: net_service::Service<32> = net_service::Service::new();
/// Who may see through the camera, and who does (ADR-0486).
static mut CAMERAS: camera_service::Service<32> = camera_service::Service::new();

/// `work` with that and the camera there is, if one is.
fn cameras<T>(work: impl FnOnce(&mut camera_service::Service<32>, &mut dyn camera_service::Backend) -> T) -> T {
    #[cfg(protected_desktop)]
    let mut camera = crate::usb_host::camera::Shown;
    #[cfg(not(protected_desktop))]
    let mut camera = camera_service::NoCamera;
    // SAFETY: boot CPU only, no interrupt handler comes here, and no `work`
    // below calls this again.
    work(unsafe { &mut *(&raw mut CAMERAS) }, &mut camera)
}

/// The devices for one run of the desktop, and who may use them. Every
/// program reaches the audio device only through the mixer (ADR-0425) and
/// the network only through connections of its own (ADR-0431). Normal boot
/// has no admitted DMA backend for either and passes `NoDevice`, which
/// refuses every open.
struct Services<'d> {
    service: &'d mut audio_service::Service<32>,
    queues: &'d mut Queues,
    device: &'d mut dyn Backend,
    network: &'d mut net_service::Service<32>,
    link: &'d mut dyn net_service::Backend,
    /// The screen reader's voice, heard through the same mixer (ADR-0460).
    speaker: &'d RefCell<Speaker>,
    spoken: Spoken,
    /// The desktop's volume.
    volume: Controls,
}


/// What came of the words the voice was given last.
#[derive(Default)]
struct Spoken {
    /// Blocks of 5 ms made.
    blocks: usize,
    /// Clock ticks when it was given them, and when the first block was made.
    given: u64,
    first: u64,
    /// Cycles since then, and those that went into making sound.
    from: u64,
    busy: u64,
}

impl<'d> Services<'d> {
    fn parts(&mut self) -> (&mut audio_service::Service<32>, Mixer<'_, dyn Backend + 'd>) {
        (self.service, Mixer { queues: self.queues, device: self.device })
    }
    fn stop(&mut self) {
        let (service, mut mixer) = self.parts();
        service.end_all(&mut mixer);
        mixer.stop();
        cameras(|service, camera| service.end_all(camera));
        self.network.end_all(self.link);
        self.link.stop();
    }
    /// Whether something is played, heard or filmed: nobody wants the screen
    /// dark meanwhile.
    fn watched(&mut self) -> bool {
        let mut any = false;
        self.service.each_stream(&Mixer { queues: &mut *self.queues, device: &mut *self.device }, |_, _, _| any = true);
        any || cameras(|service, camera| service.user(camera)).is_some()
    }
    /// Follow both devices; at least 100 times a second.
    fn poll(&mut self) {
        self.parts().1.pump();
        self.speak();
        self.link.poll();
    }
    /// Whether a device or a voice has to be looked after at each tick.
    fn ticks(&mut self) -> bool {
        self.queues.sounding() || self.speaker.borrow().speaking() || self.spoken.blocks > 0 || self.link.polled()
    }
    /// Go on with what the screen reader says. Without a device to hear it on
    /// its words are not kept.
    fn speak(&mut self) {
        // The desk has it only while it tells it something.
        let mut speaker = self.speaker.borrow_mut();
        let cut = speaker.take_cut();
        if cut || !speaker.speaking() && self.spoken.blocks > 0 {
            self.spoken_line(cut);
        }
        let volumes = [Controls::new().at(speaker.loud), self.volume];
        let spoken = &mut self.spoken;
        if spoken.from == 0 && speaker.speaking() {
            (spoken.given, spoken.from) = (user_app::ticks(), cycles());
        }
        let mut mixer = Mixer { queues: &mut *self.queues, device: &mut *self.device };
        let made = self.service.speak(volumes, cut, &mut mixer, &mut |pcm| {
            let from = cycles();
            let more = speaker.block(pcm);
            spoken.busy += cycles() - from;
            more
        });
        speaker.heard = made.is_some();
        match made {
            Some(blocks) => {
                if spoken.blocks == 0 && blocks > 0 {
                    spoken.first = user_app::ticks();
                }
                spoken.blocks += blocks;
            }
            None if speaker.speaking() => {
                speaker.stop();
                speaker.take_cut();
            }
            None => {}
        }
    }
    /// How saying something went, for the log: never what was said.
    fn spoken_line(&mut self, cut: bool) {
        let Spoken { blocks, given, first, from, busy } = core::mem::take(&mut self.spoken);
        let ms = |ticks: u64| ticks * 1000 / u64::from(user_app::TICK_HZ);
        if blocks > 0 {
            serial::write_fmt(format_args!(
                "WOLFOS_DESKTOP_SPEECH ms={} wait_ms={} took_ms={} busy_permille={} cut={}\n",
                blocks * 5, ms(first - given), ms(user_app::ticks() - given),
                busy * 1000 / (cycles() - from).max(1), u8::from(cut),
            ));
        }
    }
    /// The process was admitted: it may be given consent from now on.
    fn enroll(&mut self, pid: u64, name: &str, image: &[u8], approved: Option<&'static [u8]>) -> bool {
        self.service.enroll(pid, image, approved).is_ok()
            && self.network.enroll(pid, name, image, approved).is_ok()
            && cameras(|service, _| service.enroll(pid, image, approved)).is_ok()
    }
    /// It runs an installed package that was granted `may`: the person can
    /// allow it that from now on (ADR-0536).
    fn vouch(&mut self, pid: u64, may: u32) -> bool {
        use crate::wolfpkg::{CAMERA, MICROPHONE, NETWORK};
        (may & NETWORK == 0 || self.network.vouch(pid).is_ok())
            && (may & MICROPHONE == 0 || self.service.vouch(pid).is_ok())
            && (may & CAMERA == 0 || cameras(|service, _| service.vouch(pid)).is_ok())
    }
    /// Consent, streams and connections end with the process.
    fn retire(&mut self, pid: u64) {
        let (service, mut mixer) = self.parts();
        service.retire(pid, &mut mixer);
        self.network.retire(pid, self.link);
        cameras(|service, camera| service.retire(pid, camera));
    }
}

/// What programs that start programs may reach (ADR-0439).
struct Family<'f, 'a, 's> {
    desk: &'f mut Desk<'a>,
    services: &'f RefCell<Services<'s>>,
}

impl process_calls::Backend for Family<'_, '_, '_> {
    fn confined(&self, pid: u64) -> bool {
        // SAFETY: the boot CPU alone serves calls, and this borrow ends here.
        unsafe { open_files().is_confined(pid) }
    }
    fn free(&self) -> usize {
        user_app::free_slots()
    }
    fn ready(&mut self, parent: u64, program: process_calls::Program<'_>) -> bool {
        match program {
            process_calls::Program::BuiltIn(_) => true,
            process_calls::Program::Installed { path, .. } => self.desk.ready(parent, path),
        }
    }
    fn start(&mut self, parent: u64, program: process_calls::Program<'_>, args: &[u8]) -> Result<u64, process_calls::Error> {
        use process_calls::{Error, Program};
        // As `run` starts it: its own identity, consent to nothing.
        let mut procs = KernelProcs { services: self.services };
        let started = match program {
            Program::BuiltIn(name) => {
                user_app::image(name).ok_or(Error::NotFound)?;
                procs.spawn(name, args)
            }
            Program::Installed { path, name } => {
                if !self.desk.primary_entry_exists(path) {
                    return Err(Error::NotFound);
                }
                self.desk.spawn_installed(&mut procs, name, path, args)
            }
        };
        let pid = started.map_err(|_| Error::NotAProgram)?;
        if user_app::inherit(parent, pid).is_err() {
            let _ = user_app::kill(pid);
            return Err(Error::Again);
        }
        serial::write_fmt(format_args!("WOLFOS_APP_CHILD pid={pid} parent={parent}\n"));
        Ok(pid)
    }
    fn kill(&mut self, pid: u64) {
        // Refused only if it has just ended by itself.
        let _ = user_app::kill(pid);
    }
}

/// Serve a call of a program that starts others; true once answered.
#[inline(never)]
fn process_call(desk: &mut Desk<'_>, services: &RefCell<Services<'_>>, request: &user_app::Request, now: u64) -> bool {
    // SAFETY: boot CPU only; the desktop alone serves calls.
    let children = unsafe { &mut *(&raw mut CHILDREN) };
    let mut answer = process_calls::Answer::Now(app_files::EFAULT);
    user_app::user_memory(request.pid, |memory| {
        let family = &mut Family { desk, services };
        answer = children.call(request.pid, request.number, request.args, (request.since, now), family, memory);
        0
    });
    let process_calls::Answer::Now(value) = answer else { return false };
    let _ = user_app::answer(request.pid, value);
    true
}

impl audio_service::UserMemory for dyn app_files::UserMemory + '_ {
    // One checked copy moves at most `MAX_COPY` bytes; PCM comes in larger
    // pieces. A fault part way refuses the call: nothing is played, and
    // recorded frames stay queued.
    fn read(&mut self, at: u64, dst: &mut [u8]) -> bool {
        (at..).step_by(MAX_COPY).zip(dst.chunks_mut(MAX_COPY)).all(|(at, part)| app_files::UserMemory::read(self, at, part))
    }
    fn write(&mut self, at: u64, src: &[u8]) -> bool {
        (at..).step_by(MAX_COPY).zip(src.chunks(MAX_COPY)).all(|(at, part)| app_files::UserMemory::write(self, at, part))
    }
}

/// WolfFiles' volume, as program file calls read it.
struct DeskFiles<'d, 'a>(&'d mut Desk<'a>);

impl app_files::Store for DeskFiles<'_, '_> {
    fn read_file(&mut self, path: &str, out: &mut [u8]) -> Result<usize, app_files::Fail> {
        self.0.read_file(path, out).map_err(fail)
    }
    fn make_folder(&mut self, path: &str) -> Result<(), app_files::Fail> {
        match self.0.make_folder(path) {
            Err(crate::wolf_files::Error::AlreadyExists) => match self.0.is_folder(path) {
                true => Ok(()),
                false => Err(app_files::Fail::Io),
            },
            other => other.map_err(fail),
        }
    }
    fn write_file(&mut self, path: &str, data: &[u8]) -> Result<(), app_files::Fail> {
        self.0.write_file(path, data).map_err(fail)
    }
    fn list(&mut self, path: &str, each: &mut dyn FnMut(&str, bool)) -> Result<(), app_files::Fail> {
        self.0.list_folder(path, each).map_err(|error| match error {
            crate::wolf_files::Error::NotADirectory => app_files::Fail::Folder,
            other => fail(other),
        })
    }
    fn remove(&mut self, path: &str) -> Result<(), app_files::Fail> {
        self.0.remove_entry(path).map_err(fail)
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), app_files::Fail> {
        self.0.rename_entry(from, to).map_err(fail)
    }
    fn info(&mut self, path: &str) -> Result<(u64, bool), app_files::Fail> {
        self.0.entry_info(path).ok_or(app_files::Fail::NotFound)
    }
    fn changed(&mut self, path: &str) -> Option<u64> {
        self.0.entry_date(path)
    }
    fn volume_room(&mut self) -> Option<(u64, u64)> {
        self.0.files().room_kib()
    }
    fn ready(&mut self, who: u64, path: &str) -> bool {
        self.0.ready(who, path)
    }
    fn room(&mut self, who: u64, bytes: usize) -> bool {
        self.0.room(who, bytes)
    }
    fn parts(&mut self, _path: Option<&str>) -> Option<&mut dyn app_files::Parts> {
        Some(self)
    }
}

/// Files too large to be kept in memory (ADR-0532).
impl app_files::Parts for DeskFiles<'_, '_> {
    fn hold(&mut self, path: &str) -> Result<(u64, u64), app_files::Fail> {
        self.0.files().hold(path).map_err(fail)
    }
    fn check(&mut self, who: u64, id: u64) -> Result<app_files::Checked, app_files::Fail> {
        use crate::wolf_files::Step;
        match self.0.files().check_hold(who, id).map_err(fail)? {
            Step::Waits => Ok(app_files::Checked::Waits),
            Step::Went => {
                // There is more to do at once.
                crate::desktop_disk::want();
                Ok(app_files::Checked::Went)
            }
            Step::Done => Ok(app_files::Checked::Whole),
        }
    }
    fn ready(&mut self, who: u64, id: u64, offset: u64, len: usize) -> bool {
        self.0.files().hold_ready(who, id, offset, len)
    }
    fn read(&mut self, id: u64, offset: u64, out: &mut [u8]) -> Result<usize, app_files::Fail> {
        self.0.files().read_hold(id, offset, out).map_err(fail)
    }
    fn draft(&mut self) -> Result<u64, app_files::Fail> {
        self.0.files().draft().map_err(fail)
    }
    fn append(&mut self, id: u64, data: &[u8]) -> Result<(), app_files::Fail> {
        self.0.files().append(id, data).map_err(fail)
    }
    fn finish(&mut self, id: u64, path: &str) -> Result<(), app_files::Fail> {
        self.0.files().finish(id, path).map_err(fail)
    }
    fn let_go(&mut self, id: u64) {
        self.0.files().drop_hold(id);
    }
}

/// The desk's side of a program's window calls (ADR-0349).
struct DeskWindows<'d, 'a>(&'d mut Desk<'a>);

impl win_calls::Windows for DeskWindows<'_, '_> {
    fn create(&mut self, pid: u64, width: u32, height: u32, title: &[u8]) -> Result<u64, win_calls::Refused> {
        let handle = self.0.program_create(pid, width, height, title).map_err(refused)?;
        serial::write_fmt(format_args!(
            "WOLFOS_APP_WINDOW pid={pid} handle={handle:#x} width={width} height={height} title={}\n",
            core::str::from_utf8(title).unwrap_or("?")
        ));
        Ok(handle)
    }
    fn draw(&mut self, pid: u64, handle: u64, list: &[u8]) -> Result<u64, win_calls::Refused> {
        self.0.program_draw(pid, handle, list).map(|drawn| drawn.commands as u64).map_err(refused)
    }
    fn access(&mut self, pid: u64, handle: u64, list: &[u8]) -> Result<(), win_calls::Refused> {
        self.0.program_access(pid, handle, list).map_err(refused)
    }
    fn notice(&mut self, pid: u64, handle: u64, text: &str) -> Result<(), win_calls::Refused> {
        self.0.program_notice(pid, handle, text).map_err(refused)
    }
    fn title(&mut self, pid: u64, handle: u64, title: &[u8]) -> Result<(), win_calls::Refused> {
        self.0.program_title(pid, handle, title).map_err(refused)
    }
    fn size(&mut self, pid: u64, handle: u64, width: u32, height: u32) -> Result<(), win_calls::Refused> {
        self.0.program_size(pid, handle, width, height).map_err(refused)
    }
    fn most(&self) -> (u32, u32) {
        self.0.program_most()
    }
    fn look(&self) -> (u16, u16) {
        self.0.look()
    }
    fn event(&mut self, pid: u64, handle: u64) -> Result<Option<[u8; win_calls::EVENT_BYTES]>, win_calls::Refused> {
        Ok(self.0.program_event(pid, handle).map_err(refused)?.map(|event| event.bytes))
    }
    fn destroy(&mut self, pid: u64, handle: u64) -> Result<(), win_calls::Refused> {
        self.0.program_destroy(pid, handle).map_err(refused)
    }
    fn image_create(&mut self, pid: u64, width: u32, height: u32) -> Result<u64, win_calls::Refused> {
        self.0.image_create(pid, width, height).map_err(refused)
    }
    fn image_write(&mut self, pid: u64, handle: u64, y: u32, rows: &[u32]) -> Result<(), win_calls::Refused> {
        self.0.image_write(pid, handle, y, rows).map_err(refused)
    }
    fn image_destroy(&mut self, pid: u64, handle: u64) -> Result<(), win_calls::Refused> {
        self.0.image_destroy(pid, handle).map_err(refused)
    }
    fn clip_set(&mut self, pid: u64, handle: u64, at: usize, part: &[u8]) -> Result<u64, win_calls::Refused> {
        let (clip, window) = self.0.program_clip(pid, handle).map_err(refused)?;
        clip.give(window, at, part).map(|given| given as u64).map_err(no_clip)
    }
    fn clip_get(&mut self, pid: u64, handle: u64, at: usize, to: &mut [u8]) -> Result<usize, win_calls::Refused> {
        let (clip, window) = self.0.program_clip(pid, handle).map_err(refused)?;
        let text = clip.take(window, at).map_err(no_clip)?;
        let len = text.len().min(to.len());
        to[..len].copy_from_slice(&text[..len]);
        Ok(len)
    }
    fn clip_any(&mut self, pid: u64, handle: u64) -> Result<bool, win_calls::Refused> {
        self.0.program_clip(pid, handle).map(|(clip, _)| !clip.is_empty()).map_err(refused)
    }
}

fn no_clip(error: clipboard::No) -> win_calls::Refused {
    match error {
        clipboard::No::Denied => win_calls::Refused::Denied,
        clipboard::No::Invalid => win_calls::Refused::Invalid,
    }
}

fn refused(error: desk::ProgramError) -> win_calls::Refused {
    match error {
        desk::ProgramError::Window(app_windows::Fail::Handle) => win_calls::Refused::Handle,
        desk::ProgramError::Window(app_windows::Fail::Full) => win_calls::Refused::Full,
        desk::ProgramError::Window(_) | desk::ProgramError::List(_) | desk::ProgramError::Access => win_calls::Refused::Invalid,
        // The window was found, so WolfGPU refusing its surface means the
        // process holds as much as it may.
        desk::ProgramError::Gpu(wolfgpu::Error::Quota | wolfgpu::Error::Full) => win_calls::Refused::Full,
        desk::ProgramError::NoImage => win_calls::Refused::Handle,
        desk::ProgramError::Later => win_calls::Refused::Later,
        // The image pool has no range that large now.
        desk::ProgramError::Memory(wolfgpu_memory::Error::NoRoom | wolfgpu_memory::Error::TooManyBlocks) => {
            win_calls::Refused::Full
        }
        desk::ProgramError::ImageSize => win_calls::Refused::Invalid,
        desk::ProgramError::Gpu(_) | desk::ProgramError::Memory(_) | desk::ProgramError::Desk => {
            win_calls::Refused::Desk
        }
    }
}

fn fail(error: crate::wolf_files::Error) -> app_files::Fail {
    use crate::wolf_files::Error;
    match error {
        Error::NotFound | Error::NotADirectory | Error::BadName | Error::TooDeep => app_files::Fail::NotFound,
        Error::IsADirectory => app_files::Fail::Folder,
        Error::BufferTooSmall => app_files::Fail::TooLarge,
        Error::ReadOnly => app_files::Fail::Permission,
        Error::AlreadyExists => app_files::Fail::Exists,
        Error::NotEmpty => app_files::Fail::NotEmpty,
        Error::IntoItself => app_files::Fail::BadPlace,
        Error::NoSpace | Error::DirectoryFull | Error::TooFragmented => app_files::Fail::Full,
        _ => app_files::Fail::Io,
    }
}

/// An ELF file read for `run FILE.elf`, or a whole file a program reads;
/// zero at boot (.bss).
static mut ELF_FILE: [u8; ELF_FILE_BYTES] = [0; ELF_FILE_BYTES];
const ELF_FILE_BYTES: usize = app_files::MAX_FILE;

impl KernelProcs<'_, '_> {
    fn start(&mut self, name: &str, image: &[u8], args: &[u8], approved: Option<&'static [u8]>) -> Result<u64, &'static str> {
        match user_app::spawn(name, image, HHDM.load(Ordering::Acquire), args) {
            Ok(pid) => {
                // Before any syscall can be served for this freshly
                // admitted, monotonically minted PID.
                if !self.services.borrow_mut().enroll(pid, name, image, approved) {
                    let _ = user_app::kill(pid);
                    return Err("the permission ledgers could not enroll the process");
                }
                let frames = user_app::leased(pid).unwrap_or(0);
                serial::write_fmt(format_args!("WOLFOS_APP_SPAWN name={name} pid={pid} frames={frames}\n"));
                Ok(pid)
            }
            Err(error) => {
                serial::write_fmt(format_args!("WOLFOS_APP_REFUSED name={name} reason={error:?}\n"));
                Err(error.reason())
            }
        }
    }
}

/// Whether `pid` is a process that has not ended.
fn live(pid: u64) -> bool {
    let mut live = false;
    user_app::each(|p| live |= p.pid == pid && !matches!(p.state, user_app::State::Ended(_)));
    live
}

impl Processes for KernelProcs<'_, '_> {
    fn spawn(&mut self, name: &str, args: &[u8]) -> Result<u64, &'static str> {
        let image = user_app::image(name).ok_or("no such program")?;
        self.start(name, image, args, Some(image))
    }
    fn spawn_file(&mut self, name: &str, path: &str, volume: &mut dyn Volume, args: &[u8]) -> Result<u64, &'static str> {
        // SAFETY: boot CPU only, and only here; the launch reads the bytes
        // before this returns, so the buffer is free again afterwards.
        let buffer = unsafe { &mut *(&raw mut ELF_FILE) };
        let n = volume.read(path, buffer).map_err(|why| match why {
            b"too_large" => "the file is larger than 4 MiB",
            _ => "cannot read the file",
        })?;
        serial::write_fmt(format_args!("WOLFOS_APP_FILE path={path} bytes={n}\n"));
        let (confine, may) = package_confinement(name, path, &buffer[..n], volume)?;
        let pid = self.start(name, &buffer[..n], args, None)?;
        if !self.services.borrow_mut().vouch(pid, may) {
            let _ = user_app::kill(pid);
            return Err("the permission ledgers could not enroll the process");
        }
        if confine {
            // SAFETY: the boot CPU alone serves file calls, and it is here:
            // the program makes none before this.
            let files = unsafe { open_files() };
            if files.confine(pid).is_err() {
                let _ = user_app::kill(pid);
                return Err("too many confined programs are running");
            }
            serial::write_fmt(format_args!("WOLFOS_APP_CONFINED pid={pid} name={name} folder=data/{name}\n"));
        }
        Ok(pid)
    }
    fn image(&self, name: &str) -> Option<&'static [u8]> {
        user_app::image(name)
    }
    fn kill(&mut self, pid: u64) -> Result<(), &'static str> {
        user_app::kill(pid).map_err(user_app::Error::reason)
    }
    fn set_priority(&mut self, pid: u64, priority: crate::desktop_shell::Priority) -> Result<(), &'static str> {
        user_app::set_priority(pid, priority).map_err(user_app::Error::reason)?;
        serial::write_fmt(format_args!("WOLFOS_APP_PRIORITY pid={pid} priority={}\n", priority.name()));
        Ok(())
    }
    fn each(&mut self, each: &mut dyn FnMut(&ProcInfo)) {
        user_app::each(|p| {
            if !matches!(p.state, user_app::State::Ended(_)) {
                each(&info(p));
            }
        });
    }
    fn cores(&mut self) -> Option<CoreTicks> {
        let (clock, busy) = ap_desktop::usage();
        Some(CoreTicks { clock, busy })
    }
    fn set_affinity(&mut self, pid: u64, mask: u64) -> Result<(), &'static str> {
        user_app::set_affinity(pid, mask).map_err(user_app::Error::reason)?;
        serial::write_fmt(format_args!("WOLFOS_APP_AFFINITY pid={pid} mask={mask:#x}\n"));
        Ok(())
    }
    fn gpu(&mut self, screen: usize) -> Report {
        crate::desktop_screens::report(screen)
    }
    fn painted(&mut self) -> (u64, u64) {
        crate::desktop_output::painted()
    }
    fn smp(&mut self) -> Option<SmpReport> {
        Some(user_app::smp_report())
    }
    fn microphone(&mut self, pid: u64, allow: bool) -> Result<(), &'static str> {
        if !live(pid) {
            serial::write_fmt(format_args!("WOLFOS_AUDIO_MIC_REFUSED pid={pid} reason=not_live\n"));
            return Err("no such live process");
        }
        // Only this trusted desktop command can grant consent.
        let mut services = self.services.borrow_mut();
        let (service, mut mixer) = services.parts();
        service.microphone(pid, allow, &mut mixer)
            .map_err(|_| {
                serial::write_fmt(format_args!("WOLFOS_AUDIO_MIC_REFUSED pid={pid} reason=unverified\n"));
                "only a verified built-in process can receive consent"
            })?;
        serial::write_fmt(format_args!("WOLFOS_AUDIO_MIC pid={pid} allowed={}\n", u8::from(allow)));
        Ok(())
    }
    fn camera(&mut self, pid: u64, allow: bool) -> Result<(), &'static str> {
        if !live(pid) {
            return Err("no such live process");
        }
        // Only this trusted desktop command can grant consent.
        cameras(|service, camera| service.allow(pid, allow, camera))
            .map_err(|_| "only a verified built-in process can receive consent")?;
        serial::write_fmt(format_args!("WOLFOS_CAMERA pid={pid} allowed={}\n", u8::from(allow)));
        Ok(())
    }
    fn watching(&mut self) -> Option<u64> {
        cameras(|service, camera| service.user(camera))
    }
    fn network(&mut self, each: &mut dyn FnMut(&NetConnection)) -> Option<NetInfo> {
        let services = self.services.borrow_mut();
        let now = services.link.network();
        services.network.each(&*services.link, |pid, phase, unsent| {
            use net_service::Phase;
            let state = match phase {
                Ok(Phase::Connecting) => NetState::Connecting,
                Ok(Phase::Open) => NetState::Open,
                Ok(Phase::Finished) => NetState::Finished,
                Err(_) => NetState::Failed,
            };
            each(&NetConnection { pid, state, unsent });
        });
        now.device.then_some(NetInfo {
            link: now.link, address: now.address, gateway: now.gateway, dns: now.dns,
            address6: now.address6, gateway6: now.gateway6, dns6: now.dns6, moved: now.moved,
        })
    }
    fn allow_network(&mut self, pid: u64, consent: NetConsent) -> Result<(), &'static str> {
        // Only this trusted desktop command can grant consent.
        let refused = |reason, said| {
            serial::write_fmt(format_args!("WOLFOS_NET_CONSENT_REFUSED pid={pid} reason={reason}\n"));
            Err(said)
        };
        if !live(pid) {
            return refused("not_live", "no such live process");
        }
        let services = &mut *self.services.borrow_mut();
        let done = match consent {
            NetConsent::Deny | NetConsent::Allow => services.network.allow(pid, consent == NetConsent::Allow, services.link),
            NetConsent::Serve | NetConsent::ServeAll => services.network.serve(pid, consent == NetConsent::ServeAll),
        };
        if done == Err(PermissionError::Blocked) {
            return refused("blocked", "you blocked this program (net app NAME ask)");
        }
        if done.is_err() {
            return refused("unverified", "only a verified built-in process can receive consent");
        }
        match consent {
            NetConsent::Serve | NetConsent::ServeAll => {
                serial::write_fmt(format_args!("WOLFOS_NET_CONSENT pid={pid} serves={}\n", if consent == NetConsent::Serve { "network" } else { "all" }));
            }
            _ => serial::write_fmt(format_args!("WOLFOS_NET_CONSENT pid={pid} allowed={}\n", u8::from(consent == NetConsent::Allow))),
        }
        Ok(())
    }
    fn net_policy(&mut self, change: &mut dyn FnMut(&mut Policy) -> bool) {
        let services = &mut *self.services.borrow_mut();
        let mut policy = *services.network.policy();
        if change(&mut policy) {
            services.network.decide(&policy, services.link);
            serial::write_fmt(format_args!(
                "WOLFOS_NET_POLICY network={} apps={} rules={} readable={}\n",
                if policy.off { "off" } else { "on" }, policy.apps().count(), policy.rules().count(), u8::from(!policy.damaged),
            ));
        }
    }
    fn speeds(&mut self, line: &mut dyn FnMut(core::fmt::Arguments<'_>)) {
        let Some(told) = crate::cpu_speed::told() else { return };
        if told.means.works() {
            line(format_args!("{}, to {}%", told.means.text(), told.ceiling));
        } else {
            line(format_args!("{}", told.means.text()));
        }
        for (cpu, mhz) in told.mhz.into_iter().enumerate() {
            if let Some(mhz) = mhz {
                line(format_args!("  CPU {cpu:<2}    {mhz} MHz"));
            }
        }
        if let Some(used) = crate::energy::milliwatts() {
            line(format_args!("Processors  {}", crate::desktop_shell::Watts(used)));
        }
        line(format_args!("Idle        {}", if told.deep { "deep sleep" } else { "halted" }));
    }
    fn watts(&mut self) -> Option<u32> {
        crate::energy::milliwatts()
    }
    fn joules(&mut self, pid: u64) -> Option<u64> {
        crate::energy::of(pid)
    }
    fn sensors(&mut self) -> wolfos_model::power_sensors::Readings {
        crate::acpi_sensors::readings()
    }
    fn devices(&mut self, each: &mut dyn FnMut(&DeviceInfo)) -> usize {
        let ledger = crate::device_watch::ledger();
        for entry in ledger.entries() {
            each(&DeviceInfo {
                at: DevicePlace::Pci(entry.at()),
                ids: Some((entry.found.vendor_id, entry.found.device_id)),
                kind: entry.found.kind(),
                name: Default::default(),
                support: entry.state().label(),
                word: entry.state().word(),
                dma: Some(entry.dma()),
                system: entry.system(),
            });
        }
        #[cfg(protected_desktop)]
        let others = crate::device_watch::usb(|ledger| *ledger).entries().map(|entry| each(&DeviceInfo::usb(entry))).count();
        #[cfg(not(protected_desktop))]
        let others = 0;
        ledger.total() + others
    }
    fn troubles(&mut self, each: &mut dyn FnMut(&wolfos_model::usb_ledger::Trouble)) {
        crate::device_watch::log().lines().for_each(each);
    }
    #[cfg(protected_desktop)]
    fn bluetooth(&mut self, ask: BluetoothAsk, out: &mut dyn FnMut(core::fmt::Arguments<'_>)) -> Result<(), &'static str> {
        bluetooth(ask, out)
    }
    #[cfg(protected_desktop)]
    fn radio(&mut self) -> Option<wolfos_model::bluetooth_page::Now> {
        use crate::usb_host::bluetooth::{ask_devices, passkey};
        let mut now = ask_devices(|devices| wolfos_model::bluetooth_page::Now::of(devices))?;
        (now.kept, now.passkey) = (crate::bond_keys::keeps(), passkey());
        Some(now)
    }
    fn stop_device(&mut self, at: DevicePlace, reset: bool) -> Result<(), &'static str> {
        let at = match at {
            DevicePlace::Pci(at) => at,
            #[cfg(protected_desktop)]
            DevicePlace::Usb(port) => return crate::usb_host::let_go(port, reset),
            #[cfg(not(protected_desktop))]
            DevicePlace::Usb(_) => return Err("no USB controller is used"),
        };
        if reset {
            return crate::device_watch::reset(at);
        }
        crate::device_watch::stop(at)?;
        crate::device_watch::let_go(at);
        Ok(())
    }
    fn sounds(&mut self, each: &mut dyn FnMut(&SoundInfo)) -> bool {
        use audio_service::Direction;
        let mut services = self.services.borrow_mut();
        let (service, mixer) = services.parts();
        service.each_stream(&mixer, |pid, direction, stats| {
            let own = service.volume(pid);
            each(&SoundInfo {
                pid, recording: direction == Direction::Input, queued: stats.queued, xruns: stats.xruns,
                volume: own.volume(), muted: own.muted(),
            });
        });
        mixer.available(Direction::Output) || mixer.available(Direction::Input)
    }
    fn set_sound(&mut self, pid: u64, change: SoundChange) -> Result<(), &'static str> {
        let mut services = self.services.borrow_mut();
        let mut own = services.service.volume(pid);
        match change {
            SoundChange::Volume(volume) => own.set_volume(volume),
            SoundChange::Mute(muted) => own.set_muted(muted),
        }
        services.service.set_volume(pid, own).map_err(|_| "no such live process")?;
        serial::write_fmt(format_args!("WOLFOS_AUDIO_VOLUME pid={pid} volume={} muted={}\n", own.volume(), u8::from(own.muted())));
        Ok(())
    }

    fn package(
        &mut self,
        op: crate::desktop_shell::PackageOp,
        volume: &mut dyn Volume,
        out: &mut dyn FnMut(&[u8]),
    ) -> Result<(), &'static str> {
        use crate::desktop_shell::PackageOp;
        use crate::wolfpkg::{self, Command};
        let command = match op {
            PackageOp::List => Command::List,
            PackageOp::Info(path) => Command::Info(path),
            PackageOp::Install { path, unverified } => Command::Install { path, unverified },
            PackageOp::Remove(name) => Command::Remove(name),
            PackageOp::Publishers => Command::Publishers,
            PackageOp::Trust(path) => Command::Trust(path),
            PackageOp::Distrust(name) => Command::Distrust(name),
        };
        package_command(command, volume, out).map_err(wolfpkg::Error::reason)
    }

    fn may(&mut self, pid: u64, program: &str, kind: questions::Kind) -> Option<i64> {
        use questions::Kind;
        let services = &mut *self.services.borrow_mut();
        let decided = if live(pid) {
            match kind {
                Kind::Network | Kind::Serve => services.network.decided(pid, kind == Kind::Serve),
                Kind::Microphone => services.service.decided(pid),
                Kind::Camera => cameras(|service, _| service.decided(pid)),
                Kind::Install | Kind::Remove => None,
            }
        } else {
            Some(false)
        };
        if decided == Some(false) {
            serial::write_fmt(format_args!("WOLFOS_ASK_REFUSED pid={pid} program={program} kind={kind:?}\n"));
        }
        decided.map(|may| if may { 0 } else { questions::EACCES })
    }

    fn package_told(&mut self, kind: questions::Kind, path: &str, volume: &mut dyn Volume) -> Result<questions::Package, i64> {
        use crate::wolfpkg::{self, Publisher, Publishers};
        // SAFETY: boot CPU only; nothing keeps the buffers after this returns.
        let (package, scratch) = unsafe { (&mut *(&raw mut PACKAGE_FILE), &mut *(&raw mut PACKAGE_SCRATCH)) };
        let files = &mut PackageFiles(volume);
        let told = if kind == questions::Kind::Install {
            wolfpkg::to_install(files, path, wolfpkg::TRUSTED_APP_KEYS, package, scratch)
        } else {
            wolfpkg::to_remove(files, path, scratch)
        };
        let known = Publishers::read(files).unwrap_or(Publishers::NONE);
        let told = told.map_err(package_errno)?;
        let publisher = match &told.entry.publisher {
            Publisher::Chosen(key) => known.by_key(key).map_or("?", |known| known.name()),
            Publisher::Verified => "WolfOS",
            Publisher::Unverified => "?",
        };
        let name = |text: &str| questions::Name::new(text.as_bytes()).unwrap_or(questions::Name::EMPTY);
        Ok(questions::Package {
            name: name(told.entry.name()), version: told.entry.version, was: told.was,
            publisher: name(publisher), granted: told.entry.granted, digest: told.digest,
        })
    }

    fn asked(&mut self, question: &questions::Question) {
        serial::write_fmt(format_args!(
            "WOLFOS_ASK pid={} program={} kind={:?} name={}\n",
            question.pid, question.program.as_str(), question.kind,
            question.package.as_ref().map_or("-", |package| package.name.as_str()),
        ));
    }

    fn answered(&mut self, question: &questions::Question, yes: bool, path: &str, volume: &mut dyn Volume) -> i64 {
        use questions::Kind;
        use crate::wolfpkg::Command;
        let pid = question.pid;
        let consent = |done: Result<(), &'static str>| if done.is_ok() { 0 } else { questions::EACCES };
        let value = match (question.kind, &question.package) {
            _ if !yes => questions::EACCES,
            (Kind::Network, _) => consent(self.allow_network(pid, NetConsent::Allow)),
            (Kind::Serve, _) => consent(self.allow_network(pid, NetConsent::Serve)),
            (Kind::Microphone, _) => consent(self.microphone(pid, true)),
            (Kind::Camera, _) => consent(self.camera(pid, true)),
            (kind, Some(package)) => {
                let command = if kind == Kind::Install {
                    Command::InstallTold { path, digest: package.digest }
                } else {
                    Command::RemoveTold { name: path, digest: package.digest }
                };
                package_command(command, volume, &mut |_| {}).map_or_else(package_errno, |()| 0)
            }
            (_, None) => questions::EPERM,
        };
        serial::write_fmt(format_args!("WOLFOS_ANSWER pid={pid} kind={:?} yes={} value={value}\n", question.kind, u8::from(yes)));
        value
    }
}

/// What a program is told of why nothing was installed or removed.
fn package_errno(error: crate::wolfpkg::Error) -> i64 {
    use crate::wolfpkg::Error;
    match error {
        Error::Volume(crate::wolfpkg::NO_FILE) | Error::NotInstalled => questions::ENOENT,
        Error::Unverified | Error::OtherPublisher | Error::BadSignature | Error::Changed => questions::EPERM,
        Error::NotNewer { .. } | Error::Occupied => questions::EEXIST,
        Error::Volume(_) | Error::BadRegistry | Error::BadPublishers | Error::WriteCheck => questions::EIO,
        Error::Full => questions::ENOSPC,
        _ => questions::EINVAL,
    }
}

/// Run a command of WolfPkg on `volume` and log what it changed.
fn package_command(command: crate::wolfpkg::Command<'_>, volume: &mut dyn Volume, out: &mut dyn FnMut(&[u8])) -> Result<(), crate::wolfpkg::Error> {
    use crate::wolfpkg::{self, Publisher};
    // SAFETY: boot CPU only; nothing keeps the buffers after this returns.
    let (package, scratch) = unsafe { (&mut *(&raw mut PACKAGE_FILE), &mut *(&raw mut PACKAGE_SCRATCH)) };
    let done = wolfpkg::run(command, &mut PackageFiles(volume), wolfpkg::TRUSTED_APP_KEYS, package, scratch, out)
        .inspect_err(|error| serial::write_fmt(format_args!("WOLFOS_PKG_REFUSED reason={}\n", error.code())))?;
    if let Some(done) = done {
        let mut version = [0u8; wolfpkg::VERSION_BYTES];
        serial::write_fmt(format_args!(
            "WOLFOS_PKG op={} name={} version={} publisher={} granted={:#x} previous={:#x}\n",
            if done.installed { "install" } else { "remove" },
            done.entry.name(),
            wolfpkg::version_text(done.entry.version, &mut version),
            match done.entry.publisher {
                Publisher::Verified => "verified",
                Publisher::Chosen(_) => "chosen",
                Publisher::Unverified => "unverified",
            },
            done.entry.granted,
            done.previous.unwrap_or(0),
        ));
    }
    Ok(())
}

/// Whether a program loaded from the volume is confined, and what it can be
/// allowed. It must read only its own
/// folder (ADR-0417): it is the image of an installed package that was
/// granted no file read, wherever it was copied to. A damaged registry
/// confines too. The program at `apps/NAME.elf` of an installed package
/// NAME must still be that package's image, or it does not start.
fn package_confinement(name: &str, path: &str, image: &[u8], volume: &mut dyn Volume) -> Result<(bool, u32), &'static str> {
    use crate::wolfpkg;
    // SAFETY: boot CPU only; nothing keeps the buffer after this returns.
    let scratch = unsafe { &mut *(&raw mut PACKAGE_SCRATCH) };
    let Ok(registry) = wolfpkg::in_force(&mut PackageFiles(volume), scratch) else {
        return Ok((true, 0));
    };
    let digest = wolfpkg::sha256(image);
    let confine = wolfpkg::confinement(&registry, name, path, &digest)
        .map_err(|_| "the installed program was changed; install its package again")?;
    // What the person decided for a built-in program's name is not for a
    // package that took it.
    let may = if user_app::image(name).is_some() { 0 } else { wolfpkg::vouched(&registry, name, path, &digest) };
    Ok((confine, may))
}

const PACKAGE_FILE_BYTES: usize = crate::wolfpkg::MAX_PACKAGE + 1;
const PACKAGE_SCRATCH_BYTES: usize = crate::wolfpkg::MAX_PAYLOAD + 1;
static mut PACKAGE_FILE: [u8; PACKAGE_FILE_BYTES] = [0; PACKAGE_FILE_BYTES];
static mut PACKAGE_SCRATCH: [u8; PACKAGE_SCRATCH_BYTES] = [0; PACKAGE_SCRATCH_BYTES];

/// The shell's volume as WolfPkg sees it.
struct PackageFiles<'a>(&'a mut dyn Volume);

fn package_fail(why: &'static [u8]) -> crate::wolfpkg::Fail {
    use crate::wolfpkg::Fail;
    match why {
        b"not_found" => Fail::NotFound,
        b"buffer_too_small" | b"too_large" => Fail::TooLarge,
        _ => Fail::Other(core::str::from_utf8(why).unwrap_or("volume error")),
    }
}

impl crate::wolfpkg::Files for PackageFiles<'_> {
    fn read(&mut self, path: &str, out: &mut [u8]) -> Result<usize, crate::wolfpkg::Fail> {
        match self.0.kind(path) {
            None => Err(crate::wolfpkg::Fail::NotFound),
            Some(true) => Err(crate::wolfpkg::Fail::Other("is_a_directory")),
            Some(false) => self.0.read(path, out).map_err(package_fail),
        }
    }
    fn write(&mut self, path: &str, data: &[u8]) -> Result<(), crate::wolfpkg::Fail> {
        self.0.write(path, data).map_err(package_fail)
    }
    fn remove(&mut self, path: &str) -> Result<(), crate::wolfpkg::Fail> {
        self.0.remove(path).map_err(package_fail)
    }
    fn rename(&mut self, from: &str, to: &str) -> Result<(), crate::wolfpkg::Fail> {
        self.0.rename(from, to).map_err(package_fail)
    }
    fn kind(&mut self, path: &str) -> Option<bool> {
        self.0.kind(path)
    }
    fn make_folder(&mut self, path: &str) -> Result<(), crate::wolfpkg::Fail> {
        self.0.make_folder(path).map_err(package_fail)
    }
    fn files(&mut self, path: &str, each: &mut dyn FnMut(&str)) -> Result<(), crate::wolfpkg::Fail> {
        self.0.list(path, &mut |name, folder, _| if !folder { each(name) }).map_err(package_fail)
    }
}

/// What a screen says it can do, if it says anything.
#[inline(never)]
fn log_features(screen: usize, can: &wolfos_model::display_features::Features) {
    let Some(refresh) = can.refresh else { return };
    let (least, most) = can.range.unwrap_or((0, 0));
    serial::write_fmt(format_args!(
        "WOLFOS_DESKTOP_SCREEN_CAN screen={} millihertz={refresh} range={least}-{most} vrr={} hdr={} used=0\n",
        screen + 1, can.vrr.map_or("none", |(kind, ..)| kind.name()), u8::from(can.hdr.is_some()),
    ));
}

/// `gpu` on the serial line, for the QEMU acceptance step.
#[inline(never)]
fn log_gpu() {
    let (changes, micros) = crate::desktop_output::painted();
    serial::write_fmt(format_args!("WOLFOS_DESKTOP_PAINTED changes={changes} us={micros}\n"));
    for screen in 0..SCREENS {
        log_features(screen, &crate::desktop_screens::report(screen).screen);
        let Report { fills, copies, pixels, resets, shown, untimed, moved, engine: true, .. } = crate::desktop_screens::report(screen) else { continue };
        serial::write_fmt(format_args!(
            "WOLFOS_GPU_COUNTS screen={} fills={fills} copies={copies} pixels={pixels} resets={resets} shown={shown} untimed={untimed} moved={moved}\n", screen + 1,
        ));
    }
}

/// The processor report on serial, after the shell's `smp` (ADR-0366).
/// What each process used so far, at this tick (ADR-0567).
fn log_processes() {
    let now = user_app::ticks();
    user_app::each(|p| serial::write_fmt(format_args!(
        "WOLFOS_APP_USE pid={} name={} now={now} ticks={} syscalls={} frames={}\n",
        p.pid, p.name.as_str(), p.ticks, p.syscalls, p.frames,
    )));
}

fn log_smp() {
    let report = user_app::smp_report();
    serial::write_fmt(format_args!(
        "WOLFOS_SMP_REPORT moves={} recalls={} rounds={} acks={} tlb={} warm={} cold={} fpu={}\n",
        report.moves, report.recalls, report.rounds, report.acks, report.tlb, report.warm, report.cold, report.fpu,
    ));
    for (cpu, core) in report.cores.iter().enumerate().filter(|(_, c)| c.state != CoreState::Absent) {
        serial::write_fmt(format_args!(
            "WOLFOS_SMP_CORE cpu={cpu} state={} queue={} busy={} waiting={}\n",
            core.state.name(), core.runnable, core.busy, core.waiting,
        ));
    }
}

static mut GENERATOR: Option<crate::entropy::Generator> = None;

/// Seed the generator anew when the next one asks: what this one would give
/// was on a disk.
#[cfg(protected_desktop)]
fn forget_random() {
    // SAFETY: boot CPU only, between two calls.
    unsafe { *(&raw mut GENERATOR) = None };
}

/// Programs' random numbers (ADR-0462): the generator is seeded from the
/// processor when one first asks. Without a source the answer is no.
#[inline(never)]
pub(crate) fn random(bytes: &mut [u8]) -> bool {
    // SAFETY: boot CPU only; the desktop alone serves calls.
    let generator = unsafe { &mut *(&raw mut GENERATOR) };
    if generator.is_none() {
        match crate::entropy_seed::seed() {
            Ok(seeded) => *generator = Some(seeded),
            Err(why) => {
                crate::serial::write_fmt(format_args!("WOLFOS_RANDOM_UNAVAILABLE reason={why}\n"));
                return false;
            }
        }
    }
    generator.as_mut().is_some_and(|generator| generator.fill(bytes).is_ok())
}

/// Sound goes on while a disk is slow (ADR-0467).
#[cfg(desktop_device)]
mod sounding {
    use super::*;
    use core::ptr::NonNull;

    /// How long a disk, or a picture, has the processor before sound is looked after again,
    /// in ticks: well within what the device's ring and a program's queue hold.
    const EVERY: u64 = 2;

    /// The session's services while it runs, and when they were last served.
    static mut SESSION: Option<NonNull<RefCell<Services<'static>>>> = None;
    static mut SERVED: u64 = 0;

    /// While this lives `keep` may serve the session it was made of.
    pub(super) struct Kept<'a>(core::marker::PhantomData<&'a ()>);

    impl<'a> Kept<'a> {
        pub(super) fn new(services: &'a RefCell<Services<'_>>) -> Self {
            // SAFETY: only the lifetime changes; `drop` takes the pointer back
            // before the borrow ends. Boot CPU only.
            unsafe { SESSION = Some(NonNull::from(services).cast()) };
            Self(core::marker::PhantomData)
        }
    }

    impl Drop for Kept<'_> {
        fn drop(&mut self) {
            // SAFETY: boot CPU only.
            unsafe { SESSION = None };
        }
    }

    /// A disk's driver calls this as often as it likes while it waits, and
    /// whoever paints the screens after each part of them. The
    /// network's packets are taken and answered (ADR-0472). If a sound is open, programs get a tick of every three, and only their
    /// audio calls are answered: any other might need the disk that is busy,
    /// or the desk, which is waiting for it.
    pub(crate) fn keep() {
        let now = user_app::ticks();
        // SAFETY: boot CPU only; `Kept` lives while the pointer is set.
        let (served, session) = unsafe { (&mut *(&raw mut SERVED), SESSION) };
        let Some(session) = session else { return };
        // Without interrupts someone holds the process table.
        if now < *served + EVERY || !x86_64::instructions::interrupts::are_enabled() {
            return;
        }
        // SAFETY: as above.
        let session = unsafe { session.as_ref() };
        if let Ok(mut services) = session.try_borrow_mut() {
            services.link.poll();
            // Unless the desk is telling it something just now.
            if services.speaker.try_borrow_mut().is_ok() {
                services.parts().1.pump();
                services.speak();
            }
        }
        serve(session, now);
        *served = user_app::ticks();
    }

    #[inline(never)]
    fn serve(services: &RefCell<Services<'_>>, now: u64) {
        let sounding = |services: &RefCell<Services<'_>>| services.try_borrow().is_ok_and(|s| s.queues.sounding());
        while user_app::ticks() == now && sounding(services) {
            user_app::step();
            user_app::run_aps();
            x86_64::instructions::interrupts::enable();
            let Ok(mut services) = services.try_borrow_mut() else { return };
            let volume = services.volume;
            let (service, mut mixer) = services.parts();
            mixer.pump();
            for request in user_app::requests().into_iter().flatten() {
                if audio_service::is_audio_call(request.number) {
                    let value = user_app::user_memory(request.pid, |memory| {
                        service.call(request.pid, request.number, request.args, volume, &mut mixer, memory)
                    });
                    let _ = user_app::answer(request.pid, value);
                }
            }
        }
    }
}
#[cfg(desktop_device)]
pub(crate) use sounding::keep as keep_sounding;

/// The tab of WolfTerminal `pid` runs in, if any: it is the program that one
/// waits for, or one that started.
fn tab_of(desk: &Desk<'_>, pid: u64) -> Option<usize> {
    // SAFETY: boot CPU only; nothing changes them meanwhile.
    let children = unsafe { &*(&raw const CHILDREN) };
    desk.tab_of(&|root| children.descends(pid, root))
}

fn show_output(desk: &mut Desk<'_>, pid: u64, bytes: &[u8], dropped: bool) -> Result<(), desk::DeskError> {
    if let Some(tab) = tab_of(desk, pid) {
        return desk.in_tab(tab, |desk| {
            desk.console_output(bytes)?;
            if dropped { desk.process_output(b"", true) } else { Ok(()) }
        });
    }
    desk.process_output(bytes, dropped)
}

/// Serve a call for WolfTerminal's keys or its screen (ADR-0551); true once
/// answered.
#[inline(never)]
fn console_call(desk: &mut Desk<'_>, request: &user_app::Request, now: u64) -> bool {
    let (pid, args) = (request.pid, request.args);
    let mut answer = console_input::Answer::Now(console_input::EFAULT);
    if request.number == console_input::SYS_TERM_WRITE {
        let mut bytes = [0u8; console_input::MOST];
        let value = match args {
            [at, length, 0] if length <= bytes.len() as u64 => {
                let bytes = &mut bytes[..length as usize];
                // Nothing to show only asks where the cursor is.
                if length == 0 || user_app::user_memory(pid, |memory| u64::from(memory.read(at, bytes))) == 1 {
                    let mut done = Ok(());
                    user_app::drain_output(pid, |before, dropped| done = show_output(desk, pid, before, dropped));
                    if let Err(error) = done.and_then(|()| bytes.chunks(256).try_for_each(|part| show_output(desk, pid, part, false))) {
                        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=terminal reason={error}\n"));
                    }
                    if let Some(tab) = tab_of(desk, pid) {
                        let (row, column) = desk.in_tab(tab, |desk| desk.terminal().cursor());
                        column as u64 | (row as u64) << 16
                    } else {
                        0
                    }
                } else {
                    console_input::EFAULT
                }
            }
            _ => console_input::EINVAL,
        };
        answer = console_input::Answer::Now(value);
    } else {
        let tab = tab_of(desk, pid);
        user_app::user_memory(pid, |memory| {
            let mut call = |desk: &mut Desk<'_>| desk.console_call(tab.is_some(), request.number, args, (request.since, now), memory);
            answer = match tab {
                Some(tab) => desk.in_tab(tab, call),
                None => call(desk),
            };
            0
        });
    }
    let console_input::Answer::Now(value) = answer else { return false };
    let _ = user_app::answer(pid, value);
    true
}

/// Show what processes wrote and how ended ones ended, and log the ends.
/// True if anything changed on the desk.
#[inline(never)]
fn pump(desk: &mut Desk<'_>, services: &RefCell<Services<'_>>) -> bool {
    let mut changed = false;
    services.borrow_mut().poll();
    // Calls programs made for the desktop (ADR-0343), answered before
    // their next slice. A window call waiting for an event (ADR-0349)
    // stays unanswered until one comes or its timeout passes.
    let now = user_app::ticks();
    for request in user_app::requests().into_iter().flatten() {
        if process_calls::is_process_call(request.number) {
            changed |= process_call(desk, services, &request, now) && request.number == process_calls::SYS_SPAWN;
            continue;
        }
        // SAFETY: boot CPU only; the buffer is used only while one call
        // or one `run FILE.elf` is served, never both at once.
        let scratch = unsafe { &mut *(&raw mut ELF_FILE) };
        // Heap and shared-memory calls (ADR-0350, ADR-0357) are the kernel's alone.
        if user_heap::is_memory_call(request.number) || shared_memory::is_shared_call(request.number) {
            if let Some(value) = user_app::memory_call(request.pid, request.number, request.args) {
                let _ = user_app::answer(request.pid, value);
            }
            continue;
        }
        // Message ports (ADR-0351): a receive with a timeout may wait.
        if ipc_ports::is_port_call(request.number) {
            // SAFETY: boot CPU only; the desktop alone serves calls.
            let ports = unsafe { &mut *(&raw mut PORTS) };
            let mut answer = ipc_ports::Answer::Now(app_files::EFAULT);
            user_app::user_memory(request.pid, |memory| {
                answer = ipc_ports::call(ports, request.pid, request.number, request.args, (request.since, now), memory);
                0
            });
            if let ipc_ports::Answer::Now(value) = answer {
                let _ = user_app::answer(request.pid, value);
            }
            continue;
        }
        if audio_service::is_audio_call(request.number) {
            // The user memory adapter walks the suspended requester's
            // actual page tables.
            let mut services = services.borrow_mut();
            let (service, mut mixer) = services.parts();
            let value = user_app::user_memory(request.pid, |memory| {
                service.call(request.pid, request.number, request.args, desk.audio_controls(), &mut mixer, memory)
            });
            let _ = user_app::answer(request.pid, value);
            continue;
        }
        if net_service::is_net_call(request.number) {
            let services = &mut *services.borrow_mut();
            let value = user_app::user_memory(request.pid, |memory| {
                services.network.call(request.pid, request.number, request.args, services.link, memory)
            });
            let _ = user_app::answer(request.pid, value);
            continue;
        }
        if camera_service::is_camera_call(request.number) {
            // A picture is large: interrupts stay on between its pieces.
            let mut memory = user_app::WaitingMemory(request.pid);
            let memory: &mut dyn app_files::UserMemory = &mut memory;
            let value = cameras(|service, camera| service.call(request.pid, request.number, request.args, camera, memory));
            let _ = user_app::answer(request.pid, value);
            continue;
        }
        if request.number == questions::SYS_ASK {
            // The name is read once, before anything is asked about it.
            let mut name = [0u8; questions::NAME_BYTES];
            let [kind, at, len] = request.args;
            let value = match questions::Kind::of(kind) {
                Some(kind) if len <= name.len() as u64 && (len > 0) == kind.named() => {
                    let name = &mut name[..len as usize];
                    let read = user_app::user_memory(request.pid, |memory| {
                        if name.is_empty() || memory.read(at, name) { 0 } else { app_files::EFAULT }
                    });
                    if read != 0 {
                        questions::EFAULT
                    } else {
                        desk.ask_person(request.pid, request.name.as_str(), kind, name).unwrap_or_else(|error| {
                            serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=ask reason={error}\n"));
                            questions::EIO
                        })
                    }
                }
                _ => questions::EINVAL,
            };
            changed = true;
            let _ = user_app::answer(request.pid, value as u64);
            continue;
        }
        if console_input::is_term_call(request.number) {
            changed |= console_call(desk, &request, now) && request.number == console_input::SYS_TERM_WRITE;
            continue;
        }
        if request.number == random_service::SYS_RANDOM {
            let value = user_app::user_memory(request.pid, |memory| random_service::call(request.args, random, memory));
            let _ = user_app::answer(request.pid, value);
            continue;
        }
        if request.number == font_service::SYS_FONTS {
            // Much at once: interrupts stay on between its pieces.
            let mut memory = user_app::WaitingMemory(request.pid);
            let memory: &mut dyn app_files::UserMemory = &mut memory;
            let value = font_service::call(request.args, crate::start_medium::fonts(), memory);
            let _ = user_app::answer(request.pid, value);
            continue;
        }
        if request.number == part_service::SYS_PART {
            let mut memory = user_app::WaitingMemory(request.pid);
            let memory: &mut dyn app_files::UserMemory = &mut memory;
            let value = part_service::call(request.args, &user_app::PARTS, memory);
            let _ = user_app::answer(request.pid, value);
            continue;
        }
        if request.number == rest::SYS_REST {
            let news = |desk: &mut Desk<'_>, may| desk.news(request.pid, may);
            let [windows, keys] = match tab_of(desk, request.pid) {
                Some(tab) => desk.in_tab(tab, |desk| news(desk, true)),
                None => news(desk, false),
            };
            let services = services.borrow();
            // SAFETY: boot CPU only; the desktop alone serves calls.
            let (ports, children) = unsafe { ((*(&raw const PORTS)).news(request.pid), (*(&raw const CHILDREN)).news(request.pid)) };
            let number = rest::number([windows, keys, ports, children, services.network.news(request.pid, services.link)]);
            if let Some(value) = rest::call(request.args, (request.since, now), number) {
                let _ = user_app::answer(request.pid, value);
            }
            continue;
        }
        if win_calls::is_window_call(request.number) {
            let mut answer = win_calls::Answer::Now(app_files::EFAULT);
            user_app::user_memory(request.pid, |memory| {
                let ticks = (request.since, now);
                answer = win_calls::call(request.pid, request.number, request.args, ticks, memory, &mut DeskWindows(desk), scratch);
                0
            });
            if let win_calls::Answer::Now(value) = answer {
                changed |= !matches!(request.number, win_calls::SYS_WIN_EVENT | win_calls::SYS_CLIP_SET | win_calls::SYS_CLIP_GET);
                let _ = user_app::answer(request.pid, value);
            }
            continue;
        }
        if request.number == app_files::SYS_SYNC {
            // SAFETY: boot CPU only; the desktop alone serves calls.
            let syncs = unsafe { &mut *(&raw mut SYNCS) };
            if let Some(value) = syncs.call(request.pid, request.args, (request.since, now), desk.progress()) {
                let _ = user_app::answer(request.pid, value);
            }
            continue;
        }
        // SAFETY: as above, the boot CPU alone serves calls.
        let files = unsafe { open_files() };
        let mounted = !desk.primary_entry_exists("system");
        let boot = boot_files();
        let mut primary = DeskFiles(desk);
        let mut store = app_files::mount::MountedStore::new(&mut primary, &boot, mounted);
        let mut memory = user_app::WaitingMemory(request.pid);
        if !files.ready(request.pid, request.folder.as_str(), request.number, request.args, &mut memory, &mut store) {
            continue;
        }
        let value = files.call(
            request.pid, request.folder.as_str(), request.number, request.args, &mut memory, &mut store, scratch,
        );
        if let Some(saved) = files.take_saved() {
            let (pid, path) = (saved.pid, saved.path());
            let did = match saved.did {
                app_files::Did::Saved => "",
                app_files::Did::Removed => "removed",
                app_files::Did::Renamed => "renamed",
                app_files::Did::MadeFolder => "made_folder",
            };
            if did.is_empty() {
                serial::write_fmt(format_args!("WOLFOS_APP_SAVED pid={pid} path={path} bytes={}\n", saved.bytes));
            } else {
                serial::write_fmt(format_args!("WOLFOS_APP_CHANGED pid={pid} did={did} path={path}\n"));
            }
            if let Err(error) = desk.files_changed() {
                serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=app_save reason={error}\n"));
            }
        }
        let _ = user_app::answer(request.pid, value);
    }
    user_app::drain(|event| {
        changed = true;
        let result = match event {
            user_app::Drained::Output(pid, bytes, dropped) => show_output(desk, pid, bytes, dropped),
            user_app::Drained::Ended(p) => {
                // SAFETY: the boot CPU alone serves calls; what the process left
                // open is closed before its exit is reported.
                let files = unsafe { open_files() };
                let closed = files.close_all(p.pid);
                files.let_go(&mut DeskFiles(desk));
                // Before its exit is reported.
                services.borrow_mut().retire(p.pid);
                if closed > 0 {
                    serial::write_fmt(format_args!("WOLFOS_APP_FILES_CLOSED pid={} files={closed}\n", p.pid));
                }
                // So do its ports, with what waited on them.
                // SAFETY: as above.
                let ports = unsafe { (*(&raw mut PORTS)).ended(p.pid) };
                if ports > 0 {
                    serial::write_fmt(format_args!("WOLFOS_APP_PORTS_CLOSED pid={} ports={ports}\n", p.pid));
                }
                // Its windows go too, before its exit is reported.
                match desk.programs_ended(p.pid) {
                    Ok(0) => {}
                    Ok(windows) => serial::write_fmt(format_args!("WOLFOS_APP_WINDOWS_CLOSED pid={} windows={windows}\n", p.pid)),
                    Err(error) => serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=app_windows reason={error}\n")),
                }
                if let user_app::State::Ended(user_app::Exit::Fault { vector, error, rip }) = p.state {
                    serial::write_fmt(format_args!(
                        "WOLFOS_APP_FAULT name={} pid={} vector={vector} error={error:#x} rip={rip:#x} cpl=3\n",
                        p.name.as_str(), p.pid,
                    ));
                }
                if p.heap_freed > 0 {
                    serial::write_fmt(format_args!("WOLFOS_APP_HEAP_FREED pid={} frames={}\n", p.pid, p.heap_freed));
                }
                if p.shared_freed > 0 {
                    serial::write_fmt(format_args!("WOLFOS_APP_SHARED_FREED pid={} frames={}\n", p.pid, p.shared_freed));
                }
                let exit = match p.state {
                    user_app::State::Ended(user_app::Exit::Status(status)) => status as i64,
                    user_app::State::Ended(user_app::Exit::Killed) => -9,
                    // Its CPU stopped answering (ADR-0367).
                    user_app::State::Ended(user_app::Exit::CpuLost) => -2,
                    _ => -1,
                };
                // Where it ran (ADR-0360, ADR-0361): its last processor,
                // every one that held its root, its slices and its moves,
                // and, if it ran on more than one, the TLB round each
                // acknowledged before its frames went back.
                serial::write_fmt(format_args!(
                    "WOLFOS_APP_CPU name={} pid={} cpu={} ran={:#x} slices={} migrations={}\n",
                    p.name.as_str(), p.pid, p.cpu, p.ran, p.slices, p.migrations,
                ));
                if p.flushed != 0 {
                    serial::write_fmt(format_args!(
                        "WOLFOS_APP_SHOOTDOWN pid={} targets={:#x} acked={:#x}\n",
                        p.pid, p.ran, p.flushed,
                    ));
                }
                serial::write_fmt(format_args!(
                    "WOLFOS_APP_EXIT name={} pid={} exit={exit} cpl3=1 own_cr3=1 preemptive=1 syscalls={} ticks={} frames_freed={} pmm_no_leak={}\n",
                    p.name.as_str(), p.pid, p.syscalls, p.ticks, p.freed, u8::from(p.freed == p.leased),
                ));
                // Its parent can wait for that now (ADR-0439).
                // SAFETY: as above.
                let heard = unsafe { (*(&raw mut CHILDREN)).ended(p.pid, exit as i32) };
                // SAFETY: as above.
                unsafe { (*(&raw mut SYNCS)).ended(p.pid) };
                desk.process_ended(&info(p), heard)
            }
        };
        if let Err(error) = result {
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=process reason={error}\n"));
        }
    });
    changed
}

/// The programs' pixels and the RAM disk: all zero at boot, so they take
/// no room in the kernel image (they are .bss). The desktop's own windows
/// have no pixels (ADR-0445); their texts are statics of their own below.
struct Buffers {
    /// WolfFiles' RAM disk, holding a WolfFS volume (ADR-0335).
    ram_disk: [u8; wolf_files::RAM_BYTES],
    program_images: [u32; desk::IMAGE_POOL],
}

/// The image pool's ledger, apart from `BUFFERS`: it is not zero, and one
/// such field would put every buffer into the kernel image.
static mut IMAGE_MEMORY: desk::ImageMemory = desk::ImageMemory::new(desk::IMAGE_POOL as u32, desk::IMAGE_ALIGN);
/// The programs' windows' records.
static mut PROGRAM_WINDOWS: app_windows::AppWindows = app_windows::AppWindows::new();
/// The input method, its window, and where its sentences are worked out.
static mut INPUT_METHOD: desk::Input = desk::Input::new();
static mut INPUT_READER: Reader = Reader::new();
static mut HELPER: desk::Helper = desk::Helper::new();
static mut CONSOLE: console_input::Console = console_input::Console::new();
static mut SPEAKER: RefCell<Speaker> = RefCell::new(Speaker::new());

/// The windows with grids, built and opened in place: WolfTerminal's
/// (ADR-0333), WolfSettings', WolfFiles' and WolfEditor's (ADR-0336).
static mut TERMINAL_WINDOW: MaybeUninit<desk::Term> = MaybeUninit::uninit();
/// The lines that left WolfTerminal's grid (ADR-0550).
static mut TERMINAL_PAST: crate::terminal::Past = crate::terminal::Past::NONE;
static mut SETTINGS_WINDOW: MaybeUninit<desk::SettingsWindow> = MaybeUninit::uninit();
static mut FILES_WINDOW: MaybeUninit<desk::FilesWindow> = MaybeUninit::uninit();
static mut EDITOR_WINDOW: MaybeUninit<desk::EditorWindow> = MaybeUninit::uninit();
static mut WOLF_EDITOR: Editor = Editor::new();

/// WolfFiles, built and started in place on the RAM disk once the desktop
/// opens.
static mut WOLF_FILES: MaybeUninit<Files<'static>> = MaybeUninit::uninit();

fn archive_error(error: app_files::Fail) -> wolf_files::Error {
    use app_files::Fail;
    use wolf_files::Error;
    match error {
        Fail::Permission => Error::ReadOnly,
        Fail::NotFound => Error::NotFound,
        Fail::Folder => Error::IsADirectory,
        Fail::TooLarge => Error::BufferTooSmall,
        Fail::Io => Error::Io,
        Fail::Full => Error::NoSpace,
        Fail::Exists => Error::AlreadyExists,
        Fail::NotEmpty => Error::NotEmpty,
        Fail::BadPlace => Error::IntoItself,
    }
}

/// The read-only boot files: the built-in programs and the packages that
/// come with the system (ADR-0412, ADR-0417).
pub(crate) fn boot_files() -> app_files::mount::BootFiles {
    app_files::mount::BootFiles::new(&user_app::PROGRAMS, user_app::image).with_packages(crate::wolfpkg::BUILT)
}

fn archive_read(path: &str) -> Result<&'static [u8], wolf_files::Error> {
    boot_files()
        .bytes(path).map_err(archive_error)
}

fn archive_list(path: &str, each: &mut dyn FnMut(&str, bool, u64)) -> Result<(), wolf_files::Error> {
    boot_files()
        .list(path, each).map_err(archive_error)
}

/// Format, seed and mount WolfFiles' volume. Out of line: WolfFS's
/// transactions take KiB of stack that must not stay under the session
/// for good.
#[inline(never)]
fn start_files(ram: &'static mut [u8]) -> &'static mut Files<'static> {
    // SAFETY: boot CPU only, called once from `run`; nothing else refers
    // to WOLF_FILES.
    let files = Files::closed_at(unsafe { &mut *(&raw mut WOLF_FILES) });
    files.start_in_place(ram);
    files.clock = user_app::wall;
    files.attach_archive(wolf_files::Archive::new(archive_read, archive_list));
    files
}

/// The programs' windows (ADR-0349) and the depth buffer their lists draw with
/// (ADR-0359).
struct ProgramMemory {
    windows: [&'static mut [u32]; app_windows::SLOTS],
    depth: &'static mut [u16],
}

/// The frames of `program_memory`: the first one's address, how many, and the
/// pixels of a window in them.
static mut PROGRAM_FRAMES: (u64, usize, usize) = (0, 0, 0);

/// Give them back once the desktop has ended.
fn free_program_memory() {
    // SAFETY: boot CPU only; the desktop that had them has returned, and the
    // programs drew into them through it alone.
    let (at, count, _) = unsafe { core::mem::replace(&mut *(&raw mut PROGRAM_FRAMES), (0, 0, 0)) };
    let freed = (0..count as u64).filter(|n| crate::pmm::free_frame(at + n * 4096).is_ok()).count();
    if freed != count {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=memory freed={freed} of={count}\n"));
    }
}

/// Memory for the programs' windows, kept while the desktop runs: a 64th of
/// what is free for each, from what the largest window needs at 100 percent
/// to what it needs at 400 (ADR-0457). False if there is not even the least.
fn program_memory(hhdm: u64) -> bool {
    const PAGE: usize = 4096;
    let free = crate::pmm::statistics().free_frames() / 64 * PAGE / 4;
    // At most the largest window at 400 percent.
    let mut pixels = (free / desk::PROGRAM_PIXELS).clamp(1, 16) * desk::PROGRAM_PIXELS;
    loop {
        let frames = program_bytes(pixels).div_ceil(PAGE);
        if let Some(at) = crate::pmm::allocate_run(frames) {
            // SAFETY: boot CPU only.
            unsafe { PROGRAM_FRAMES = (at, frames, pixels) };
            return hhdm.checked_add(at).is_some();
        }
        if pixels == desk::PROGRAM_PIXELS {
            return false;
        }
        pixels = (pixels / 2).max(desk::PROGRAM_PIXELS);
    }
}

/// Four bytes a pixel for each window, two for the depths.
const fn program_bytes(pixels: usize) -> usize {
    pixels * (4 * app_windows::SLOTS + 2)
}

/// That memory for one desktop, with nothing in it.
///
/// # Safety
///
/// `program_memory` got it, and nothing of a desktop before is in use.
unsafe fn program_windows(hhdm: u64) -> ProgramMemory {
    // SAFETY: boot CPU only.
    let (at, _, pixels) = unsafe { PROGRAM_FRAMES };
    let (at, bytes) = ((hhdm + at) as *mut u32, program_bytes(pixels));
    // SAFETY: these frames are the desktop's alone until it has ended, as the
    // caller says; the HHDM maps all of RAM, and what is written first is zeros.
    let all = unsafe {
        core::ptr::write_bytes(at.cast::<u8>(), 0, bytes);
        core::slice::from_raw_parts_mut(at, bytes / 4)
    };
    let (windows, depth) = all.split_at_mut(pixels * app_windows::SLOTS);
    let mut windows = windows.chunks_exact_mut(pixels);
    let windows = core::array::from_fn(|_| windows.next().unwrap_or_default());
    // SAFETY: two depths in each word, all of them zero.
    let depth = unsafe { core::slice::from_raw_parts_mut(depth.as_mut_ptr().cast(), pixels) };
    ProgramMemory { windows, depth }
}

static mut BUFFERS: Buffers = Buffers {
    ram_disk: [0; wolf_files::RAM_BYTES],
    program_images: [0; desk::IMAGE_POOL],
};

/// How often the clock chip is read again: every ten minutes.
const CLOCK_TICKS: u64 = 600 * user_app::TICK_HZ as u64;

/// Read the PC's real-time clock chip, for the time of day (ADR-0433).
fn set_clock(boot: &Boot) {
    if let Some(unix) = read_clock(boot) {
        user_app::set_wall(unix);
    }
}

/// The clock chip's time, unless the firmware says there is none.
fn read_clock(boot: &Boot) -> Option<u64> {
    // FADT IA-PC boot architecture flags (ACPI 6.5, table 5.10).
    const NO_RTC: u16 = 1 << 5;
    let absent = boot.power.as_ref().and_then(|plan| plan.fadt.boot_arch).is_some_and(|flags| flags & NO_RTC != 0);
    if absent { None } else { wolfos_model::civil_time::read(rtc_register) }
}

fn rtc_register(index: u8) -> u8 {
    use x86_64::instructions::{interrupts, port::Port};
    // SAFETY: the clock chip's index and data ports, on the boot CPU with
    // no handler in between; the registers asked for only read. Bit 7 of
    // the index stays clear, which leaves NMIs on, as they are at boot.
    interrupts::without_interrupts(|| unsafe {
        Port::<u8>::new(0x70).write(index & 0x7f);
        Port::<u8>::new(0x71).read()
    })
}

/// Firmware text in a quoted log field: its own quotes and anything that is
/// not printable ASCII become `?`.
struct Quoted(&'static str);

impl core::fmt::Display for Quoted {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        use core::fmt::Write;
        for c in self.0.chars().take(64) {
            f.write_char(if c.is_ascii_graphic() && c != '"' || c == ' ' { c } else { '?' })?;
        }
        Ok(())
    }
}

/// What the desktop takes its input from, for `hw`: bit 0 a PS/2 keyboard,
/// bit 1 a USB one, bit 2 a PS/2 mouse.
static INPUT: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// How the machine started, what it runs on and why its devices are off.
fn machine() -> crate::desktop_shell::Machine {
    let input = INPUT.load(Ordering::Relaxed);
    let keyboard = if input & 1 != 0 { "ps2" } else if input & 2 != 0 { "usb" } else { "none" };
    #[cfg(protected_desktop)]
    let usb_pointer = crate::usb_host::points();
    #[cfg(not(protected_desktop))]
    let usb_pointer = false;
    let pointer = if input & 4 != 0 { "ps2" } else if usb_pointer { "usb" } else { "none" };
    let machine = crate::desktop_shell::Machine {
        firmware: if crate::start_medium::by_uefi() { "uefi" } else { "bios" },
        keyboard,
        pointer,
        // The Makefile names the commit; a build outside it says so.
        build: option_env!("WOLFOS_COMMIT").filter(|commit| !commit.is_empty()).unwrap_or("unknown"),
        disks: if cfg!(feature = "live-usb") { "live" } else { "ram_or_legacy_ide" },
        lint0: crate::ap_desktop::local_interrupts().map_or("", |(lint0, _)| match (lint0 & 1 << 16 != 0, lint0 >> 8 & 0b111) {
            (true, _) => "masked",
            (false, 0b111) => "external",
            _ => "other",
        }),
        ..Default::default()
    };
    // Only the protected desktop sets the clock up whatever the flavor.
    #[cfg(protected_desktop)]
    let machine = crate::desktop_shell::Machine {
        clock: if crate::hpet_clock::counter().is_some() { "hpet" } else { "none" },
        ..machine
    };
    #[cfg(protected_desktop)]
    if let Some((facts, status)) = crate::protected_devices::status() {
        return crate::desktop_shell::Machine {
            cpu: facts.cpu.name(),
            hypervisor: facts.hypervisor.map_or("none", |h| h.name()),
            iommu: status.kind.code(),
            iommu_detail: status.detail,
            iommu_advice: status.advice,
            ..machine
        };
    }
    machine
}

fn facts(boot: &Boot) -> Facts {
    let stats = crate::pmm::statistics();
    Facts {
        cpus: boot.cpus,
        width: boot.width,
        height: boot.height,
        pci_devices: boot.pci.devices,
        pci_displays: boot.pci.displays,
        pci_networks: boot.pci.networks,
        pci_storage: boot.pci.storage,
        total_frames: stats.total_frames,
        metadata_frames: stats.metadata_frames,
        allocated_frames: stats.allocated_frames,
        // The desktop knows these.
        setup: wolfos_model::screen_setup::Setup::PLAIN,
        sound: false,
        screens: Default::default(),
        unix: user_app::wall(),
        // And this.
        zone: 0,
        device: boot.device,
        machine: machine(),
        power_plan: boot.power.as_ref().is_some_and(|plan| plan.s5.is_some()),
        tpm: crate::tpm_desk::there(),
        #[cfg(protected_desktop)]
        no_sleep: crate::desktop_sleep::refusal(),
        #[cfg(not(protected_desktop))]
        no_sleep: Some("not_in_this_build"),
        // Told as soon as it is known.
        panel: None,
    }
}

/// Do what the user asks of Bluetooth, and say how it is (ADR-0484).
#[cfg(protected_desktop)]
#[inline(never)]
fn bluetooth(ask: BluetoothAsk, out: &mut dyn FnMut(core::fmt::Arguments<'_>)) -> Result<(), &'static str> {
    use crate::usb_host::bluetooth::{ask_devices, passkey};
    ask_devices(|devices| {
        match ask {
            BluetoothAsk::Find => {
                devices.look()?;
                out(format_args!("looking: have the keyboard or mouse pair now"));
            }
            BluetoothAsk::Pair(number) => {
                let name = devices.pair(number - 1)?;
                out(format_args!("pairing with {}", name.shown()));
            }
            BluetoothAsk::Forget(number) => {
                let name = devices.forget(number - 1)?;
                out(format_args!("{} is forgotten", name.shown()));
            }
            BluetoothAsk::List => {
                if !devices.is_ready() {
                    return Err("the adapter is not ready");
                }
                for (at, known, used) in devices.known() {
                    out(format_args!("{:2} {}, {}", at + 1, known.name.shown(), if used { "in use" } else { "not here" }));
                }
                if devices.known().next().is_none() {
                    out(format_args!("no device is paired: bluetooth find"));
                } else if !crate::bond_keys::keeps() {
                    out(format_args!("known until the restart: with a passphrase, vault set, they are kept"));
                }
                if devices.is_looking() {
                    out(format_args!("looking for devices"));
                } else if !devices.found().is_empty() {
                    out(format_args!("found, for bluetooth pair N:"));
                    let useful = |found: &wolfos_model::bluetooth::Found| found.input && found.connectable;
                    for (at, found) in devices.found().iter().enumerate().filter(|(_, found)| useful(found)) {
                        out(format_args!("{:2} {}", at + 1, found.name.shown()));
                    }
                }
            }
        }
        Ok(())
    })
    .unwrap_or(Err("there is no Bluetooth adapter"))?;
    if let (BluetoothAsk::List, Some((passkey, name))) = (ask, passkey()) {
        out(format_args!("type {passkey:06} and Enter on {}", name.shown()));
    }
    Ok(())
}

/// Tell what Bluetooth has to say.
#[cfg(protected_desktop)]
#[inline(never)]
fn hear_bluetooth(told: &mut dyn FnMut(&str)) {
    use crate::usb_host::bluetooth::{Notice, heard};
    while let Some(notice) = heard() {
        let text = match notice {
            Notice::Passkey(passkey, name) => Text::<80>::of(format_args!("Type {passkey:06} and Enter on {}", name.shown())),
            Notice::Ready(name) => Text::of(format_args!("{} is ready", name.shown())),
            Notice::Gone(name) => Text::of(format_args!("{} went away", name.shown())),
            Notice::Failed(name, why) => Text::of(format_args!("{}: {why}", name.shown())),
            Notice::Looked(0) => Text::of(format_args!("No Bluetooth keyboard or mouse was found")),
            Notice::Looked(count) => Text::of(format_args!("Bluetooth found {count}: pair them in WolfMonitor")),
        };
        told(text.as_str());
    }
}

/// See whether a device came or went, and say so in the status bar.
#[inline(never)]
fn watch_devices(watch: &mut crate::device_watch::Watch, now: u64, desk: &mut Desk<'_>) {
    use wolfos_model::device_manager::Event;
    let mut told = |text: &str| if let Err(error) = desk.notify(text.as_bytes()) {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=devices reason={error}\n"));
    };
    crate::device_watch::service_slots(now, &mut told);
    if crate::desktop_disk::ended() {
        told("The disk refuses writes: the last changes are not on it");
    }
    #[cfg(protected_desktop)]
    while let Some((entry, came)) = crate::device_watch::heard() {
        use wolfos_model::usb_ledger::State;
        let what = match (came, entry.state) {
            (true, State::InUse) => "is ready",
            (true, State::NoDriver) => "has no driver",
            (true, _) => "does not work",
            // It was said that it can be.
            (false, State::LetGo) => continue,
            (false, _) => "was unplugged",
        };
        let text = match entry.name.as_str() {
            "" => Text::<80>::of(format_args!("USB {} {what}", entry.kind)),
            name => Text::of(format_args!("{name} {what}")),
        };
        told(text.as_str());
    }
    #[cfg(protected_desktop)]
    hear_bluetooth(&mut told);
    watch.step(now, |event| {
        let (found, what) = match event {
            Event::Added(found) => (found, "was added"),
            Event::Removed(found, false) => (found, "was removed"),
            Event::Removed(found, true) => (found, "was removed while in use"),
        };
        told(Text::<80>::of(format_args!("{} {what}", found.kind())).as_str());
    });
}

/// Ask for the machine's power and temperature, if it is time (ADR-0478).
/// True once its power button was pressed.
#[inline(never)]
fn watch_power(now: u64, desk: &mut Desk<'_>) -> bool {
    crate::acpi_sensors::step(now, &mut |text| if let Err(error) = desk.notify(Text::<80>::of(text).as_str().as_bytes()) {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=power reason={error}\n"));
    })
}

/// What the machine does about power and heat by itself (ADR-0487).
static mut POLICY: power_policy::Policy = power_policy::Policy::NEW;

fn seconds() -> u32 {
    (user_app::ticks() / u64::from(user_app::TICK_HZ)) as u32
}

/// Somebody typed, or moved or pressed something. True if that only lit a
/// dark screen.
#[inline(never)]
fn used(desk: &mut Desk<'_>, shown: &mut Shown<'_>) -> bool {
    // SAFETY: boot CPU only, between two events; nothing else names it.
    let policy = unsafe { &mut *(&raw mut POLICY) };
    let dark = policy.touch(seconds());
    if policy.light() != power_policy::Light::On {
        save_power(false, desk, shown);
    }
    dark
}

/// See to the screens' light, the processors' speed, and a machine that is too
/// hot or whose battery is empty: `OFF` says if it is to be switched off.
#[inline(never)]
fn save_power(busy: bool, desk: &mut Desk<'_>, shown: &mut Shown<'_>) {
    // SAFETY: as in `used`, which is done with it.
    let policy = unsafe { &mut *(&raw mut POLICY) };
    let (profile, lid) = desk.power();
    // Once a second is enough for the rest.
    static mut STEPPED: u32 = 0;
    // SAFETY: as above.
    let last = unsafe { &mut *(&raw mut STEPPED) };
    if *last != seconds() {
        *last = seconds();
        crate::cpu_speed::step(policy.ceiling(), profile);
        crate::energy::step();
    }
    let step = policy.step(seconds(), profile, lid, &crate::acpi_sensors::readings(), busy);
    if let Some(light) = step.light {
        shown.set_light(desk, light);
        if light == power_policy::Light::Dark && let Err(error) = desk.left_alone() {
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=lock reason={error}\n"));
        }
        serial::write_fmt(format_args!("WOLFOS_POWER_LIGHT light={light:?} profile={}\n", profile.code()));
    }
    light_panel(desk, policy.light());
    if let Some(ceiling) = step.ceiling {
        serial::write_fmt(format_args!("WOLFOS_POWER_CEILING percent={ceiling} heat={}\n", policy.slowed()));
    }
    let said = match (step.warn, step.calm) {
        (Some((reason, left)), _) => {
            serial::write_fmt(format_args!("WOLFOS_POWER_WARNING reason={} seconds={left}\n", reason.code()));
            Some(Text::<80>::of(format_args!("{}: off in {left} seconds", reason.text())))
        }
        (_, true) => {
            serial::write_line("WOLFOS_POWER_CALM");
            Some(Text::of(format_args!("The machine stays on")))
        }
        _ => None,
    };
    if let Some(said) = said && let Err(error) = desk.notify(said.as_str().as_bytes()) {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=power reason={error}\n"));
    }
    #[cfg(protected_desktop)]
    if let Some(rest) = step.rest {
        ask_to_sleep(if rest == power_policy::Rest::Disk { Way::Disk } else { Way::Memory });
    }
    if let Some(reason) = step.off {
        serial::write_fmt(format_args!("WOLFOS_POWER_OFF reason={}\n", reason.code()));
        // Nothing is lost with what is not saved, if the disk can hold it.
        #[cfg(protected_desktop)]
        if reason == power_policy::Reason::Empty {
            let refused = crate::desktop_sleep::refusal().or(desk.guarded()).or_else(|| crate::hibernation::refusal(desk.volume_files()));
            if refused.is_none() {
                OFF.store(IF_AWAKE, Ordering::Relaxed);
                return ask_to_sleep(Way::Disk);
            }
        }
        OFF.store(NOW, Ordering::Relaxed);
    }
}

/// Have a laptop's own screen as bright as it is to be, and see to the keys
/// for it (ADR-0510).
#[inline(never)]
fn light_panel(desk: &mut Desk<'_>, light: power_policy::Light) {
    let (panel, key) = crate::acpi_sensors::shine(desk.bright(), light);
    let done = desk.tell_panel(panel).and_then(|()| if key == 0 { Ok(()) } else { desk.brighten(key) });
    if let Err(error) = done {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=brightness reason={error}\n"));
    }
}

/// Whether the machine is to be switched off, or is if it does not hibernate.
static OFF: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
const NOW: u8 = 1;
#[cfg(protected_desktop)]
const IF_AWAKE: u8 = 2;

/// Why the desktop can't be shown; the boot then halts as it always did.
fn unavailable(reason: &str) -> ! {
    serial::write_fmt(format_args!("WOLFOS_DESKTOP_UNAVAILABLE reason={reason}\n"));
    crate::halt_forever()
}

/// Whether the machine has a PS/2 controller: the firmware's word on the
/// 8042 when its FADT carries the flag, and something at its ports.
fn ps2_controller(boot: &Boot) -> bool {
    boot.power.as_ref().and_then(|plan| plan.fadt.i8042()) != Some(false) && ps2_mouse::present()
}

/// Whether to look for the mouse: only with a PS/2 controller, then a
/// bounded probe. Whether it has a wheel.
fn mouse(boot: &Boot) -> Result<bool, &'static str> {
    if !ps2_controller(boot) {
        return Err("no_8042");
    }
    ps2_mouse::enable()
}

/// Where the keyboard comes from: the PS/2 controller, a USB controller the
/// desktop drives, or nowhere.
fn keyboard_source(boot: &Boot) -> &'static str {
    if ps2_controller(boot) {
        return "ps2-irq1";
    }
    #[cfg(protected_desktop)]
    if crate::usb_host::serving() {
        return "usb";
    }
    "none"
}

#[cfg(protected_desktop)]
use crate::desktop_shell::BluetoothAsk;
#[cfg(protected_desktop)]
use wolfos_model::usb_input::Event as UsbEvent;

enum Input {
    Key(u8),
    Mouse(u8),
    #[cfg(protected_desktop)]
    Usb(UsbEvent),
    /// No input waiting, and a Ring 3 process can run a slice.
    Idle,
}

/// Whether a USB pointer is there.
fn usb_points() -> bool {
    #[cfg(protected_desktop)]
    return crate::usb_host::points();
    #[cfg(not(protected_desktop))]
    false
}

/// Whether the USB host has to be looked after at each tick.
fn usb_ticks() -> bool {
    #[cfg(protected_desktop)]
    return crate::usb_host::ticks();
    #[cfg(not(protected_desktop))]
    false
}

/// The next byte from either port, sleeping until an IRQ brings one: the
/// queues are checked with interrupts off, then `sti; hlt` together. Audio
/// goes on meanwhile.
/// What was painted is shown at the display's next refresh: `refresh` says
/// whether something still waits for one. By `wakes` the
/// desk has something to do of its own.
fn next(keyboard: &mut bool, pointer: &mut bool, services: &RefCell<Services<'_>>, wakes: Option<u64>, mut refresh: impl FnMut() -> bool) -> Input {
    let idle_until = (user_app::ticks() + u64::from(user_app::TICK_HZ)).min(wakes.unwrap_or(u64::MAX));
    loop {
        services.borrow_mut().poll();
        let more = crate::desktop_disk::carry_on();
        let shows = refresh();
        #[cfg(protected_desktop)]
        {
            crate::usb_host::poll();
            if let Some(event) = crate::usb_host::input() {
                return Input::Usb(event);
            }
        }
        x86_64::instructions::interrupts::disable();
        if *keyboard {
            match ps2_irq::take() {
                Ok(Some(byte)) => {
                    x86_64::instructions::interrupts::enable();
                    return Input::Key(byte);
                }
                Ok(None) => {}
                Err(()) => {
                    *keyboard = false;
                    serial::write_line("WOLFOS_DESKTOP_INPUT_LOST device=keyboard");
                }
            }
        }
        if *pointer {
            match ps2_irq::take_aux() {
                Ok(Some(byte)) => {
                    x86_64::instructions::interrupts::enable();
                    return Input::Mouse(byte);
                }
                Ok(None) => {}
                Err(()) => {
                    *pointer = false;
                    serial::write_line("WOLFOS_DESKTOP_INPUT_LOST device=mouse");
                }
            }
        }
        // Once a second even with nothing to run, for the clock shown.
        let now = user_app::ticks();
        let demand = user_app::demand();
        let at = match demand {
            Demand::Now => now,
            Demand::Tick => u64::MAX,
            Demand::At(at) => at,
        };
        if now >= at.min(idle_until) || crate::desktop_disk::wanted() {
            x86_64::instructions::interrupts::enable();
            return Input::Idle;
        }
        if more {
            x86_64::instructions::interrupts::enable();
            continue;
        }
        // The CPU sleeps until an IRQ: input, another CPU that is done, or the
        // clock, which also wakes sleeping processes. What has no interrupt of
        // its own is looked after at each tick; without any the clock's ticks
        // are slept past. With both ports stopped the desktop stays shown.
        let ticking = demand == Demand::Tick || shows || services.borrow_mut().ticks() || usb_ticks() || crate::desktop_disk::busy();
        user_app::rest(if ticking { 0 } else { at.min(idle_until) });
    }
}

/// One key pressed or let go, on whichever keyboard. Whether the desktop is
/// to end.
#[inline(never)]
fn typed(
    (usage, down): (u16, bool),
    desk: &mut Desk<'_>,
    shown: &mut Shown<'_>,
    boot: &Boot,
    packets: &ps2_mouse::Packets,
    services: &RefCell<Services<'_>>,
) -> bool {
    desk.tell_ticks(user_app::ticks());
    let done = desk.key(usage, down, || facts(boot), shown).map(Some);
    ran(done, "key", boot, packets, services, desk, shown)
}

/// The same for the keyboard on the screen.
#[inline(never)]
fn touched(
    (usage, down): (u16, bool),
    desk: &mut Desk<'_>,
    shown: &mut Shown<'_>,
    boot: &Boot,
    packets: &ps2_mouse::Packets,
    services: &RefCell<Services<'_>>,
) -> bool {
    desk.tell_ticks(user_app::ticks());
    let done = desk.board_key(usage, down, || facts(boot), shown).map(Some);
    ran(done, "key", boot, packets, services, desk, shown)
}

/// A real keyboard was used: the one on the screen may go.
fn real_key(down: bool, desk: &mut Desk<'_>) -> bool {
    if down && let Err(error) = desk.real_key() {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=keyboard reason={error}\n"));
    }
    false
}

/// What came of a pointer's movement or buttons. Whether the desktop is to
/// end.
#[inline(never)]
fn pointed(
    done: Result<Option<crate::gfx_raster::Rect>, desk::DeskError>,
    desk: &mut Desk<'_>,
    shown: &mut Shown<'_>,
    boot: &Boot,
    packets: &ps2_mouse::Packets,
    services: &RefCell<Services<'_>>,
) -> bool {
    let done = done.map(|repaint| {
        // Restart or Power off chosen in the launcher.
        let (chosen, action) = desk.take_action();
        chosen.is_some().then_some(Outcome { repaint, ran: chosen, action })
    });
    if ran(done, "pointer", boot, packets, services, desk, shown) {
        return true;
    }
    // Pressed or let go on the keyboard on the screen (ADR-0512).
    while let Some(key) = desk.take_typed() {
        if touched(key, desk, shown, boot, packets, services) {
            return true;
        }
    }
    false
}

/// The input path's counts, said before the desktop stops or tries to.
fn evidence(packets: &ps2_mouse::Packets) {
    // Read both ports' counts with no handler running in between, so an
    // IRQ that lands mid-read can't make its own count look unbalanced.
    let ((irqs, eois, dropped, lost), (aux_irqs, aux_eois, aux_dropped, aux_lost)) =
        x86_64::instructions::interrupts::without_interrupts(|| (ps2_irq::evidence(), ps2_irq::aux_evidence()));
    serial::write_fmt(format_args!(
        "WOLFOS_DESKTOP_INPUT keyboard_irqs={irqs} keyboard_eois={eois} keyboard_dropped={dropped} keyboard_lost={} mouse_irqs={aux_irqs} mouse_eois={aux_eois} mouse_dropped={aux_dropped} mouse_lost={} mouse_resync={} mouse_overflow={}\n",
        u8::from(lost),
        u8::from(aux_lost),
        packets.dropped(),
        packets.overflowed(),
    ));
}

/// Text of at most `N` bytes; what doesn't fit is an error.
struct Text<const N: usize> {
    bytes: [u8; N],
    len: usize,
}

impl<const N: usize> Text<N> {
    fn of(text: core::fmt::Arguments<'_>) -> Self {
        let mut line = Self { bytes: [0; N], len: 0 };
        let _ = core::fmt::write(&mut line, text);
        line
    }
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> core::fmt::Write for Text<N> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        self.bytes.get_mut(self.len..self.len + text.len()).ok_or(core::fmt::Error)?.copy_from_slice(text.as_bytes());
        self.len += text.len();
        Ok(())
    }
}

/// Save what `shot` asks for as it is shown, without the pointer, in
/// `pictures/` (ADR-0444, ADR-0456), and say how that went.
#[inline(never)]
fn screenshot(shot: Shot, desk: &mut Desk<'_>, shown: &mut Shown<'_>) {
    let path = |n: u32, ending: &str| Text::<40>::of(format_args!("pictures/screenshot-{n}.{ending}"));
    // One number for one picture, whatever kind the others are.
    let free = (1..1000).find(|&n| ["bmp", "png"].iter().all(|ending| desk.entry_info(path(n, ending).as_str()).is_none()));
    let path = free.map(|n| path(n, shot.ending()));
    let saved = path.as_ref().ok_or("too many pictures").and_then(|path| {
        save_screen(shot, desk, shown, path.as_str()).map(|()| path)
    });
    let line: Text<80> = match saved {
        Ok(path) => Text::of(format_args!("saved {}", path.as_str())),
        Err(why) => Text::of(format_args!("screenshot: {why}")),
    };
    if let Err(error) = desk.notify(line.as_str().as_bytes()).and_then(|()| desk.files_changed()) {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=screenshot reason={error}\n"));
    }
}

fn save_screen(shot: Shot, desk: &mut Desk<'_>, shown: &mut Shown<'_>, path: &str) -> Result<(), &'static str> {
    let part = desk.picture_of(shot.what)?;
    // SAFETY: boot CPU only, between two events: no file call and no
    // program launch uses the buffer now.
    let file = unsafe { &mut *(&raw mut ELF_FILE) };
    let (width, height, bytes) = shown.picture(desk, part, shot.bmp, file).ok_or("the picture is too large")?;
    let reason = |error| core::str::from_utf8(crate::wolf_files::error_name(error)).unwrap_or("not saved");
    if !desk.is_folder("pictures") {
        desk.make_folder("pictures").map_err(reason)?;
    }
    desk.write_file(path, &file[..bytes]).map_err(reason)?;
    serial::write_fmt(format_args!(
        "WOLFOS_DESKTOP_SCREENSHOT path={path} width={width} height={height} bytes={bytes}\n",
    ));
    Ok(())
}

/// How long the desktop runs before a kernel on trial counts as working.
const PROVEN_TICKS: u64 = 30 * user_app::TICK_HZ as u64;

/// A kernel on trial has shown the desktop, with the person's files, for long
/// enough, or they used it to end the session: WolfStart keeps it (ADR-0459).
fn prove(desk: &mut Desk<'_>) {
    if !crate::trial::on() || desk.comes_back() {
        return;
    }
    crate::trial::end();
    match desk.confirm_start() {
        Ok(true) => serial::write_line("WOLFOS_SYSTEM_PROVEN"),
        // They rolled back meanwhile.
        Ok(false) => {}
        Err(why) => serial::write_fmt(format_args!("WOLFOS_SYSTEM_NOT_PROVEN reason={why:?}\n")),
    }
}

/// Tell of the command that came of a key, or of the disk at last, and do what
/// it asks of the kernel. True to stop the machine.
#[inline(never)]
fn ran(
    done: Result<Option<Outcome>, desk::DeskError>,
    stage: &str,
    boot: &Boot,
    packets: &ps2_mouse::Packets,
    services: &RefCell<Services<'_>>,
    desk: &mut Desk<'_>,
    shown: &mut Shown<'_>,
) -> bool {
    let (ran, action) = match done {
        Ok(Some(Outcome { ran, action, .. })) => (ran, action),
        Ok(None) => return false,
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage={stage} reason={error}\n"));
            return false;
        }
    };
    user_app::set_zone(desk.zone());
    if let Some(name) = ran {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_COMMAND name={name}\n"));
        if name == "smp" {
            log_smp();
        }
        if name == "ps" {
            log_processes();
        }
        if name == "gpu" {
            log_gpu();
        }
        if name == "mem" {
            let disk = desk.files_summary().map_or(0, |(_, _, free)| free * wolf_files::BLOCK as u64 / 1024);
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_MEMORY free_frames={} volume_free_kib={disk}\n", crate::pmm::statistics().free_frames()));
        }
        if desk.leaving() && matches!(name, "halt" | "poweroff" | "reboot") {
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_STAYS until=saved\n"));
        }
    }
    if let Action::Screenshot(shot) = action {
        screenshot(shot, desk, shown);
    }
    if matches!(action, Action::SignOut) {
        desk.sign_out();
    }
    if matches!(action, Action::Halt | Action::Poweroff | Action::Reboot) {
        prove(desk);
        desk.close_files();
    }
    act(action, boot, packets, services)
}

/// Do what a command asked of the machine; true when the desktop is to end.
fn act(action: Action, boot: &Boot, packets: &ps2_mouse::Packets, services: &RefCell<Services<'_>>) -> bool {
    if matches!(action, Action::Halt | Action::Poweroff | Action::Reboot) {
        evidence(packets);
        // No engine may run on into a stopped or restarting machine.
        services.borrow_mut().stop();
        // `halt` waits for the disk once the programs have ended.
        if !matches!(action, Action::Halt) {
            crate::desktop_disk::settle();
        }
    }
    match action {
        // Devices stop, and lose their way to memory, before the machine does.
        #[cfg(protected_desktop)]
        Action::Poweroff | Action::Reboot if boot.power.is_some() && crate::protected_devices::attached() => {
            // SAFETY: boot CPU only; `leave` reads it after the desktop.
            unsafe { LEAVING = boot.power.map(|plan| (action, plan)) };
            return true;
        }
        // The desk handles these itself.
        Action::None | Action::Layout(_) | Action::Scale(_) | Action::Resolution(..) | Action::Setup(_) | Action::Zone(_) | Action::Network | Action::Edit | Action::Open(_) | Action::Show(_) | Action::Wait | Action::Tree | Action::Screenshot(_) | Action::Lock | Action::Ask(_) | Action::Seal(_) | Action::SignOut => {}
        Action::Halt => {
            return true;
        }
        Action::Sleep => {
            #[cfg(protected_desktop)]
            ask_to_sleep(Way::Memory);
        }
        Action::Hibernate => {
            #[cfg(protected_desktop)]
            ask_to_sleep(Way::Disk);
        }
        Action::Poweroff | Action::Reboot => stop_machine(action, boot.power.as_ref()),
    }
    false
}

/// What the user wants of the machine once its devices are let go.
#[cfg(protected_desktop)]
static mut LEAVING: Option<(Action, acpi_walk::PowerPlan)> = None;

/// Power off or restart, if the desktop ended for that.
#[cfg(protected_desktop)]
pub fn leave() {
    // SAFETY: boot CPU only; the desktop that writes it has ended.
    if let Some((action, plan)) = unsafe { (*(&raw mut LEAVING)).take() } {
        stop_machine(action, Some(&plan));
    }
}

/// Power off or restart. Comes back only if neither can be done.
#[inline(never)]
fn stop_machine(action: Action, power: Option<&acpi_walk::PowerPlan>) {
    // A desktop without protected devices comes here without `halt`.
    crate::tpm_desk::rest();
    crate::last_log::ordered();
    match action {
        Action::Poweroff => {
            let reason = match power {
                Some(plan) => acpi_walk::enter_s5(plan),
                None => "no_fadt",
            };
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_POWEROFF_FAIL reason={reason}\n"));
        }
        _ => {
            let reason = match power {
                Some(plan) => acpi_walk::reset_through(&plan.fadt, |space, address, value| {
                    serial::write_fmt(format_args!(
                        "WOLFOS_ACPI_RESET revision={} space={} address={:#x} value={:#x}\n",
                        plan.fadt.revision, space, address, value
                    ));
                    Ok(())
                }),
                None => "no_fadt",
            };
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_REBOOT_FAIL reason={reason}\n"));
        }
    }
}

/// Whether the machine is to sleep once the keys that said so are let go, and
/// from which tick on.
#[cfg(protected_desktop)]
static ASKED: AtomicU64 = AtomicU64::new(0);
/// Whether with its memory on the disk.
#[cfg(protected_desktop)]
static ON_DISK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[cfg(protected_desktop)]
use crate::desktop_sleep::{Slept, Way};

#[cfg(protected_desktop)]
fn ask_to_sleep(way: Way) {
    const LET_GO: u64 = user_app::TICK_HZ as u64 / 2;
    ON_DISK.store(way == Way::Disk, Ordering::Relaxed);
    ASKED.store(user_app::ticks() + LET_GO, Ordering::Relaxed);
}

/// Let the machine sleep if that was asked for, and go on after it: programs,
/// windows and unsaved text are as they were. Streams and connections have
/// ended, as with a device that was pulled out.
#[cfg(protected_desktop)]
#[inline(never)]
fn doze<'d>(
    desk: &mut Desk<'_>, shown: &mut Shown<'_>, boot: &Boot, services: &RefCell<Services<'d>>,
    (packets, keyboard, pointer, look): (&mut ps2_mouse::Packets, &mut bool, &mut bool, &mut u64),
) {
    let asked = ASKED.load(Ordering::Relaxed);
    // The passphrase of the machine that hibernated was typed.
    let back = desk.decided() == Some(true);
    if !back && (asked == 0 || user_app::ticks() < asked) {
        return;
    }
    ASKED.store(0, Ordering::Relaxed);
    let refused = crate::desktop_sleep::refusal().or((!back && !shown.returns()).then_some("unknown_display"));
    // Their slices end first: nothing may use the devices any more.
    let way = if back { Way::Back } else if ON_DISK.load(Ordering::Relaxed) { Way::Disk } else { Way::Memory };
    let refused = refused.or_else(|| if way == Way::Disk { desk.guarded().or_else(|| crate::hibernation::refusal(desk.volume_files())) } else { None });
    let refused = refused.or_else(|| (!user_app::quiet_aps()).then_some("a_program_does_not_stop"));
    x86_64::instructions::interrupts::enable();
    if let Some(why) = refused {
        serial::write_fmt(format_args!("WOLFOS_SLEEP_REFUSED reason={why}\n"));
        if back {
            return stay(desk, why);
        }
        slept_or_off(false);
        let what = if way == Way::Disk { "hibernate" } else { "sleep" };
        return tell(desk, format_args!("The machine does not {what}: {}", crate::desktop_shell::Spaced(why)));
    }
    if back && let crate::hibernation::Found::Void(why) = crate::hibernation::load(desk.volume_files(), true) {
        return stay(desk, why);
    }
    // Whoever comes to it when it wakes finds it locked.
    if way == Way::Memory && let Err(error) = desk.left_alone() {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=lock reason={error}\n"));
    }
    services.borrow_mut().stop();
    crate::desktop_disk::settle();
    let mark = desk.disk_mark();
    crate::tpm_desk::rest();
    crate::acpi_sensors::sleeping();
    x86_64::instructions::interrupts::disable();
    let mode = ps2_mouse::mode();
    // From here on nothing refers to the devices there were.
    static mut SILENT: (audio_service::NoDevice, net_service::NoDevice) = (audio_service::NoDevice, net_service::NoDevice);
    // SAFETY: both are of no size and do nothing.
    let silent = unsafe { &mut *(&raw mut SILENT) };
    {
        let mut services = services.borrow_mut();
        (services.device, services.link) = (&mut silent.0, &mut silent.1);
    }
    let (hands, slept) = crate::desktop_sleep::nap(way);
    take_over(services, hands);
    let outcome = match slept {
        Slept::Woken(woken) => Ok(woken),
        Slept::Not(why) => Err(why),
        // This machine goes on only if the disk did not take its memory.
        Slept::Copied => Err(store(boot, desk, services)),
    };
    slept_or_off(outcome.is_ok());
    if way == Way::Disk && outcome.is_ok() {
        forget_random();
        // Nobody came back here without the passphrase, if there is one.
        if desk.locked() && let Err(error) = desk.unlock() {
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=lock reason={error}\n"));
        }
    }
    // The clock, the keyboard and the mouse, as at the start.
    let restored = mode.and_then(ps2_mouse::restore);
    let found = mouse(boot);
    crate::legacy_pit::set(crate::legacy_pit::MODE2_RATE, crate::legacy_pit::divisor(user_app::TICK_HZ));
    if found.is_ok() { ps2_irq::start_with_aux() } else { ps2_irq::start_with_clock() }
    *packets = if found == Ok(true) { ps2_mouse::Packets::with_wheel() } else { ps2_mouse::Packets::new() };
    (*keyboard, *pointer) = (true, found.is_ok());
    shown.arrow = *pointer || desk.pointer_by_keys() || usb_points();
    crate::acpi_sensors::woken();
    crate::cpu_speed::start();
    crate::energy::start();
    set_clock(boot);
    *look = user_app::ticks() + CLOCK_TICKS;
    let lit = shown.wake(desk);
    // SAFETY: boot CPU only, between two events, as in `used`.
    unsafe { &mut *(&raw mut POLICY) }.woken(seconds());
    // A key let go while nobody listened is not held.
    for usage in 0xe0..=0xe7 {
        let _ = desk.key(usage, false, || facts(boot), shown);
    }
    // What is still there is no news.
    while crate::device_watch::heard().is_some() {}
    // Its volume in memory is that of the disk it was: any other, or one that
    // was written to elsewhere meanwhile, would be destroyed by it.
    let disk = mark.is_none() || desk.disk_mark() == mark;
    if !disk {
        crate::desktop_disk::give_up("changed_or_gone_while_asleep");
    }
    serial::write_fmt(format_args!(
        "WOLFOS_DESKTOP_AWAKE slept={} programs={} screens={} keyboard={} mouse={} disk_same={}\n",
        u8::from(outcome.is_ok()), { let mut live = 0; user_app::each(|_| live += 1); live }, u8::from(lit), u8::from(restored.is_ok()), u8::from(found.is_ok()), u8::from(disk),
    ));
    match outcome {
        Err(why) if back => stay(desk, why),
        Err(why) => tell(desk, format_args!("The machine did not sleep: {}", crate::desktop_shell::Spaced(why))),
        Ok(woken) if woken.lost > 0 => tell(desk, format_args!("{} processors did not wake up", woken.lost)),
        Ok(_) if !lit => tell(desk, format_args!("A screen did not come back")),
        Ok(_) => {}
    }
}

#[cfg(protected_desktop)]
fn slept_or_off(slept: bool) {
    if OFF.load(Ordering::Relaxed) == IF_AWAKE {
        OFF.store(if slept { 0 } else { NOW }, Ordering::Relaxed);
    }
}

/// The devices of a new round in place of those there were.
#[cfg(protected_desktop)]
fn take_over(services: &RefCell<Services<'_>>, hands: Option<crate::desktop_sleep::Hands>) {
    let Some(hands) = hands else { return };
    let mut services = services.borrow_mut();
    // SAFETY: as in `desktop`.
    (services.device, services.link) = unsafe { (&mut *hands.device, &mut *hands.link) };
    // A network that is switched off stays so.
    let Services { network, link, .. } = &mut *services;
    let policy = *network.policy();
    network.decide(&policy, *link);
}

/// Put the machine's memory on the disk and switch off. Comes back only with
/// why it is not there.
#[cfg(protected_desktop)]
#[inline(never)]
fn store(boot: &Boot, desk: &mut Desk<'_>, services: &RefCell<Services<'_>>) -> &'static str {
    let stage = crate::desktop_sleep::stage().unwrap_or(0);
    let record = desk.passphrase();
    match crate::hibernation::write(desk.volume_files(), stage, record) {
        Ok(done) => {
            serial::write_fmt(format_args!("WOLFOS_HIBERNATED frames={} stored={} passphrase={}\n", done.frames, done.stored, u8::from(record.is_some())));
            services.borrow_mut().stop();
            crate::desktop_disk::settle();
            // SAFETY: boot CPU only; `leave` reads it once the devices are closed.
            unsafe { LEAVING = boot.power.map(|plan| (Action::Poweroff, plan)) };
            crate::desktop_sleep::depart()
        }
        Err(why) => {
            if !crate::hibernation::give_back() {
                serial::write_line("WOLFOS_HIBERNATION_ERROR reason=frames_not_returned");
            }
            why
        }
    }
}

/// This session is the one after all: the other did not come back.
#[cfg(protected_desktop)]
#[inline(never)]
fn stay(desk: &mut Desk<'_>, why: &'static str) {
    serial::write_fmt(format_args!("WOLFOS_HIBERNATION_VOID reason={why}\n"));
    if let Err(error) = desk.go_on_alone() {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=lock reason={error}\n"));
    }
    tell(desk, format_args!("The saved session did not come back: {}", crate::desktop_shell::Spaced(why)));
}

/// The person wants to start without the machine that hibernated.
#[cfg(protected_desktop)]
#[inline(never)]
fn start_without(desk: &mut Desk<'_>) {
    if desk.decided() == Some(false) {
        crate::hibernation::discard(desk.volume_files());
        stay(desk, "left_by_the_person");
    }
}

/// What a start knows of a machine that hibernated on its disk.
#[cfg(protected_desktop)]
enum Before {
    None,
    /// It is lost, and why.
    Lost(&'static str),
    /// Only this passphrase brings it back.
    Asks(wolfos_model::vault::Record),
}

/// Go on as the session that hibernated, if its memory is on `files`' disk.
/// Comes back if not, with what the user should know of it.
#[cfg(protected_desktop)]
#[inline(never)]
fn come_back(files: &mut wolf_files::Files<'_>, services: &RefCell<Services<'_>>) -> Before {
    use crate::hibernation::Found;
    let why = match crate::hibernation::load(files, false) {
        Found::Nothing => return Before::None,
        Found::Asks(record) => {
            serial::write_line("WOLFOS_HIBERNATION_ASKS");
            return Before::Asks(record);
        }
        Found::Void(why) => why,
        Found::Ready => {
            let (hands, slept) = crate::desktop_sleep::nap(Way::Back);
            take_over(services, hands);
            if let Slept::Not(why) = slept { why } else { "not_known" }
        }
    };
    serial::write_fmt(format_args!("WOLFOS_HIBERNATION_VOID reason={why}\n"));
    Before::Lost(why)
}

fn tell(desk: &mut Desk<'_>, text: core::fmt::Arguments<'_>) {
    if let Err(error) = desk.notify(Text::<80>::of(text).as_str().as_bytes()) {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=sleep reason={error}\n"));
    }
}

/// Put into a file what the last start said, if it did not end in order, and
/// tell. Not while a session that hibernated waits on the disk.
#[inline(never)]
fn keep_log(desk: &mut Desk<'_>) {
    const FILE: &str = "logs/last-stop.txt";
    const OLDER: &str = "logs/stop-before.txt";
    static mut TEXT: [u8; 64 << 10] = [0; 64 << 10];
    // It tells what everybody did: it waits for the owner.
    if desk.comes_back() || !desk.volume_files().all_seen() || desk.volume_files().files_locked() {
        return;
    }
    // SAFETY: boot CPU only, and nothing below comes back here.
    let text = unsafe { &mut *(&raw mut TEXT) };
    let Some((last, len)) = crate::last_log::left(text) else { return };
    let stopped = last.end == wolfos_model::kept_log::End::Stopped;
    let files = desk.volume_files();
    let kept = if files.exists("logs") { Ok(()) } else { files.make_folder("logs") }
        .and_then(|()| if files.exists(OLDER) { files.remove(OLDER) } else { Ok(()) })
        .and_then(|()| if files.exists(FILE) { files.rename(FILE, OLDER) } else { Ok(()) })
        .and_then(|()| files.write_file(FILE, &text[..len]));
    serial::write_fmt(format_args!("WOLFOS_LAST_LOG_SAVED stopped={} bytes={len} saved={}\n", u8::from(stopped), u8::from(kept.is_ok())));
    let what = if stopped { "WolfOS had to stop last time" } else { "The machine was cut off last time" };
    if kept.is_ok() {
        tell(desk, format_args!("{what}: {FILE} has its last log"));
    } else {
        tell(desk, format_args!("{what}, and its last log could not be saved"));
    }
}

/// How long `halt` waits for the last programs to end: well past the stall
/// check that gives up on an AP (ADR-0367).
const HALT_TICKS: u64 = 1000;

/// Say how the files are after WolfOS was cut off, once they have been read,
/// and go on with that reading (ADR-0483).
#[inline(never)]
fn report_check(desk: &mut Desk<'_>) {
    match desk.check_report() {
        Some(Ok(read)) => serial::write_fmt(format_args!(
            "WOLFOS_DISK_CHECK reason=not_closed files={} bytes={} damaged={}\n",
            read.files, read.bytes, read.bad
        )),
        Some(Err(why)) => serial::write_fmt(format_args!("WOLFOS_DISK_CHECK_FAILED reason={why:?}\n")),
        None => {}
    }
    if desk.checking() {
        crate::desktop_disk::want();
    }
}

/// End every program and report it, so nothing runs, and no frame stays
/// leased, in a halted machine. A program stranded on a lost AP keeps its
/// frames, as always. Interrupts are off on return.
fn halt(desk: &mut Desk<'_>, services: &RefCell<Services<'_>>) -> Option<usize> {
    end_programs(desk, services);
    desk.close_files();
    crate::desktop_disk::settle();
    crate::tpm_desk::rest();
    crate::last_log::ordered();
    x86_64::instructions::interrupts::disable();
    crate::idle_clock::report();
    serial::write_fmt(format_args!(
        "WOLFOS_DESKTOP_STACK deepest_kib={} of={}\n",
        crate::bsp_stack::deepest().div_ceil(1024), crate::bsp_stack::BSP_STACK_SIZE / 1024,
    ));
    serial::write_line("WOLFOS_DESKTOP_HALT");
    None
}

/// End every program, and what the devices do for them.
fn end_programs(desk: &mut Desk<'_>, services: &RefCell<Services<'_>>) {
    let start = user_app::ticks();
    loop {
        let mut live = [0u64; user_app::MAX];
        let mut count = 0;
        user_app::each(|info| {
            // An ended one stays until its frames are back.
            live[count] = info.pid;
            count += 1;
        });
        if count == 0 || user_app::ticks() - start > HALT_TICKS {
            break;
        }
        for &pid in &live[..count] {
            // Already ended: `run_aps` is taking its frames back.
            let _ = user_app::kill(pid);
        }
        user_app::run_aps();
        x86_64::instructions::interrupts::enable();
        pump(desk, services);
    }
    // A call answered above may have opened the device again.
    services.borrow_mut().stop();
}

/// An application's place in its lifecycle, as the serial log names it.
fn lifecycle(state: State) -> &'static str {
    match state {
        State::Closed => "closed",
        State::Minimized => "minimized",
        State::Away => "away",
        State::Open | State::Focused => "open",
    }
}
/// The boot facts, kept while a device's proof sets itself up.
#[cfg(desktop_device)]
static mut PREPARED: Option<(Boot, Adapters)> = None;

#[cfg(desktop_device)]
pub fn prepare(boot: Boot) {
    // Its page tables stay for good, so they are there before the proof
    // counts the frames in use.
    let adapters = boot.adapters();
    // SAFETY: boot CPU only, before `run_prepared`.
    unsafe { (&raw mut PREPARED).write(Some((boot, adapters))) };
}

#[cfg(desktop_device)]
pub fn run_prepared(
    device: &mut dyn Backend,
    link: &mut dyn net_service::Backend,
    disk: Option<&'static mut dyn wolf_files::Disk>,
) -> Result<(), &'static str> {
    #[cfg(not(protected_desktop))]
    {
        // SAFETY: boot CPU only; `prepare` has returned.
        let (boot, adapters) = unsafe { (*(&raw mut PREPARED)).take() }.ok_or("desktop_not_prepared")?;
        run(boot, adapters, device, link, disk);
        Ok(())
    }
    // It may leave its devices for the machine to sleep, and is called again
    // with new ones (ADR-0506).
    #[cfg(protected_desktop)]
    crate::desktop_sleep::call(device, link, disk)
}

/// The session, on the stack `desktop_sleep` calls it on.
#[cfg(protected_desktop)]
pub fn run_on_own_stack(hands: crate::desktop_sleep::Hands) {
    // SAFETY: boot CPU only; `prepare` has returned.
    let Some((boot, adapters)) = (unsafe { (*(&raw mut PREPARED)).take() }) else { return };
    debug_assert!(crate::desktop_sleep::on_own_stack());
    // SAFETY: boot CPU only, called once; only shared from here on.
    let adapters = unsafe { (*(&raw mut ADAPTERS)).write(RefCell::new(adapters)) };
    desktop(boot, adapters, (hands.device, hands.link), hands.disk);
    free_program_memory();
}

/// Show the desktop and run it with `device` behind WolfAudio and `link`
/// behind the network service, until the
/// `halt` command; interrupts are off again on return. Its files live on
/// `disk`, or on the legacy IDE disk if there is one. Called once.
#[cfg(not(protected_desktop))]
pub fn run(
    boot: Boot,
    adapters: Adapters,
    device: &mut dyn Backend,
    link: &mut dyn net_service::Backend,
    disk: Option<&'static mut dyn wolf_files::Disk>,
) {
    // SAFETY: boot CPU only, called once; only shared from here on.
    let adapters = unsafe { (*(&raw mut ADAPTERS)).write(RefCell::new(adapters)) };
    // SAFETY: only the lifetimes change; the desktop ends before this frame.
    let devices = unsafe {
        (
            core::mem::transmute::<*mut (dyn Backend + '_), *mut (dyn Backend + 'static)>(device),
            core::mem::transmute::<*mut (dyn net_service::Backend + '_), *mut (dyn net_service::Backend + 'static)>(link),
        )
    };
    desktop(boot, adapters, devices, disk);
    free_program_memory();
}

/// The desk, made where it stays: the session's frame has no room for it
/// twice.
#[inline(never)]
fn open(width: u32, height: u32, windows: desk::Buffers<'_>) -> Desk<'_> {
    Desk::open(width, height, windows).unwrap_or_else(|error| {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_UNAVAILABLE reason={error}\n"));
        crate::halt_forever()
    })
}

/// The screens' adapters, out of the session's own frame.
static mut ADAPTERS: MaybeUninit<RefCell<Adapters>> = MaybeUninit::uninit();

#[inline(never)]
fn desktop(
    boot: Boot,
    adapters: &'static RefCell<Adapters>,
    // Not as references: a session that slept goes on with others, and the
    // first ones are gone by then.
    (device, link): (*mut dyn Backend, *mut dyn net_service::Backend),
    disk: Option<&'static mut dyn wolf_files::Disk>,
) {
    // SAFETY: whoever calls this lends both until the session is over or
    // leaves them (`doze`); nothing else uses them meanwhile.
    let (device, link) = unsafe { (&mut *device, &mut *link) };
    // SAFETY: boot CPU only, called once; nothing else names these.
    let (service, queues, network) = unsafe { (&mut *(&raw mut AUDIO), &mut *(&raw mut AUDIO_QUEUES), &mut *(&raw mut NETWORK)) };
    // SAFETY: as above; no program runs yet.
    app_files::AppFiles::place(unsafe { &mut *(&raw mut APP_FILES) });
    // SAFETY: boot CPU only, once; it is only ever shared from here on.
    let speaker: &RefCell<Speaker> = unsafe { &*(&raw const SPEAKER) };
    let services = RefCell::new(Services { service, queues, device, network, link, speaker, spoken: Spoken::default(), volume: Controls::new() });
    if Viewport::chosen(boot.width, boot.height, AUTO, None).is_none() {
        unavailable("unsupported_screen");
    }
    // The composed pixels are 0xAARRGGBB, written as they are or with red
    // and blue traded (ADR-0606).
    let Some(order) = Order::of(boot.shifts) else {
        unavailable("pixel_format");
    };
    serial::write_fmt(format_args!("WOLFOS_DESKTOP_PIXELS order={}\n", order.name()));
    let span = boot.pitch.checked_mul(boot.height).and_then(|n| usize::try_from(n).ok());
    if boot.pitch % 4 != 0 || boot.pitch / 4 < boot.width || boot.framebuffer.is_null()
        || (boot.framebuffer as usize) % 4 != 0
        || span.is_none_or(|bytes| bytes > isize::MAX as usize || (boot.framebuffer as usize).checked_add(bytes).is_none())
    {
        unavailable("framebuffer");
    }
    // SAFETY: boot CPU only, called once; nothing else refers to BUFFERS.
    let buffers = unsafe { &mut *(&raw mut BUFFERS) };
    let wolf_files = start_files(&mut buffers.ram_disk);
    let (files, slot) = boot.medium;
    let slot = slot.map(|(slot, _)| slot);
    if files.is_some() || slot.is_some() {
        let mut seed = [0; 16];
        seed[..8].copy_from_slice(&cycles().to_le_bytes());
        seed[8..].copy_from_slice(&read_clock(&boot).unwrap_or(0).to_le_bytes());
        wolf_files.set_medium(wolf_files::Medium { files, accepts: crate::start_medium::accepts, slot, seed });
    }
    // A WolfFS volume on a persistent disk replaces the RAM disk; a blank
    // disk waits for `disk format`; any other disk is left alone.
    let mut spare: Option<&'static mut dyn wolf_files::Disk> = None;
    // A live start keeps to the RAM disk: no disk of the machine's is
    // mounted, probed or formatted, whatever is typed (ADR-0604).
    #[cfg(feature = "live-usb")]
    let disk = {
        serial::write_fmt(format_args!("WOLFOS_LIVE_NO_DISK offered={}\n", u8::from(disk.is_some())));
        None::<&'static mut dyn wolf_files::Disk>
    };
    #[cfg(not(feature = "live-usb"))]
    let disk = disk.or_else(find_disk);
    if let Some(disk) = disk {
        match wolf_files.use_disk(disk) {
            Ok(()) => {}
            Err((disk, why)) => {
                serial::write_fmt(format_args!("WOLFOS_DISK_NOT_MOUNTED reason={why:?}\n"));
                spare = Some(disk);
            }
        }
    }
    #[cfg(protected_desktop)]
    let before = come_back(wolf_files, &services);
    // The kernel WolfStart gave up on, which someone waits for.
    let mut gave_up = false;
    if let Some(state) = wolf_files.system() {
        let from = slot.map_or("medium", system_disk::Slot::name);
        match state {
            Ok(state) => {
                gave_up = slot == Some(state.active) && state.standing(state.active.other()) == Some(SlotState::Bad);
                serial::write_fmt(format_args!(
                    "WOLFOS_SYSTEM_DISK active={} previous={} started_from={from} trial={} gave_up={}\n",
                    state.active.name(), u8::from(state.previous), u8::from(crate::trial::on()), u8::from(gave_up),
                ));
            }
            Err(why) => serial::write_fmt(format_args!("WOLFOS_SYSTEM_DISK reason={why:?} started_from={from}\n")),
        }
    }
    let storage = if wolf_files.on_disk() { "disk" } else { "ram" };
    match wolf_files.summary() {
        Some((generation, files, free)) => serial::write_fmt(format_args!(
            "WOLFOS_DESKTOP_FILES volume=wolffs storage={storage} generation={generation} files={files} free_kib={}\n",
            free * wolf_files::BLOCK as u64 / 1024
        )),
        None => serial::write_fmt(format_args!(
            "WOLFOS_DESKTOP_FILES volume=none reason={}\n",
            core::str::from_utf8(wolf_files::error_name(wolf_files.error().unwrap_or(crate::wolffs::Error::NotFormatted))).unwrap_or("error")
        )),
    }
    // The word lists the input methods choose from stand behind the fonts.
    let words = boot.fonts.and_then(Words::find).unwrap_or(Words::NONE);
    serial::write_fmt(format_args!("WOLFOS_DESKTOP_WORDS found={}\n", u8::from(!words.is_empty())));
    if !program_memory(boot.hhdm) {
        unavailable("memory");
    }
    // SAFETY: boot CPU only.
    serial::write_fmt(format_args!("WOLFOS_DESKTOP_PROGRAM_MEMORY windows={} pixels={}\n", app_windows::SLOTS, unsafe { PROGRAM_FRAMES.2 }));
    HHDM.store(boot.hhdm, Ordering::Release);
    let mut shown = Shown::new(adapters, boot.fonts);
    // The mouse is set up while every PS/2 IRQ is still masked.
    x86_64::instructions::interrupts::disable();
    let found = mouse(&boot);
    match found {
        Ok(wheel) => {
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_POINTER_DEVICE wheel={}\n", u8::from(wheel)));
            user_app::start_clock();
            ps2_irq::start_with_aux();
        }
        Err(reason) => {
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_POINTER_UNAVAILABLE reason={reason}\n"));
            user_app::start_clock();
            ps2_irq::start_with_clock();
        }
    }
    set_clock(&boot);
    match user_app::wall() {
        Some(unix) => serial::write_fmt(format_args!("WOLFOS_DESKTOP_CLOCK unix={unix}\n")),
        None => serial::write_line("WOLFOS_DESKTOP_CLOCK_UNAVAILABLE"),
    }
    shown.arrow = found.is_ok();
    // What was there from the start is no news.
    #[cfg(protected_desktop)]
    while crate::device_watch::heard().is_some() {}
    crate::cpu_speed::start();
    crate::energy::start();
    crate::acpi_sensors::start(boot.entries, boot.hhdm, boot.acpi, boot.power.as_ref());
    #[cfg(desktop_device)]
    let _kept = sounding::Kept::new(&services);
    let mut begun = Some(Begun { #[cfg(protected_desktop)] before, gave_up });
    // One desktop after the other, for as long as somebody comes (ADR-0531).
    let mut next = Some(wolf_files.read_people());
    while let Some(person) = next {
        // SAFETY: boot CPU only; `start_files` built it, and the desktop
        // before has ended.
        come(unsafe { (*(&raw mut WOLF_FILES)).assume_init_mut() }, person);
        next = session(&boot, adapters, &services, (&mut shown, found == Ok(true)), words, &mut spare, begun.take());
    }
}

/// What the first desktop has to say.
struct Begun {
    #[cfg(protected_desktop)]
    before: Before,
    /// The kernel WolfStart gave up on, which someone waits for.
    gave_up: bool,
}

/// Have `person`'s files, or the owner's if those are not there.
#[inline(never)]
fn come(files: &mut Files<'static>, person: usize) {
    let come = files.come(person);
    crate::file_keys::forget(files);
    // Whose passphrase was just right goes on with their devices too.
    #[cfg(protected_desktop)]
    if !files.let_in {
        crate::bond_keys::forget();
    }
    let (now, of) = (files.people.now(), files.people.count());
    if of > 1 {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_PERSON place={now} of={of}\n"));
    }
    if let Err(why) = come && files.summary().is_some() {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_PERSON_ERROR reason={why:?}\n"));
    }
}

/// What is at `place`, as it is when WolfOS starts: nothing of whoever had it
/// before. Copied from where it is kept, for it is too large for the stack.
///
/// # Safety
///
/// Nothing refers to it, and nothing will but by what this returns.
unsafe fn anew<T>(place: *mut T, first: &'static T) -> &'static mut T {
    // SAFETY: as the caller says; the types here own nothing that is dropped.
    unsafe {
        core::ptr::copy_nonoverlapping(first, place, 1);
        &mut *place
    }
}

/// What one more tab of WolfTerminal takes: some megabytes, so memory is only
/// given to it once somebody opens one (ADR-0628).
struct TabRoom {
    term: core::mem::MaybeUninit<desk::Term>,
    past: crate::terminal::Past,
    shell: core::mem::MaybeUninit<crate::desktop_shell::Shell>,
    console: core::mem::MaybeUninit<console_input::Console>,
}

/// Where the rooms are, and how many of them this session has: it is asked for
/// one after the other, and those of the session before are used again.
static mut TAB_ROOMS: ([u64; desk::TABS - 1], usize) = ([0; desk::TABS - 1], 0);

fn another_tab<'a>() -> Option<desk::Tab<'a>> {
    const FRAMES: usize = size_of::<TabRoom>().div_ceil(4096);
    // SAFETY: boot CPU only; nobody keeps a reference to it.
    let (places, used) = unsafe { &mut *(&raw mut TAB_ROOMS) };
    let place = places.get_mut(*used)?;
    if *place == 0 {
        *place = crate::pmm::allocate_run(FRAMES)?;
    }
    *used += 1;
    let room = (HHDM.load(Ordering::Acquire) + *place) as *mut TabRoom;
    // SAFETY: these frames are this module's for good, and each session has a
    // room once: the desk before it is gone. All of it zero is an empty past,
    // and the rest is written before it is used.
    unsafe {
        core::ptr::write_bytes(room, 0, 1);
        let room = &mut *room;
        let term = desk::Term::closed(&mut room.term, Layout::TurkishQ);
        term.keep_in(&mut room.past);
        Some(desk::Tab { term, shell: room.shell.write(crate::desktop_shell::Shell::new()), console: room.console.write(console_input::Console::new()) })
    }
}

/// The desktop for one person, until the machine stops or somebody else comes:
/// then who that is.
#[inline(never)]
fn session(
    boot: &Boot,
    adapters: &'static RefCell<Adapters>,
    services: &RefCell<Services<'_>>,
    (shown, wheel): (&mut Shown<'static>, bool),
    words: Words<'static>,
    spare: &mut Option<&'static mut dyn wolf_files::Disk>,
    begun: Option<Begun>,
) -> Option<usize> {
    let Some(view) = Viewport::chosen(boot.width, boot.height, AUTO, None) else {
        unavailable("unsupported_screen")
    };
    let (width, height) = view.logical_size();
    // SAFETY: boot CPU only; it is only ever shared.
    let speaker: &RefCell<Speaker> = unsafe { &*(&raw const SPEAKER) };
    // SAFETY: boot CPU only; the session before is gone, and its tabs with it.
    unsafe { (*(&raw mut TAB_ROOMS)).1 = 0 };
    // SAFETY: `desktop` got it, and has one session at a time.
    let memory = unsafe { program_windows(boot.hhdm) };
    let windows = desk::Buffers {
        // SAFETY: BSP only, once; the desk exclusively owns its cells.
        settings_window: desk::SettingsWindow::closed(unsafe { &mut *(&raw mut SETTINGS_WINDOW) }, Layout::Us),
        // SAFETY: boot CPU only, once; nothing else refers to these.
        terminal_window: {
            let window = desk::Term::closed(unsafe { &mut *(&raw mut TERMINAL_WINDOW) }, Layout::TurkishQ);
            // SAFETY: as above; the window before this one is gone.
            window.keep_in(unsafe { &mut *(&raw mut TERMINAL_PAST) });
            window
        },
        // SAFETY: as for the windows above; `desktop` is done with it.
        wolf_files: unsafe { (*(&raw mut WOLF_FILES)).assume_init_mut() },
        files_window: desk::FilesWindow::closed(unsafe { &mut *(&raw mut FILES_WINDOW) }, Layout::Us),
        editor_window: desk::EditorWindow::closed(unsafe { &mut *(&raw mut EDITOR_WINDOW) }, Layout::TurkishQ),
        wolf_editor: unsafe { anew(&raw mut WOLF_EDITOR, const { &Editor::new() }) },
        programs: memory.windows,
        program_depth: memory.depth,
        program_images: unsafe { &mut *(&raw mut BUFFERS.program_images) },
        // SAFETY: as for the windows above.
        image_memory: unsafe { &mut *(&raw mut IMAGE_MEMORY) },
        // SAFETY: as for the windows above.
        program_windows: unsafe { anew(&raw mut PROGRAM_WINDOWS, const { &app_windows::AppWindows::new() }) },
        // SAFETY: as for the windows above.
        input: unsafe { anew(&raw mut INPUT_METHOD, const { &desk::Input::new() }) },
        // SAFETY: as for the windows above.
        reader: unsafe { &mut *(&raw mut INPUT_READER) },
        // SAFETY: as for the windows above.
        helper: unsafe { anew(&raw mut HELPER, const { &desk::Helper::new() }) },
        speaker,
        // SAFETY: as for the windows above.
        console: unsafe { anew(&raw mut CONSOLE, const { &console_input::Console::new() }) },
        more: another_tab,
        words,
    };
    let mut kernel = KernelProcs { services: services };
    let mut screens = Shared(adapters);
    let mut desk = open(width, height, windows);
    if let Some(disk) = spare.take() {
        desk.set_spare_disk(disk);
    }
    let mut on_disk = desk.files_on_disk();
    desk.set_programs(&user_app::PROGRAMS, &mut kernel);
    desk.set_screens(&mut screens);
    desk.set_glyphs(shown.glyphs());
    #[cfg(protected_desktop)]
    if let Some(Begun { before: Before::Asks(record), .. }) = begun {
        desk.expect(record);
    }
    match desk.start(facts(boot), shown) {
        Ok(_) => user_app::set_zone(desk.zone()),
        Err(error) => {
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_UNAVAILABLE reason={error}\n"));
            crate::halt_forever()
        }
    }
    let Some(view) = desk.view() else { unavailable("unsupported_screen") };
    let (width, height) = view.logical_size();
    let (tx, ty, _, _) = desk.window(desk::TERMINAL_ID).unwrap_or((0, 0, 0, 0));
    let (mx, my, _, _) = desk.window(desk::MONITOR_ID).unwrap_or((0, 0, 0, 0));
    let (sx, sy, _, _) = desk.window(desk::SETTINGS_ID).unwrap_or((0, 0, 0, 0));
    // Why the disks, network, sound and USB are off, and what would help
    // (ADR-0600).
    #[cfg(protected_desktop)]
    if let Some((_, status)) = crate::protected_devices::status().filter(|(_, s)| s.kind != wolfos_model::machine_check::Kind::Usable) {
        tell(&mut desk, format_args!("{}", status.advice));
    }
    let keyboard = keyboard_source(&boot);
    INPUT.store(u8::from(keyboard == "ps2-irq1") | u8::from(keyboard == "usb") << 1 | u8::from(shown.arrow) << 2, Ordering::Relaxed);
    if keyboard == "none" {
        // Shown, for a machine without a serial port tells no one else.
        serial::write_line("WOLFOS_DESKTOP_KEYBOARD_UNAVAILABLE reason=no_8042_and_no_usb_host");
        tell(&mut desk, format_args!("No keyboard: no PS/2 port, and USB input needs VT-d or AMD-Vi"));
    }
    // The facts a compatibility report is made of (ADR-0600), for whoever
    // has the serial log; `hw` shows the same on the screen. Before READY,
    // which the viewport follows at once.
    {
        let machine = machine();
        let named = |text: Option<&'static str>| text.unwrap_or("unknown");
        serial::write_fmt(format_args!(
            "WOLFOS_MACHINE firmware={} cpu={} hypervisor={} keyboard={} pointer={} iommu={} iommu_detail={} maker=\"{}\" product=\"{}\"\n",
            machine.firmware,
            if machine.cpu.is_empty() { "unknown" } else { machine.cpu },
            if machine.hypervisor.is_empty() { "unknown" } else { machine.hypervisor },
            machine.keyboard,
            machine.pointer,
            if machine.iommu.is_empty() { "unknown" } else { machine.iommu },
            if machine.iommu_detail.is_empty() { "unknown" } else { machine.iommu_detail },
            Quoted(named(boot.device.smbios.maker)),
            Quoted(named(boot.device.smbios.product)),
        ));
        let named = |text: &'static str| if text.is_empty() { "unknown" } else { text };
        serial::write_fmt(format_args!(
            "WOLFOS_BUILD commit={} clock={} disks={}\n", machine.build, named(machine.clock), machine.disks,
        ));
        // The keyboard, mouse and clock come from the 8259 through LINT0 as
        // an external interrupt; a firmware that masks it or routes the 8259
        // through the I/O APIC instead leaves them silent. Said, not changed.
        if let Some((lint0, lint1)) = crate::ap_desktop::local_interrupts() {
            serial::write_fmt(format_args!("WOLFOS_LAPIC_LINT lint0={lint0:#x} lint1={lint1:#x} lint0_is={}\n", machine.lint0));
        }
    }
    serial::write_fmt(format_args!(
        "WOLFOS_DESKTOP_READY width={} height={} at={},{} terminal={tx},{ty} monitor={mx},{my} settings={sx},{sy} keyboard={keyboard} pointer={} layout={} focus={}\n",
        width,
        height,
        view.physical().x,
        view.physical().y,
        if shown.arrow { "ps2-irq12" } else { "none" },
        desk.layout().code(),
        if desk.focused() == Some(desk::TERMINAL_ID) { "terminal" } else { "none" },
    ));

    let p = view.physical();
    let frame = adapters.borrow().frame(0).unwrap_or(adapters.borrow().boot);
    serial::write_fmt(format_args!(
        "WOLFOS_DESKTOP_VIEWPORT logical={width}x{height} framebuffer={}x{} physical={},{}:{}x{} pitch={}\n",
        frame.width, frame.height, p.x, p.y, p.width, p.height, 4 * frame.stride,
    ));

    #[cfg(protected_desktop)]
    if let Some(Begun { before: Before::Lost(why), .. }) = begun {
        tell(&mut desk, format_args!("The saved session did not come back: {}", crate::desktop_shell::Spaced(why)));
    }
    if begun.is_some_and(|begun| begun.gave_up) && let Err(error) = desk.notify(b"the update did not start: this is the version before it") {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=notice reason={error}\n"));
    }
    // From when on this kernel has shown that it works.
    let mut proven = user_app::ticks() + PROVEN_TICKS;
    let mut set1 = Set1::new();
    let mut packets = if wheel { ps2_mouse::Packets::with_wheel() } else { ps2_mouse::Packets::new() };
    let mut held = 0u8;
    // What the PS/2 mouse holds, and what USB pointers do.
    let mut buttons = (0u8, 0u8);
    let mut keyboard = true;
    let mut pointer = shown.arrow;
    let mut focus = desk.focused();
    let mut launcher = desk.launcher_open();
    let mut opened = desk.files_opened();
    let mut saves = desk.editor_saves();
    let mut stored = desk.settings_saves();
    let mut volume = desk.files_summary();
    // Where each application's window is: its corner only, so a resize
    // that keeps the corner is not reported as a move.
    let corner = |desk: &Desk<'_>, app| desk.window(app).map(|(x, y, _, _)| (x, y));
    let mut placed = desk::APPS.map(|app| corner(&desk, app));
    let mut states = desk::APPS.map(|app| lifecycle(desk.state(app)));
    let mut layout = desk.layout();
    let mut speed = desk.speed();
    let mut audio = desk.audio_controls();
    services.borrow_mut().volume = audio;
    let mut grid = (desk.grid(), desk.maximized());
    // Ticks when WolfMonitor last showed the processes.
    let mut refreshed = 0u64;
    // And when it next looks at the clock chip, which counts better.
    let mut look = CLOCK_TICKS;
    let mut watch = crate::device_watch::Watch::new();
    light_panel(&mut desk, power_policy::Light::On);
    loop {
        if let Some(next) = desk.next() {
            end_programs(&mut desk, services);
            speaker.borrow_mut().stop();
            *spare = desk.take_spare_disk();
            return Some(next);
        }
        let input = next(&mut keyboard, &mut pointer, services, desk.wakes(), || shown.present(&desk));
        // Two presses are one double click only if they are close in time.
        desk.tell_ticks(user_app::ticks());
        match input {
            Input::Idle => {
                // One time slice; the desk shows what came of it, and
                // WolfMonitor's process rows a few times a second.
                user_app::step();
                // The APs' slices are served between the BSP's (ADR-0360).
                user_app::run_aps();
                x86_64::instructions::interrupts::enable();
                let now = user_app::ticks();
                if now >= look {
                    look = now + CLOCK_TICKS;
                    set_clock(boot);
                }
                if now >= proven {
                    prove(&mut desk);
                    crate::last_log::settled();
                    proven = u64::MAX;
                }
                crate::last_log::screen(adapters.borrow().frame(0));
                keep_log(&mut desk);
                watch_devices(&mut watch, now, &mut desk);
                if let Err(error) = crate::vault::step(&mut desk, boot.hhdm) {
                    serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=vault reason={error}\n"));
                }
                #[cfg(protected_desktop)]
                start_without(&mut desk);
                if let Err(error) = desk.step_motion(now, shown) {
                    serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=motion reason={error}\n"));
                }
                let done = desk.held_key(|| facts(boot), shown);
                if ran(done, "key", boot, &packets, services, &mut desk, shown) {
                    return halt(&mut desk, services);
                }
                let done = desk.go_on(|| facts(boot), shown);
                report_check(&mut desk);
                if ran(done, "disk", boot, &packets, services, &mut desk, shown) {
                    return halt(&mut desk, services);
                }
                let pressed = watch_power(now, &mut desk);
                if pressed {
                    serial::write_line("WOLFOS_POWER_BUTTON");
                }
                #[cfg(protected_desktop)]
                doze(&mut desk, shown, boot, services, (&mut packets, &mut keyboard, &mut pointer, &mut look));
                let busy = services.borrow_mut().watched();
                save_power(busy, &mut desk, shown);
                let due = OFF.compare_exchange(NOW, 0, Ordering::Relaxed, Ordering::Relaxed).is_ok();
                if pressed || due {
                    let done = desk.power_off().map(Some);
                    if ran(done, "power", boot, &packets, services, &mut desk, shown) {
                        return halt(&mut desk, services);
                    }
                }
                if pump(&mut desk, services) || now >= refreshed + 25 {
                    refreshed = now;
                    match desk.tell_time(user_app::wall()).and_then(|()| desk.after_processes(now, shown)) {
                        Ok(_) => {}
                        Err(error) => serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=process reason={error}\n")),
                    }
                }
                continue;
            }
            Input::Key(byte) => {
                let lit = used(&mut desk, shown);
                for event in set1.feed(byte).as_slice() {
                    if lit && event.down {
                        continue;
                    }
                    #[cfg(protected_desktop)]
                    if event.down && event.usage < 0xe0 {
                        crate::usb_host::typed();
                    }
                    if real_key(event.down, &mut desk) || typed((event.usage, event.down), &mut desk, shown, boot, &packets, services) {
                        return halt(&mut desk, services);
                    }
                }
            }
            Input::Mouse(byte) => {
                let Some(motion) = packets.feed(byte) else { continue };
                buttons.0 = motion.buttons;
                if used(&mut desk, shown) {
                    continue;
                }
                let done = desk.wheel(motion.wheel).and_then(|()| {
                    desk.pointer(motion.dx, motion.dy, buttons.0 | buttons.1, &mut held, shown)
                });
                if pointed(done, &mut desk, shown, boot, &packets, services) {
                    return halt(&mut desk, services);
                }
            }
            #[cfg(protected_desktop)]
            Input::Usb(event) => {
                if used(&mut desk, shown) && !matches!(event, UsbEvent::Key { down: false, .. }) {
                    continue;
                }
                let done = match event {
                    UsbEvent::Key { usage, down } => {
                        if real_key(down, &mut desk) || typed((usage, down), &mut desk, shown, boot, &packets, services) {
                            return halt(&mut desk, services);
                        }
                        None
                    }
                    UsbEvent::Motion { dx, dy, buttons: now } => {
                        buttons.1 = now;
                        Some(desk.pointer(dx, dy, buttons.0 | now, &mut held, shown))
                    }
                    UsbEvent::Wheel { steps } => Some(
                        desk.wheel(steps).and_then(|()| desk.pointer(0, 0, buttons.0 | buttons.1, &mut held, shown)),
                    ),
                    UsbEvent::Place { x, y, buttons: now } => {
                        buttons.1 = now;
                        let before = held;
                        let done = desk.pointer_at_glass((x, y), buttons.0 | now, &mut held, shown);
                        let finger = !before & held & 1 != 0 && crate::usb_host::touched();
                        Some(if finger { done.and_then(|_| desk.finger(shown)) } else { done })
                    }
                };
                if done.is_some_and(|done| pointed(done, &mut desk, shown, boot, &packets, services)) {
                    return halt(&mut desk, services);
                }
            }
        }
        // Keys may stand for the mouse, or have changed what is magnified.
        shown.arrow = pointer || desk.pointer_by_keys() || usb_points();
        shown.move_arrow(&desk);
        // A command may have ended a process (kill, Ctrl-C): report it.
        pump(&mut desk, services);
        if desk.files_on_disk() != on_disk {
            on_disk = desk.files_on_disk();
            serial::write_line("WOLFOS_DESKTOP_STORAGE storage=disk formatted=1");
        }
        // WolfMonitor follows the machine and the desktop as they change.
        let irqs = x86_64::instructions::interrupts::without_interrupts(|| (ps2_irq::evidence().0, ps2_irq::aux_evidence().0));
        match desk.sample(facts(boot), irqs, shown) {
            Ok(_) => {}
            Err(error) => serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=sample reason={error}\n")),
        }
        // Input that never stops must not hold up the end of a trial.
        if desk.trying().is_some() {
            match desk.after_processes(user_app::ticks(), shown) {
                Ok(_) => {}
                Err(error) => serial::write_fmt(format_args!("WOLFOS_DESKTOP_ERROR stage=trial reason={error}\n")),
            }
        }
        // Say what the pointer changed, for the QEMU acceptance step.
        if desk.focused() != focus {
            focus = desk.focused();
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_FOCUS window={}\n", focus.unwrap_or(0)));
        }
        if desk.files_opened() != opened {
            opened = desk.files_opened();
            let mut path = [0u8; wolf_files::PATH_BYTES];
            if desk.files_viewing_archive() {
                serial::write_fmt(format_args!(
                    "WOLFOS_DESKTOP_ARCHIVE_OPENED path={} bytes={} read_only=1\n",
                    desk.files_path(&mut path), opened.1
                ));
            } else {
                serial::write_fmt(format_args!(
                    "WOLFOS_DESKTOP_FILE_OPENED path={} bytes={} crc=ok\n",
                    desk.files_path(&mut path), opened.1
                ));
            }
        }
        // WolfEditor wrote a file: the save comes before the volume's
        // change it made.
        if desk.editor_saves() != saves {
            saves = desk.editor_saves();
            serial::write_fmt(format_args!(
                "WOLFOS_DESKTOP_EDITOR_SAVED path={} bytes={}\n",
                desk.editor_path(),
                saves.1
            ));
        }
        // A WolfFS transaction from WolfFiles or WolfEditor.
        if desk.files_summary() != volume {
            let before = volume.map_or(0, |(generation, _, _)| generation);
            volume = desk.files_summary();
            if let Some((generation, files, _)) = volume {
                serial::write_fmt(format_args!(
                    "WOLFOS_DESKTOP_FILES_CHANGED files={files} generation_advanced={}\n",
                    u8::from(generation > before)
                ));
            }
        }
        if desk.launcher_open() != launcher {
            launcher = desk.launcher_open();
            serial::write_fmt(format_args!(
                "WOLFOS_DESKTOP_LAUNCHER state={}\n",
                if launcher { "open" } else { "closed" }
            ));
        }
        // Launches, minimises, closes and WolfSettings' changes. Focus
        // moves are FOCUS lines, so an open window is just open.
        for (app, before) in desk::APPS.into_iter().zip(states.iter_mut()) {
            let now = lifecycle(desk.state(app));
            if now != *before {
                *before = now;
                serial::write_fmt(format_args!("WOLFOS_DESKTOP_WINDOW app={app} state={now}\n"));
            }
        }
        if desk.layout() != layout {
            layout = desk.layout();
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_LAYOUT name={}\n", layout.code()));
        }
        if desk.speed() != speed {
            speed = desk.speed();
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_POINTER_SPEED value={speed}\n"));
        }
        if desk.audio_controls() != audio {
            audio = desk.audio_controls();
            services.borrow_mut().volume = audio;
            serial::write_fmt(format_args!("WOLFOS_DESKTOP_AUDIO volume={} muted={}\n",
                audio.volume(), u8::from(audio.muted())));
        }
        // WolfSettings wrote the values in use to WolfFS.
        if desk.settings_saves() != stored {
            stored = desk.settings_saves();
            serial::write_fmt(format_args!(
                "WOLFOS_DESKTOP_SETTINGS_SAVED file={} layout={} speed={speed}\n",
                crate::wolf_settings::FILE,
                layout.code()
            ));
        }
        // A maximise, a restore or a grip drag, once the button is up:
        // WolfTerminal's new grid, before the move that may come with it.
        if held == 0 && (desk.grid(), desk.maximized()) != grid {
            grid = (desk.grid(), desk.maximized());
            let ((cols, rows), maximized) = grid;
            serial::write_fmt(format_args!(
                "WOLFOS_DESKTOP_RESIZE window={} cols={cols} rows={rows} maximized={}\n",
                desk::TERMINAL_ID,
                u8::from(maximized),
            ));
        }
        // A drag is reported once, when its button is let go.
        if held == 0 {
            for (app, before) in desk::APPS.into_iter().zip(placed.iter_mut()) {
                let now = corner(&desk, app);
                if now != *before {
                    *before = now;
                    if let Some((x, y)) = now {
                        serial::write_fmt(format_args!("WOLFOS_DESKTOP_MOVED window={app} x={x} y={y}\n"));
                    }
                }
            }
        }
    }
}
