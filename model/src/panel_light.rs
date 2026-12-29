//! The light of a laptop's own screen (ADR-0498): how bright it can be, as
//! its firmware says, and which of that is wanted now.
//!
//! The firmware names its levels and sets them; nothing else than one of them
//! is ever asked for. As long as nobody chose a level and the firmware does
//! not say which one there is, the light is left alone: it could not be put
//! back.

use crate::aml_vm::{Host, Id, ROOT, Space, Vm};
use crate::power_policy::Light;

/// Failures in a row after which the firmware is not asked any more.
const TRIES: u8 = 3;
/// What a key changes, in percent.
const STEP: u8 = 10;

/// How bright the screen is while it is used, and what a key makes of it, in
/// percent.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Now {
    pub level: u8,
    pub darker: u8,
    pub brighter: u8,
}

impl Now {
    /// Brighter with +1, darker with -1.
    pub fn stepped(self, step: i8) -> u8 {
        if step < 0 { self.darker } else { self.brighter }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Panel {
    /// The output device in the tables, 0 for none.
    id: Id,
    /// Bit n: n percent is a level.
    levels: u128,
    /// The level when it was found, if the firmware says.
    own: Option<u8>,
    /// The level there is now.
    shown: Option<u8>,
    failed: u8,
}

impl Panel {
    pub const NEW: Self = Self { id: 0, levels: 0, own: None, shown: None, failed: 0 };

    /// Look for it in the tables. True if there is one.
    pub fn find<const N: usize, const B: usize, const C: usize>(&mut self, vm: &mut Vm<'_, N, B, C>, host: &mut dyn Host) -> bool {
        *self = Self::NEW;
        for id in vm.ids() {
            if !vm.is_device(id) || vm.child(id, b"_BCL").is_none() || vm.child(id, b"_BCM").is_none() || !adapter_is_there(vm, host, id) {
                continue;
            }
            let levels = levels(vm, host, id);
            if (levels & !1).count_ones() < 2 {
                continue;
            }
            // From now on the system sets the level, not the firmware when
            // the charger is plugged in; keys are only told of.
            let adapter = vm.parent(id);
            if vm.child(adapter, b"_DOS").is_some() {
                let _ = vm.evaluate(host, adapter, b"_DOS", &[1 << 2]);
            }
            (self.id, self.levels) = (id, levels);
            self.own = self.asked(vm, host);
            self.shown = self.own;
            return true;
        }
        false
    }

    pub const fn id(&self) -> Id {
        self.id
    }

    /// How many levels there are, and the lowest and the highest that light.
    pub fn range(&self) -> Option<(u32, u8, u8)> {
        let lit = self.levels & !1;
        (self.id != 0).then(|| (self.levels.count_ones(), lit.trailing_zeros() as u8, 127 - lit.leading_zeros() as u8))
    }

    /// The level there is, if the firmware knows it and it is one.
    fn asked<const N: usize, const B: usize, const C: usize>(&self, vm: &mut Vm<'_, N, B, C>, host: &mut dyn Host) -> Option<u8> {
        vm.child(self.id, b"_BQC")?;
        let level = vm.number(host, self.id, b"_BQC", &[]).ok()?;
        u8::try_from(level).ok().filter(|&level| level <= 100 && self.levels >> level & 1 != 0)
    }

    /// The level nearest to `percent` that lights the screen; the brighter
    /// of two.
    fn nearest(&self, percent: u8) -> u8 {
        (1..=100u8).filter(|&level| self.levels >> level & 1 != 0).min_by_key(|&level| (level.abs_diff(percent), 100 - level)).unwrap_or(100)
    }

    /// How bright the screen is while it is used: the level nearest to what
    /// was `chosen` in percent, or with 0 its own. `None` if nobody knows.
    pub fn level(&self, chosen: u8) -> Option<u8> {
        if self.id == 0 {
            return None;
        }
        if chosen != 0 { Some(self.nearest(chosen)) } else { self.own }
    }

    /// The same, or the highest level if nobody knows, and those about ten
    /// percent from it: another one wherever there is one.
    pub fn now(&self, chosen: u8) -> Option<Now> {
        let level = self.level(chosen).or_else(|| Some(self.range()?.2))?;
        let is = |level: &u8| self.levels >> *level & 1 != 0;
        let far = STEP.min(level);
        let darker = (1..level).rev().filter(is).min_by_key(|other| other.abs_diff(level - far)).unwrap_or(level);
        let brighter = (level + 1..=100).filter(is).min_by_key(|other| other.abs_diff(level + STEP)).unwrap_or(level);
        Some(Now { level, darker, brighter })
    }

    /// The machine slept: whatever the level is, it has to be set again.
    pub fn woken(&mut self) {
        self.shown = None;
    }

    /// Have it as it is wanted. The level that was set, if it was another.
    pub fn show<const N: usize, const B: usize, const C: usize>(
        &mut self,
        vm: &mut Vm<'_, N, B, C>,
        host: &mut dyn Host,
        chosen: u8,
        light: Light,
    ) -> Option<u8> {
        let level = self.level(chosen)?;
        let wanted = match light {
            Light::On => level,
            Light::Dim => self.nearest(level / 2).min(level),
            Light::Dark => self.levels.trailing_zeros() as u8,
        };
        if self.shown == Some(wanted) || self.failed >= TRIES {
            return None;
        }
        if vm.evaluate(host, self.id, b"_BCM", &[wanted.into()]).is_err() {
            self.failed += 1;
            return None;
        }
        self.failed = 0;
        self.shown = Some(wanted);
        self.shown
    }

    /// Whether the firmware failed so often that it is left alone.
    pub fn given_up(&self) -> bool {
        self.failed >= TRIES
    }
}

/// The levels `_BCL` names, in percent. The first two of them are those for
/// a machine with and without a charger, and are among the others.
fn levels<const N: usize, const B: usize, const C: usize>(vm: &mut Vm<'_, N, B, C>, host: &mut dyn Host, id: Id) -> u128 {
    let Ok(list) = vm.evaluate(host, id, b"_BCL", &[]) else { return 0 };
    let count = vm.elements(list).unwrap_or(0);
    let mut levels = 0;
    for n in 0..count.min(256) {
        if let Ok(crate::aml_vm::Value::Int(level @ 0..=100)) = vm.element(host, list, n) {
            levels |= 1 << level;
        }
    }
    levels
}

/// Tables name the adapters of every machine of a series. One that would be
/// on the first PCI bus and is not there has no screen.
fn adapter_is_there<const N: usize, const B: usize, const C: usize>(vm: &mut Vm<'_, N, B, C>, host: &mut dyn Host, output: Id) -> bool {
    let adapter = vm.parent(output);
    let bridge = vm.parent(adapter);
    if adapter == ROOT || bridge == ROOT || !vm.is_device(bridge) || !(vm.is(host, bridge, b"PNP0A03") || vm.is(host, bridge, b"PNP0A08")) {
        return true;
    }
    let Ok(at) = vm.number(host, adapter, b"_ADR", &[]) else { return true };
    let (device, function) = ((at >> 16) as u8, at as u8);
    if at >> 16 > 31 || at & 0xffff > 7 {
        return false;
    }
    host.read(Space::Pci { bus: 0, device, function }, 0, 2).is_ok_and(|vendor| vendor != 0xffff)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aml_vm::{Done, Error};
    use std::{boxed::Box, vec::Vec};

    type Tables = Vm<'static, 256, 8192, 256>;

    /// The laptop's table, whose screen says at port 0x5e9 how bright it is,
    /// and an adapter at 00:02.0 with a screen, there or not.
    struct Laptop { said: Vec<u8>, refuses: bool, there: bool }

    impl Host for Laptop {
        fn read(&mut self, space: Space, at: u64, bytes: u8) -> Done<u64> {
            match space {
                Space::Pci { bus: 0, device: 2, function: 0 } if (at, bytes) == (0, 2) => Ok(if self.there { 0x8086 } else { 0xffff }),
                Space::Io => Ok(0),
                _ => Err(Error::Denied),
            }
        }
        fn write(&mut self, space: Space, at: u64, bytes: u8, value: u64) -> Done<()> {
            assert_eq!((space, at, bytes), (Space::Io, 0x5e9, 1));
            if self.refuses { return Err(Error::Denied); }
            self.said.push(value as u8);
            Ok(())
        }
        fn wait(&mut self, _: u64) {}
        fn clock(&mut self) -> u64 { 0 }
    }

    fn machine(name: &str) -> (Box<Tables>, Laptop, Panel) {
        let text: Vec<u8> = name.bytes().filter(u8::is_ascii_hexdigit).collect();
        let digit = |byte: u8| (byte as char).to_digit(16).unwrap() as u8;
        let table: &'static [u8] = Box::leak(text.chunks(2).map(|pair| digit(pair[0]) << 4 | digit(pair[1])).collect::<Vec<u8>>().into_boxed_slice());
        let mut host = Laptop { said: Vec::new(), refuses: false, there: true };
        let mut vm: Box<Tables> = Box::new(Tables::EMPTY);
        vm.start(2).unwrap();
        vm.load(&mut host, &table[36..]).unwrap();
        assert_eq!((vm.loaded().left_out, vm.loaded().first), (0, None));
        (vm, host, Panel::NEW)
    }
    const LAPTOP: &str = include_str!("../../scripts/acpi/laptop.aml.hex");
    const PANELS: &str = include_str!("../../scripts/acpi/panels.aml.hex");

    #[test]
    fn the_light_goes_down_with_the_screen_and_back() {
        let (mut vm, mut host, mut panel) = machine(LAPTOP);
        assert!(panel.find(&mut vm, &mut host));
        assert_eq!((panel.range(), panel.level(0), panel.level(55), panel.level(1)), (Some((8, 5, 100)), Some(80), Some(60), Some(5)));
        let mut show = |panel: &mut Panel, chosen, light| panel.show(&mut vm, &mut host, chosen, light);
        // As it is: nothing to set.
        assert_eq!(show(&mut panel, 0, Light::On), None);
        for (chosen, light, level) in [
            (0, Light::Dim, Some(40)), (0, Light::Dark, Some(5)), (0, Light::Dark, None), (0, Light::On, Some(80)),
            (55, Light::On, Some(60)), (10, Light::On, Some(10)), (10, Light::Dim, Some(5)), (10, Light::Dark, None), (100, Light::On, Some(100)),
        ] {
            assert_eq!(show(&mut panel, chosen, light), level, "{chosen} {light:?}");
        }
        panel.woken();
        assert_eq!((show(&mut panel, 100, Light::On), show(&mut panel, 100, Light::On)), (Some(100), None));
        assert_eq!(host.said, [40, 5, 80, 60, 10, 5, 100, 100]);
    }

    #[test]
    fn firmware_that_fails_is_left_alone() {
        let (mut vm, mut host, mut panel) = machine(LAPTOP);
        panel.find(&mut vm, &mut host);
        host.refuses = true;
        for n in 0..5 {
            assert_eq!(panel.given_up(), n >= 3);
            assert_eq!(panel.show(&mut vm, &mut host, 30, Light::On), None);
        }
        host.refuses = false;
        assert_eq!((panel.show(&mut vm, &mut host, 30, Light::On), host.said.len()), (None, 0));
    }

    #[test]
    fn only_a_screen_that_is_there_and_has_levels_is_one() {
        // One without levels, one of an adapter that may not be there, and
        // one that does not say how bright it is.
        let (mut vm, mut host, mut panel) = machine(PANELS);
        assert!(panel.find(&mut vm, &mut host));
        assert_eq!((vm.name(panel.id()), panel.range(), panel.level(0)), (*b"LCD1", Some((3, 20, 100)), Some(100)));
        host.there = false;
        assert!(panel.find(&mut vm, &mut host));
        assert_eq!((vm.name(panel.id()), panel.level(0)), (*b"LCD2", None));
        // What it was is not known, so it is not touched before one is chosen.
        assert_eq!((panel.show(&mut vm, &mut host, 0, Light::Dark), panel.show(&mut vm, &mut host, 0, Light::On)), (None, None));
        assert_eq!((panel.show(&mut vm, &mut host, 70, Light::On), panel.show(&mut vm, &mut host, 70, Light::Dark)), (Some(75), Some(0)));
        assert_eq!(panel.show(&mut vm, &mut host, 1, Light::On), Some(25));
        assert_eq!((Panel::NEW.range(), Panel::NEW.level(50)), (None, None));
    }

    #[test]
    fn a_key_goes_about_ten_percent_and_always_somewhere() {
        let now = |levels: &[u8], own| Panel { id: 1, levels: levels.iter().fold(0, |all, level| all | 1 << level), own: Some(own), ..Panel::NEW }.now(0).unwrap();
        let all: Vec<u8> = (0..=100).collect();
        for (levels, level, darker, brighter) in [
            (&all[..], 50, 40, 60), (&all, 5, 1, 15), (&all, 1, 1, 11), (&all, 95, 85, 100), (&all, 100, 90, 100),
            (&[5, 10, 25, 40, 60, 80, 90, 100], 60, 40, 80), (&[5, 10, 25, 40, 60, 80, 90, 100], 80, 60, 90), (&[0, 50, 100], 50, 50, 100),
        ] {
            assert_eq!(now(levels, level), Now { level, darker, brighter }, "{level} of {levels:?}");
        }
        assert_eq!((Panel::NEW.now(50), Now { level: 1, darker: 2, brighter: 3 }.stepped(-1)), (None, 2));
        assert_eq!(Panel { id: 1, levels: 1 << 20 | 1 << 70, ..Panel::NEW }.now(0).map(|now| now.level), Some(70));
    }
}
