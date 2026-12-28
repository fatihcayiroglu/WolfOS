//! QEMU proof that the A/B boot decision runs on a real disk: the native
//! NVMe driver core reads a GPT boot volume written by the host validator,
//! and `boot_volume` finds the WolfOS partitions, loads the slot record,
//! measures both system images and decides.
//!
//! The production key list is empty, so both images must be refused and
//! the decision must be Recovery, with no record written. The kernel prints
//! the layout, the record it loaded and the SHA-256 and length it measured
//! for each image; the validator compares them with what it wrote and
//! checks afterwards that the disk image did not change.
//!
//! The slot headers carry no real signature (64 zero bytes): no key exists
//! to make one, and none is needed to show that the read path, the
//! measurement and the fail-closed decision work on hardware QEMU emulates.
//! This is not a signed boot.
//!
//! When the decision is Recovery, the kernel also prints the plain
//! explanation Recovery shows (`recovery::explain`), one
//! `WOLFOS_RECOVERY_SAY` line per sentence, so the validator can check the
//! exact words a person would read for the cause the disk produced.
//!
//! Then the Recovery console runs on COM1: the validator types lines, the
//! kernel echoes each as `WOLFOS_RECOVERY_IN`, prints the console's answer
//! as `WOLFOS_RECOVERY_OUT` lines, and stops at the first act the console
//! returns (`WOLFOS_RECOVERY_ACT`). The smoke carries the act out no
//! further than printing it: QEMU then exits as every smoke does.
//!
//! The disk also has a data partition holding a WolfFS volume the
//! validator wrote. The console runs while the NVMe controller is still up,
//! so its `files`, `show` and `check` commands read that volume from the disk
//! through `recovery_data`; `WOLFOS_RECOVERY_DATA` then counts the blocks
//! they read and the writes refused (none may be tried), and the validator
//! checks again that the disk did not change.

use limine::memmap::Entry;

use crate::boot_image_check::{SlotEvidence, SystemImageManifest, TRUSTED_IMAGE_KEYS};
use crate::boot_slots::{Decision, Record, Refusal, Slot, SlotState};
use crate::boot_volume::{self, Extent, GptError, Layout, Prepared, SlotReadError, VolumeError};
use crate::nvme_driver_smoke::{self, Frames, Volume};
use crate::line_input::{Line, LineInput};
use crate::prefixed_lines::PrefixedLines;
use crate::recovery::{self, Act, Console, Reply, UserFiles, MAX_LINE, MAX_OUTPUT_LINE};
use crate::recovery_data::{DataFiles, DataVolume};
use crate::serial;

struct Evidence {
    block_bytes: usize,
    blocks: u64,
    layout: Layout,
    record: Record,
    loaded_from: usize,
    slots: [Result<SlotEvidence, SlotReadError>; 2],
    prepared: Prepared,
    reads: u64,
    writes_refused: u64,
}

const fn gpt_error(error: GptError) -> &'static str {
    match error {
        GptError::Io => "gpt_io",
        GptError::BlockSize => "gpt_block_size",
        GptError::ProtectiveMbr => "gpt_protective_mbr",
        GptError::Signature => "gpt_signature",
        GptError::Revision => "gpt_revision",
        GptError::HeaderSize => "gpt_header_size",
        GptError::HeaderCrc => "gpt_header_crc",
        GptError::Location => "gpt_location",
        GptError::Bounds => "gpt_bounds",
        GptError::EntryShape => "gpt_entry_shape",
        GptError::EntriesCrc => "gpt_entries_crc",
    }
}

const fn volume_error(error: VolumeError) -> &'static str {
    match error {
        VolumeError::NoGpt { primary, .. } => gpt_error(primary),
        VolumeError::PartitionMissing => "partition_missing",
        VolumeError::PartitionDuplicate => "partition_duplicate",
        VolumeError::PartitionBounds => "partition_bounds",
        VolumeError::PartitionOverlap => "partition_overlap",
        VolumeError::RecordTooSmall => "record_too_small",
        VolumeError::RecordIo => "record_io",
        VolumeError::NoRecord => "no_record",
        VolumeError::RecordWrite => "record_write",
        VolumeError::Scratch => "scratch",
    }
}

const fn slot_error(error: SlotReadError) -> &'static str {
    match error {
        SlotReadError::Io => "io",
        SlotReadError::Magic => "magic",
        SlotReadError::Format => "format",
        SlotReadError::Padding => "padding",
        SlotReadError::TooLong => "too_long",
    }
}

const fn refusal(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::NotSaved => "not_saved",
        Refusal::Empty => "empty",
        Refusal::Bad => "bad",
        Refusal::OutOfTries => "out_of_tries",
        Refusal::BelowFloor => "below_floor",
        Refusal::ImageRejected => "image_rejected",
        Refusal::RecordExhausted => "record_exhausted",
    }
}

const fn slot_name(slot: Slot) -> &'static str {
    match slot {
        Slot::A => "a",
        Slot::B => "b",
    }
}

