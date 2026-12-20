//! Boot-time automatic driver selection over every discovered PCI function.
//!
//! Each function goes through the one admission pipeline with what
//! production has today. The pass reads configuration space only, and it
//! checks that it left every function's COMMAND register as it found it.
//! A function that is admitted would be a broken invariant here, because
//! production has no reviewed keys, package source, provisioned release
//! store or live isolation evidence: the pass reports it as an error and
//! gives the resources back.

use crate::driver_security::driver_admission::Registries;
use crate::driver_security::driver_admission::{self, AdmissionStage, AdmissionTally, Candidate};
use crate::driver_security::{PciIdentity, PciLocation, ResourceLedger, native_binding_available};
use crate::{pci, serial};

const MAX_LOGGED: u32 = 20;
const LEDGER_SLOTS: usize = 32;

/// One admission pass: every function it is given goes through the one
/// admission pipeline, and nothing it admits is kept.
struct Pass {
    registries: Registries<'static>,
    ledger: ResourceLedger<LEDGER_SLOTS>,
    tally: AdmissionTally,
    command_changed: u32,
    withdraw_failed: u32,
}

impl Pass {
    fn new() -> Self {
        Self {
            registries: Registries::production(),
            ledger: ResourceLedger::<LEDGER_SLOTS>::new(),
            tally: AdmissionTally::default(),
            command_changed: 0,
            withdraw_failed: 0,
        }
    }

    /// Admit one function. `command` reads its COMMAND register; it is
    /// read before and after, and any change is counted.
    fn admit(&mut self, location: PciLocation, hardware: PciIdentity, mut command: impl FnMut() -> u16) {
        let before = command();
        let candidate = Candidate { location, hardware };
        let outcome = driver_admission::admit_discovered(candidate, &mut self.ledger);
        self.tally.record(&outcome);
        if command() != before {
            self.command_changed += 1;
        }
        if self.tally.functions <= MAX_LOGGED {
            let (decision, stage) = match &outcome {
                Ok(_) => ("admitted", "none"),
                Err(refusal) => ("refused", refusal.stage.name()),
            };
            serial::write_fmt(format_args!(
                "WOLFOS_DRIVER_ADMISSION bdf={} id={:04x}:{:04x} subsys={:04x}:{:04x} rev=0x{:02x} class={:02x}.{:02x}.{:02x} decision={} stage={}\n",
                Bdf(location),
                hardware.vendor_id,
                hardware.device_id,
                hardware.subsystem_vendor_id,
                hardware.subsystem_device_id,
                hardware.revision,
                hardware.class,
                hardware.subclass,
                hardware.programming_interface,
                decision,
                stage,
            ));
        }
        if let Ok(admission) = outcome {
            // Name exactly what was admitted, from the sealed admission and
            // its verified package, so the broken invariant can be traced.
            let sealed = admission.admission();
            let driver = sealed.driver();
            serial::write_fmt(format_args!(
                "WOLFOS_DRIVER_ADMISSION_ERROR unexpected_admission bdf={} driver={:#x} release={} abi={} image_bytes={}\n",
                Bdf(sealed.location()),
                driver.driver_id(),
                driver.release_sequence(),
                driver.abi_version(),
                admission.package().image().len(),
            ));
            if admission.withdraw(&mut self.ledger).is_err() {
                self.withdraw_failed += 1;
            }
        }
    }

    /// Every function refused, none bound, no COMMAND register changed,
    /// every withdrawal clean and native binding off.
    fn clean(&self) -> bool {
        self.tally.bound == 0
            && self.tally.refused_total() == self.tally.functions
            && self.command_changed == 0
            && self.withdraw_failed == 0
            && !native_binding_available()
    }
}

/// A location as the admission lines print it: `bb:dd.f` on segment 0,
/// as it always has, and `ssss:bb:dd.f` on any other segment.
struct Bdf(PciLocation);

impl core::fmt::Display for Bdf {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let PciLocation { segment, bus, device, function } = self.0;
        if segment != 0 {
            write!(f, "{segment:04x}:")?;
        }
        write!(f, "{bus:02x}:{device:02x}.{function}")
    }
}

/// Admit every function on segment 0 through legacy configuration access.
pub fn run() -> bool {
    let mut pass = Pass::new();
    pci::for_each_function(|address| {
        let location = PciLocation { segment: 0, bus: address.bus, device: address.device, function: address.function };
        pass.admit(location, pci::function_identity(address), || pci::command_register(address));
    });
    let tally = &pass.tally;
    let registries = &pass.registries;
    let command_changed = pass.command_changed;
    let refused = |stage: AdmissionStage| tally.refused[stage.index()];
    let ok = tally.functions > 0 && pass.clean();
    serial::write_fmt(format_args!(
        "WOLFOS_DRIVER_ADMISSION_{} functions={} admitted={} refused={} registry={} package={} abi={} integrity={} signature={} isolation={} resources={} release={} trusted_drivers={} trusted_keys={} command_changed={} native_binding={}\n",
        if ok { "OK" } else { "FAILED" },
        tally.functions,
        tally.bound,
        tally.refused_total(),
        refused(AdmissionStage::Registry),
        refused(AdmissionStage::Package),
        refused(AdmissionStage::Abi),
        refused(AdmissionStage::Integrity),
        refused(AdmissionStage::Signature),
        refused(AdmissionStage::Isolation),
        refused(AdmissionStage::Resources),
        refused(AdmissionStage::Release),
        registries.driver_count(),
        registries.key_count(),
        command_changed,
        u8::from(native_binding_available()),
    ));
    ok
}

/// Admit every function on the segments other than 0 that the ECAM walk
/// found (ADR-0321). Legacy configuration access cannot reach them, so
/// their identity comes from the walk and their COMMAND register is read
/// through `command`. A platform with one segment admits nothing here.
pub fn run_segments(
    functions: impl IntoIterator<Item = (PciLocation, PciIdentity)>,
    mut command: impl FnMut(PciLocation) -> Option<u16>,
) -> bool {
    let mut pass = Pass::new();
    let mut unreadable = 0u32;
    for (location, hardware) in functions {
        let mut read = || match command(location) {
            Some(value) => value,
            None => {
                unreadable += 1;
                u16::MAX
            }
        };
        pass.admit(location, hardware, &mut read);
    }
    let ok = pass.clean() && unreadable == 0;
    serial::write_fmt(format_args!(
        "WOLFOS_DRIVER_ADMISSION_SEGMENTS status={} functions={} admitted={} refused={} command_changed={} command_unreadable={unreadable} native_binding={}\n",
        if ok { "ok" } else { "failed" },
        pass.tally.functions,
        pass.tally.bound,
        pass.tally.refused_total(),
        pass.command_changed,
        u8::from(native_binding_available()),
    ));
    ok
}
