//! WolfOS Recovery: what the person at the machine is told, and what they
//! may do, when no system slot may start.
//!
//! `explain` turns the boot decision's reasons into plain sentences: one
//! for the volume, or one per slot, and a line when this build has no
//! trusted image keys at all. `Console` reads typed lines and answers with
//! text or with one of four acts for the caller: retry the decision,
//! reboot, power off. Nothing here can start an image the boot decision
//! refused, mark a slot good, or change the record: Recovery offers no
//! way around the signature check or the anti-rollback floor.
//!
//! No allocation; output goes to any `core::fmt::Write`.
#![cfg_attr(not(test), allow(dead_code))]

#[cfg(test)]
#[path = "boot_image_check.rs"]
mod boot_image_check;
#[cfg(test)]
#[path = "boot_slots.rs"]
mod boot_slots;
#[cfg(test)]
#[path = "boot_volume.rs"]
mod boot_volume;

use core::fmt::{self, Write};

use crate::boot_slots::{Decision, Refusal};
use crate::boot_volume::{GptError, Prepared, SlotReadError, VolumeError};

/// Why Recovery was entered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Volume(VolumeError),
    Slots {
        refusals: [Refusal; 2],
        unread: [Option<SlotReadError>; 2],
    },
}

/// The cause, if the outcome of `boot_volume::prepare_boot` starts nothing.
pub fn cause(outcome: &Result<Prepared, VolumeError>) -> Option<Cause> {
    match outcome {
        Err(error) => Some(Cause::Volume(*error)),
        Ok(Prepared {
            decision: Decision::Recovery { refusals },
            unread,
            ..
        }) => Some(Cause::Slots {
            refusals: *refusals,
            unread: *unread,
        }),
        Ok(_) => None,
    }
}

const fn gpt(error: GptError) -> &'static str {
    match error {
        GptError::Io => "could not be read",
        GptError::BlockSize => "uses an unsupported block size",
        GptError::ProtectiveMbr => "has no protective MBR",
        GptError::Signature => "is missing",
        GptError::Revision => "has an unsupported revision",
        GptError::HeaderSize => "has an invalid header size",
        GptError::HeaderCrc => "is damaged (header checksum)",
        GptError::Location => "is at the wrong place on the disk",
        GptError::Bounds => "describes areas outside the disk",
        GptError::EntryShape => "has an unsupported entry layout",
        GptError::EntriesCrc => "is damaged (partition list checksum)",
    }
}

const fn read_error(error: SlotReadError) -> &'static str {
    match error {
        SlotReadError::Io => "the disk returned a read error",
        SlotReadError::Magic => "it holds no WolfOS system image",
        SlotReadError::Format => "its image format is not supported",
        SlotReadError::Padding => "its header is damaged",
        SlotReadError::TooLong => "its header claims more data than the slot holds",
    }
}

const fn refusal(refusal: Refusal) -> &'static str {
    match refusal {
        Refusal::Empty => "holds no system",
        Refusal::Bad => "was marked bad after it failed to start or verify",
        Refusal::OutOfTries => "is an update that did not confirm within its tries",
        Refusal::BelowFloor => "is older than the installed security version (rollback refused)",
        Refusal::ImageRejected => {
            "is not signed by a trusted key or does not match its boot record"
        }
        Refusal::RecordExhausted => "cannot be started because the boot record is worn out",
    }
}

/// Plain sentences for the screen and the serial console, one per line.
pub fn explain(cause: &Cause, trusted_keys: usize, out: &mut impl Write) -> fmt::Result {
    writeln!(out, "WolfOS Recovery: no system was started.")?;
    match cause {
        Cause::Volume(VolumeError::NoGpt { primary, backup }) => writeln!(
            out,
            "The boot disk's partition table {}, and its backup copy {}.",
            gpt(*primary),
            gpt(*backup)
        )?,
        Cause::Volume(error) => writeln!(
            out,
            "{}",
            match error {
                VolumeError::PartitionMissing =>
                    "The disk has no complete set of WolfOS partitions.",
                VolumeError::PartitionDuplicate => {
                    "The disk has more than one partition for the same WolfOS role."
                }
                VolumeError::PartitionBounds => {
                    "A WolfOS partition lies outside the disk's usable area."
                }
                VolumeError::PartitionOverlap => "Two WolfOS partitions overlap.",
                VolumeError::RecordTooSmall => "The boot record partition is too small.",
                VolumeError::RecordIo => "The boot record could not be read.",
                VolumeError::NoRecord => "Both copies of the boot record are damaged.",
                VolumeError::RecordWrite => {
                    "The boot record could not be updated, so nothing was started."
                }
                VolumeError::Scratch | VolumeError::NoGpt { .. } => {
                    "The boot disk could not be read."
                }
            }
        )?,
        Cause::Slots { refusals, unread } => {
            for (index, name) in ["A", "B"].iter().enumerate() {
                match (refusals[index], unread[index]) {
                    (Refusal::ImageRejected, Some(error)) => writeln!(
                        out,
                        "System slot {name} could not be checked: {}.",
                        read_error(error)
                    )?,
                    (why, _) => writeln!(out, "System slot {name} {}.", refusal(why))?,
                }
            }
        }
    }
    if trusted_keys == 0 {
        writeln!(
            out,
            "This build has no trusted system image keys, so no system image can start."
        )?;
    }
    writeln!(out, "Type help to see what you can do.")
}

