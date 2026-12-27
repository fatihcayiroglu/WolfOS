//! The kernel's generator, seeded from the CPU (ADR-0223, ADR-0224).
use crate::{entropy, serial};

/// The kernel's generator, seeded from the CPU's RDSEED, or RDRAND where
/// RDSEED is missing or has no value, through the health checks in
/// `entropy`. The line counts the draws that came from the fallback.
pub fn seed() -> Result<entropy::Generator, &'static str> {
    let cpu = entropy::Cpu::detect().ok_or("entropy_unavailable")?;
    let instruction = cpu.instruction();
    let fallback = cpu.fallback().map_or("none", entropy::Instruction::name);
    let mut source = entropy::Checked::new(cpu);
    let mut random = entropy::Generator::new();
    random.seed_from(&mut source).map_err(|error| match error {
        entropy::Error::Unavailable => "entropy_source_ran_dry",
        _ => "entropy_source_failed",
    })?;
    serial::write_fmt(format_args!(
        "WOLFOS_ENTROPY source={} fallback={} self_test={} seeded_bits={} fallbacks={}\n",
        instruction.name(),
        fallback,
        entropy::SELF_TEST_DRAWS,
        random.credited(),
        source.source().fallbacks(),
    ));
    Ok(random)
}