const fn state(state: SlotState) -> (&'static str, u8) {
    match state {
        SlotState::Empty => ("empty", 0),
        SlotState::Pending { tries } => ("pending", tries),
        SlotState::Good => ("good", 0),
        SlotState::Bad => ("bad", 0),
    }
}

fn hex<'a>(bytes: &[u8; 32], out: &'a mut [u8; 64]) -> &'a str {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for (index, byte) in bytes.iter().enumerate() {
        out[2 * index] = DIGITS[usize::from(byte >> 4)];
        out[2 * index + 1] = DIGITS[usize::from(byte & 0xf)];
    }
    core::str::from_utf8(out).unwrap_or("?")
}

fn prove(frames: &Frames, controller_was_enabled: &mut bool) -> Result<bool, &'static str> {
    let mut controller = nvme_driver_smoke::bring_up_polled(frames, controller_was_enabled)?;
    let outcome = (|| {
        let mut volume = Volume::new(&mut controller, frames);
        let scratch = &mut frames.scratch()[..];
        let (block_bytes, blocks) = {
            use crate::boot_volume::BlockDevice;
            (volume.block_size(), volume.blocks())
        };
        let layout = boot_volume::find_layout(&mut volume, scratch).map_err(volume_error)?;
        let (record, loaded_from) =
            boot_volume::load_record(&mut volume, scratch, &layout).map_err(volume_error)?;
        let slots = [
            boot_volume::read_slot(&mut volume, scratch, layout.slots[0]),
            boot_volume::read_slot(&mut volume, scratch, layout.slots[1]),
        ];
        // The production path, as boot would call it.
        let prepared = boot_volume::prepare_boot(&mut volume, scratch).map_err(volume_error)?;
        if prepared.layout != layout {
            return Err("layout_changed");
        }
        let evidence = Evidence {
            block_bytes,
            blocks,
            layout,
            record,
            loaded_from,
            slots,
            prepared,
            reads: volume.reads,
            writes_refused: volume.writes_refused,
        };
        // Report, and run Recovery, while the controller is up, so the
        // console can read the data partition.
        Ok(report(&evidence, &mut volume))
    })();
    // Shut down whatever the proof reached.
    let shut_down = controller.shut_down();
    let passed = outcome?;
    shut_down?;
    Ok(passed)
}

fn extent(extent: Extent) -> (u64, u64) {
    (extent.first, extent.last)
}

/// BSP only, interrupts disabled, after the APs park.
pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    nvme_driver_smoke::session(hhdm, entries, prove).is_some_and(|(passed, _)| passed)
}

fn report(evidence: &Evidence, volume: &mut Volume<'_>) -> bool {
    let (record, (a_first, a_last), (b_first, b_last)) = (
        extent(evidence.layout.record),
        extent(evidence.layout.slots[0]),
        extent(evidence.layout.slots[1]),
    );
    serial::write_fmt(format_args!(
        "WOLFOS_BOOT_VOLUME_LAYOUT block_bytes={} blocks={} record={}-{} a={}-{} b={}-{}",
        evidence.block_bytes, evidence.blocks, record.0, record.1, a_first, a_last, b_first, b_last,
    ));
    match evidence.layout.data {
        Some(data) => serial::write_fmt(format_args!(" data={}-{}\n", data.first, data.last)),
        None => serial::write_line(" data=none"),
    }
    let r = &evidence.record;
    let (a_state, a_tries) = state(r.slot(Slot::A).state);
    let (b_state, b_tries) = state(r.slot(Slot::B).state);
    serial::write_fmt(format_args!(
        "WOLFOS_BOOT_VOLUME_RECORD generation={} active={} floor={} loaded_from={} a={}:{}:{} b={}:{}:{}\n",
        r.generation,
        slot_name(r.active),
        r.floor,
        evidence.loaded_from,
        a_state,
        a_tries,
        r.slot(Slot::A).manifest.version,
        b_state,
        b_tries,
        r.slot(Slot::B).manifest.version,
    ));
    for (slot, read) in [Slot::A, Slot::B].into_iter().zip(evidence.slots.iter()) {
        match read {
            Ok(slot_evidence) => {
                let Ok(manifest) = SystemImageManifest::parse(&slot_evidence.signed.manifest)
                else {
                    serial::write_fmt(format_args!(
                        "WOLFOS_BOOT_VOLUME_SLOT slot={} manifest=invalid\n",
                        slot_name(slot)
                    ));
                    continue;
                };
                let mut digest = [0u8; 64];
                serial::write_fmt(format_args!(
                    "WOLFOS_BOOT_VOLUME_SLOT slot={} len={} sha256={} manifest_version={} key_id={}\n",
                    slot_name(slot),
                    slot_evidence.measured.len,
                    hex(&slot_evidence.measured.sha256, &mut digest),
                    manifest.version,
                    manifest.key_id,
                ));
            }
            Err(error) => serial::write_fmt(format_args!(
                "WOLFOS_BOOT_VOLUME_SLOT slot={} read_error={}\n",
                slot_name(slot),
                slot_error(*error),
            )),
        }
    }
    let unread = evidence
        .prepared
        .unread
        .iter()
        .filter(|u| u.is_some())
        .count();
    match evidence.prepared.decision {
        Decision::Recovery { refusals } => serial::write_fmt(format_args!(
            "WOLFOS_BOOT_VOLUME_OK decision=recovery refusals={},{} unread={} trusted_keys={} writes={} reads={}\n",
            refusal(refusals[0]),
            refusal(refusals[1]),
            unread,
            TRUSTED_IMAGE_KEYS.len(),
            evidence.writes_refused,
            evidence.reads,
        )),
        Decision::Boot { slot, .. } => serial::write_fmt(format_args!(
            "WOLFOS_BOOT_VOLUME_OK decision=boot slot={} unread={} trusted_keys={} writes={} reads={}\n",
            slot_name(slot),
            unread,
            TRUSTED_IMAGE_KEYS.len(),
            evidence.writes_refused,
            evidence.reads,
        )),
    }
    // What a person would read on the Recovery screen for this disk.
    if let Some(cause) = recovery::cause(&Ok(evidence.prepared)) {
        let mut say = PrefixedLines::<160, _>::new("WOLFOS_RECOVERY_SAY ", |text| {
            serial::write_fmt(format_args!("{text}"));
        });
        let explained = recovery::explain(&cause, TRUSTED_IMAGE_KEYS.len(), &mut say);
        if explained.is_err() || !say.finished() {
            serial::write_line("WOLFOS_RECOVERY_SAY_ERROR reason=explain");
            return false;
        }
        serial::write_fmt(format_args!("WOLFOS_RECOVERY_SAY_END lines={}\n", say.lines));
        static mut DATA_VOLUME: Option<DataVolume> = None;
        // SAFETY: the boot CPU alone reports, and only once: nothing else
        // refers to the volume while the console runs.
        let data = unsafe { &mut *(&raw mut DATA_VOLUME) };
        let mut files = DataFiles::new(volume, evidence.layout.data, data);
        let passed = console(Console::new(cause, TRUSTED_IMAGE_KEYS.len()), &mut files);
        let (reads, refused) = files.counts();
        serial::write_fmt(format_args!(
            "WOLFOS_RECOVERY_DATA reads={reads} writes_refused={refused} volume_writes_refused={}\n",
            volume.writes_refused,
        ));
        return passed && refused == 0 && volume.writes_refused == 0;
    }
    true
}