pub const MAX_LINE: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Run the boot decision again, for example after reconnecting a disk.
    Retry,
    Reboot,
    PowerOff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    /// Text was written; keep reading.
    Said,
    Act(Act),
}

/// Typed-line handling for the Recovery console. `power off` and `reboot`
/// ask to be typed twice in a row, so one stray line never stops the
/// machine.
pub struct Console {
    cause: Cause,
    trusted_keys: usize,
    pending: Option<Act>,
}

impl Console {
    pub const fn new(cause: Cause, trusted_keys: usize) -> Self {
        Self {
            cause,
            trusted_keys,
            pending: None,
        }
    }

    pub fn handle(&mut self, line: &str, out: &mut impl Write) -> Result<Reply, fmt::Error> {
        let pending = self.pending.take();
        let line = line.trim();
        if line.len() > MAX_LINE {
            writeln!(out, "That line is too long. Type help to see the commands.")?;
            return Ok(Reply::Said);
        }
        let mut words = line.split_ascii_whitespace();
        let (first, second, rest) = (words.next(), words.next(), words.next());
        if rest.is_some() {
            writeln!(out, "Unknown command. Type help to see the commands.")?;
            return Ok(Reply::Said);
        }
        let is =
            |word: Option<&str>, want: &str| word.is_some_and(|w| w.eq_ignore_ascii_case(want));
        let act = match (first, second) {
            (None, None) => return Ok(Reply::Said),
            _ if is(first, "help") && second.is_none() => {
                writeln!(out, "status    say again why no system started")?;
                writeln!(out, "retry     check the disk and the system slots again")?;
                writeln!(out, "reboot    restart the machine (type it twice)")?;
                writeln!(out, "power off turn the machine off (type it twice)")?;
                return Ok(Reply::Said);
            }
            _ if is(first, "status") && second.is_none() => {
                explain(&self.cause, self.trusted_keys, out)?;
                return Ok(Reply::Said);
            }
            _ if is(first, "retry") && second.is_none() => return Ok(Reply::Act(Act::Retry)),
            _ if is(first, "reboot") && second.is_none() => Act::Reboot,
            _ if is(first, "power") && is(second, "off") => Act::PowerOff,
            _ if is(first, "poweroff") && second.is_none() => Act::PowerOff,
            _ => {
                writeln!(out, "Unknown command. Type help to see the commands.")?;
                return Ok(Reply::Said);
            }
        };
        if pending == Some(act) {
            return Ok(Reply::Act(act));
        }
        self.pending = Some(act);
        writeln!(
            out,
            "Type {} again to confirm.",
            if act == Act::Reboot {
                "reboot"
            } else {
                "power off"
            }
        )?;
        Ok(Reply::Said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boot_slots::{Decision, Slot};
    use crate::boot_volume::{Extent, Layout};

    struct Text(String);

    impl Write for Text {
        fn write_str(&mut self, s: &str) -> fmt::Result {
            self.0.push_str(s);
            Ok(())
        }
    }

    fn text(cause: &Cause, keys: usize) -> String {
        let mut out = Text(String::new());
        explain(cause, keys, &mut out).unwrap();
        out.0
    }

    const LAYOUT: Layout = Layout {
        record: Extent {
            first: 40,
            last: 41,
        },
        slots: [
            Extent {
                first: 64,
                last: 127,
            },
            Extent {
                first: 128,
                last: 191,
            },
        ],
    };

    fn prepared(decision: Decision, unread: [Option<SlotReadError>; 2]) -> Prepared {
        Prepared {
            layout: LAYOUT,
            decision,
            unread,
        }
    }

    #[test]
    fn a_boot_needs_no_recovery() {
        let boot = Decision::Boot {
            slot: Slot::A,
            record: None,
            fallback_from: None,
        };
        assert_eq!(cause(&Ok(prepared(boot, [None, None]))), None);
    }

    #[test]
    fn the_keyless_build_on_two_unsigned_images_says_why() {
        let outcome = Ok(prepared(
            Decision::Recovery {
                refusals: [Refusal::ImageRejected; 2],
            },
            [None, None],
        ));
        let cause = cause(&outcome).unwrap();
        assert_eq!(
            text(&cause, 0),
            "WolfOS Recovery: no system was started.\n\
             System slot A is not signed by a trusted key or does not match its boot record.\n\
             System slot B is not signed by a trusted key or does not match its boot record.\n\
             This build has no trusted system image keys, so no system image can start.\n\
             Type help to see what you can do.\n"
        );
        assert!(!text(&cause, 1).contains("no trusted system image keys"));
    }

    #[test]
    fn each_slot_gets_its_own_reason_and_read_errors_are_named() {
        let cause = Cause::Slots {
            refusals: [Refusal::BelowFloor, Refusal::ImageRejected],
            unread: [None, Some(SlotReadError::Io)],
        };
        let said = text(&cause, 1);
        assert!(said.contains("System slot A is older than the installed security version"));
        assert!(
            said.contains("System slot B could not be checked: the disk returned a read error.")
        );
        let cause = Cause::Slots {
            refusals: [Refusal::Empty, Refusal::OutOfTries],
            unread: [None, None],
        };
        let said = text(&cause, 1);
        assert!(said.contains("System slot A holds no system."));
        assert!(said.contains("System slot B is an update that did not confirm"));
    }

    #[test]
    fn volume_errors_name_both_partition_tables() {
        let said = text(
            &cause(&Err(VolumeError::NoGpt {
                primary: GptError::HeaderCrc,
                backup: GptError::Signature,
            }))
            .unwrap(),
            0,
        );
        assert!(said.contains(
            "The boot disk's partition table is damaged (header checksum), and its backup copy is missing."
        ));
        assert!(
            text(&Cause::Volume(VolumeError::NoRecord), 1)
                .contains("Both copies of the boot record are damaged.")
        );
        assert!(text(&Cause::Volume(VolumeError::RecordWrite), 1).contains("nothing was started"));
    }

    fn console() -> Console {
        Console::new(
            Cause::Slots {
                refusals: [Refusal::ImageRejected; 2],
                unread: [None, None],
            },
            0,
        )
    }

    fn say(console: &mut Console, line: &str) -> (Reply, String) {
        let mut out = Text(String::new());
        let reply = console.handle(line, &mut out).unwrap();
        (reply, out.0)
    }

    #[test]
    fn help_status_and_retry() {
        let mut c = console();
        let (reply, said) = say(&mut c, "  HELP ");
        assert_eq!(reply, Reply::Said);
        assert!(said.contains("retry") && said.contains("power off"));
        let (_, said) = say(&mut c, "status");
        assert!(said.starts_with("WolfOS Recovery: no system was started."));
        assert_eq!(say(&mut c, "Retry").0, Reply::Act(Act::Retry));
        assert_eq!(say(&mut c, "").0, Reply::Said);
    }

    #[test]
    fn reboot_and_power_off_need_two_lines_in_a_row() {
        let mut c = console();
        let (reply, said) = say(&mut c, "reboot");
        assert_eq!(reply, Reply::Said);
        assert_eq!(said, "Type reboot again to confirm.\n");
        assert_eq!(say(&mut c, "reboot").0, Reply::Act(Act::Reboot));
        // Anything in between cancels the first one.
        assert_eq!(say(&mut c, "power off").0, Reply::Said);
        assert_eq!(say(&mut c, "status").0, Reply::Said);
        assert_eq!(say(&mut c, "power off").0, Reply::Said);
        assert_eq!(say(&mut c, "poweroff").0, Reply::Act(Act::PowerOff));
        // A different act does not confirm.
        assert_eq!(say(&mut c, "reboot").0, Reply::Said);
        assert_eq!(say(&mut c, "power off").0, Reply::Said);
        assert_eq!(say(&mut c, "power off").0, Reply::Act(Act::PowerOff));
    }

    #[test]
    fn nothing_typed_can_start_a_refused_slot() {
        let mut c = console();
        for line in [
            "boot a",
            "boot",
            "start b",
            "confirm a",
            "trust",
            "force",
            "reboot now",
            "power",
            "power off now",
            "retry a",
            "help me",
        ] {
            let (reply, said) = say(&mut c, line);
            assert_eq!(reply, Reply::Said, "{line}");
            assert!(said.starts_with("Unknown command."), "{line}");
        }
        let long = "x".repeat(MAX_LINE + 1);
        let (reply, said) = say(&mut c, &long);
        assert_eq!(reply, Reply::Said);
        assert!(said.starts_with("That line is too long."));
        // A refused line also cancels a pending confirmation.
        say(&mut c, "reboot");
        say(&mut c, "boot a");
        assert_eq!(say(&mut c, "reboot").0, Reply::Said);
    }
}
