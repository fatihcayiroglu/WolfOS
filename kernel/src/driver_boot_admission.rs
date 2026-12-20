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
use crate::driver_security::{PciLocation, ResourceLedger, native_binding_available};
use crate::{pci, serial};

const MAX_LOGGED: u32 = 20;
const LEDGER_SLOTS: usize = 32;

pub fn run() -> bool {
    let registries = Registries::production();
    let mut ledger = ResourceLedger::<LEDGER_SLOTS>::new();
    let mut tally = AdmissionTally::default();
    let mut command_changed = 0u32;
    let mut withdraw_failed = 0u32;
    pci::for_each_function(|address| {
        let before = pci::command_register(address);
        let hardware = pci::function_identity(address);
        let candidate = Candidate {
            location: PciLocation {
                segment: 0,
                bus: address.bus,
                device: address.device,
                function: address.function,
            },
            hardware,
        };
        let outcome = driver_admission::admit_discovered(candidate, &mut ledger);
        tally.record(&outcome);
        if pci::command_register(address) != before {
            command_changed += 1;
        }
        if tally.functions <= MAX_LOGGED {
            let (decision, stage) = match &outcome {
                Ok(_) => ("admitted", "none"),
                Err(refusal) => ("refused", refusal.stage.name()),
            };
            serial::write_fmt(format_args!(
                "WOLFOS_DRIVER_ADMISSION bdf={:02x}:{:02x}.{} id={:04x}:{:04x} subsys={:04x}:{:04x} rev=0x{:02x} class={:02x}.{:02x}.{:02x} decision={} stage={}\n",
                address.bus,
                address.device,
                address.function,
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
            let location = sealed.location();
            serial::write_fmt(format_args!(
                "WOLFOS_DRIVER_ADMISSION_ERROR unexpected_admission bdf={:02x}:{:02x}.{} driver={:#x} release={} abi={} image_bytes={}\n",
                location.bus,
                location.device,
                location.function,
                driver.driver_id(),
                driver.release_sequence(),
                driver.abi_version(),
                admission.package().image().len(),
            ));
            if admission.withdraw(&mut ledger).is_err() {
                withdraw_failed += 1;
            }
        }
    });

    let refused = |stage: AdmissionStage| tally.refused[stage.index()];
    let ok = tally.functions > 0
        && tally.bound == 0
        && tally.refused_total() == tally.functions
        && command_changed == 0
        && withdraw_failed == 0
        && !native_binding_available();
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