/// Polls without input before the console gives up. QEMU's own timeout in
/// the validator is the real bound; this only keeps a run without input
/// from spinning forever.
const IDLE_POLLS: u64 = 2_000_000_000;

/// A line longer than the console accepts, so an overlong typed line gets
/// the console's own "too long" answer.
const OVERLONG: &str = match core::str::from_utf8(&[b'x'; MAX_LINE + 1]) {
    Ok(text) => text,
    Err(_) => "",
};

/// The Recovery console on COM1, polled on the BSP.
fn console(mut console: Console, files: &mut dyn UserFiles) -> bool {
    serial::write_line("WOLFOS_RECOVERY_CONSOLE_READY input=COM1");
    let mut input = LineInput::<{ MAX_LINE + 1 }>::new();
    let mut idle = 0u64;
    loop {
        let Some(byte) = serial::read_byte_nonblocking() else {
            idle += 1;
            if idle == IDLE_POLLS {
                serial::write_line("WOLFOS_RECOVERY_CONSOLE_ERROR reason=input_timeout");
                return false;
            }
            core::hint::spin_loop();
            continue;
        };
        idle = 0;
        let Some(line) = input.push(byte) else {
            continue;
        };
        let text = match line {
            Line::Text(text) => {
                serial::write_fmt(format_args!("WOLFOS_RECOVERY_IN {text}\n"));
                text
            }
            Line::TooLong => {
                serial::write_line("WOLFOS_RECOVERY_IN too_long=1");
                OVERLONG
            }
            // No command contains such bytes: the console answers it as an
            // unknown command.
            Line::NotAscii => {
                serial::write_line("WOLFOS_RECOVERY_IN not_ascii=1");
                "?"
            }
        };
        let mut out = PrefixedLines::<MAX_OUTPUT_LINE, _>::new("WOLFOS_RECOVERY_OUT ", |text| {
            serial::write_fmt(format_args!("{text}"));
        });
        let reply = console.handle_with(text, &mut out, Some(&mut *files));
        if !out.finished() {
            serial::write_line("WOLFOS_RECOVERY_CONSOLE_ERROR reason=output");
            return false;
        }
        let lines = out.lines;
        match reply {
            Err(_) => {
                serial::write_line("WOLFOS_RECOVERY_CONSOLE_ERROR reason=output");
                return false;
            }
            Ok(Reply::Said) => {
                serial::write_fmt(format_args!("WOLFOS_RECOVERY_OUT_END lines={lines}\n"));
            }
            Ok(Reply::Act(act)) => {
                serial::write_fmt(format_args!(
                    "WOLFOS_RECOVERY_ACT act={}\n",
                    match act {
                        Act::Retry => "retry",
                        Act::Reboot => "reboot",
                        Act::PowerOff => "power_off",
                    }
                ));
                return true;
            }
        }
    }
}
