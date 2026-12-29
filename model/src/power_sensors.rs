//! What the machine tells of its power and its temperature (ADR-0478):
//! batteries, the adapter, the lid, thermal zones and fans, found in the
//! firmware's tables and asked for one after another.
//!
//! What the firmware says is checked before it is shown. A battery that is
//! declared and not there, a value it does not know and one that makes no
//! sense are each nothing, never a number made up.

use crate::aml_vm::{Error, Host, Id, Value, Vm};

pub const BATTERIES: usize = 2;
pub const ZONES: usize = 6;
pub const FANS: usize = 4;
/// Things asked for in one round.
const ALL: usize = 2 + BATTERIES + ZONES + FANS;
/// Failures in a row after which something is not asked for any more.
const TRIES: u8 = 5;
/// `_BIF`, `_BIX` and `_BST` say this for what they do not know.
const UNKNOWN: u64 = 0xffff_ffff;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Flow {
    #[default]
    Idle,
    Charging,
    Discharging,
}

/// One battery. Charge is in mWh, or in mAh where `current` is set.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Battery {
    pub current: bool,
    pub design: Option<u32>,
    /// What it held when it was last full.
    pub full: Option<u32>,
    /// Below this the firmware calls it low.
    pub low: Option<u32>,
    pub cycles: Option<u32>,
    pub flow: Flow,
    /// The firmware says it is about to be empty.
    pub critical: bool,
    /// In mW or mA.
    pub rate: Option<u32>,
    pub remaining: Option<u32>,
    pub millivolts: Option<u32>,
}

impl Battery {
    /// What a full battery means: the last full charge, or the design.
    fn whole(&self) -> Option<u32> {
        self.full.filter(|&full| full > 0).or(self.design).filter(|&whole| whole > 0)
    }

    pub fn percent(&self) -> Option<u8> {
        let share = u64::from(self.remaining?) * 100 / u64::from(self.whole()?);
        // New ones hold a little more than they should.
        Some(share.min(100) as u8)
    }

    /// How much of its design it still holds, in percent.
    pub fn health(&self) -> Option<u8> {
        let (full, design) = (self.full.filter(|&full| full > 0)?, self.design.filter(|&design| design > 0)?);
        Some((u64::from(full) * 100 / u64::from(design)).min(100) as u8)
    }

    /// Minutes until it is empty, or full.
    pub fn minutes(&self) -> Option<u32> {
        let rate = self.rate.filter(|&rate| rate > 0)?;
        let left = match self.flow {
            Flow::Idle => return None,
            Flow::Discharging => self.remaining?,
            Flow::Charging => self.whole()?.saturating_sub(self.remaining?),
        };
        // More than a hundred hours is a rate that means nothing.
        u32::try_from(u64::from(left) * 60 / u64::from(rate)).ok().filter(|&minutes| minutes < 6000)
    }

    /// In mWh, so that two batteries can be added.
    fn energy(&self, charge: u32) -> Option<u64> {
        if self.current { Some(u64::from(charge) * u64::from(self.millivolts?) / 1000) } else { Some(charge.into()) }
    }
}

/// A thermal zone's temperatures in tenths of a degree Celsius.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Zone {
    pub name: [u8; 4],
    pub now: i32,
    /// The processor should be slowed down from here on.
    pub passive: Option<i32>,
    /// The machine must be off before this.
    pub critical: Option<i32>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Fan {
    /// Turns a minute.
    pub speed: Option<u32>,
    pub running: Option<bool>,
}

/// All that is known now. `None` is what the machine does not have, or does
/// not say.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Readings {
    /// Whether the machine runs from the wall.
    pub adapter: Option<bool>,
    pub lid_open: Option<bool>,
    pub batteries: [Option<Battery>; BATTERIES],
    pub zones: [Option<Zone>; ZONES],
    pub fans: [Option<Fan>; FANS],
}

/// All batteries together.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Charge {
    pub percent: u8,
    pub flow: Flow,
    pub minutes: Option<u32>,
    pub critical: bool,
}

impl Readings {
    pub fn charge(&self) -> Option<Charge> {
        let there = || self.batteries.iter().flatten();
        let percents = there().filter_map(Battery::percent);
        let count = percents.clone().count() as u32;
        if count == 0 {
            return None;
        }
        let sum = |of: fn(&Battery) -> Option<u32>| -> Option<u64> {
            there().filter(|battery| battery.percent().is_some()).try_fold(0, |sum, battery| Some(sum + battery.energy(of(battery)?)?))
        };
        // Weighed by what each holds; evenly where that is not known.
        let percent = match (sum(|battery| battery.remaining), sum(Battery::whole)) {
            (Some(left), Some(whole)) if whole > 0 => (left * 100 / whole).min(100) as u8,
            _ => (percents.map(u32::from).sum::<u32>() / count) as u8,
        };
        let flow = if there().any(|battery| battery.flow == Flow::Discharging) {
            Flow::Discharging
        } else if there().any(|battery| battery.flow == Flow::Charging) {
            Flow::Charging
        } else {
            Flow::Idle
        };
        let minutes = if count == 1 {
            there().find_map(Battery::minutes)
        } else {
            let rate = there().filter(|battery| battery.flow == flow).try_fold(0, |sum, battery| Some(sum + battery.energy(battery.rate?)?));
            let left = match flow {
                Flow::Idle => None,
                Flow::Discharging => sum(|battery| battery.remaining),
                Flow::Charging => sum(Battery::whole).zip(sum(|battery| battery.remaining)).map(|(whole, left)| whole.saturating_sub(left)),
            };
            left.zip(rate.filter(|&rate| rate > 0)).map(|(left, rate)| (left * 60 / rate) as u32).filter(|&minutes| minutes < 6000)
        };
        Some(Charge { percent, flow, minutes, critical: there().any(|battery| battery.critical) })
    }

    /// What the machine takes from its batteries, in mW, where they say.
    pub fn drawn(&self) -> Option<u32> {
        let mut drawn = None;
        for battery in self.batteries.iter().flatten().filter(|battery| battery.flow == Flow::Discharging) {
            drawn = Some(drawn.unwrap_or(0) + battery.energy(battery.rate?)?);
        }
        u32::try_from(drawn?).ok()
    }

    /// The warmest zone, in tenths of a degree Celsius.
    pub fn warmest(&self) -> Option<i32> {
        self.zones.iter().flatten().map(|zone| zone.now).max()
    }

    /// Whether some zone is so warm that the machine must be off.
    pub fn too_hot(&self) -> bool {
        self.zones.iter().flatten().any(|zone| zone.critical.is_some_and(|critical| zone.now >= critical))
    }

    /// Whether some zone is warm enough for the processor to be slowed down.
    pub fn warm(&self) -> bool {
        self.zones.iter().flatten().any(|zone| zone.passive.is_some_and(|passive| zone.now >= passive))
    }
}

/// Where in the tables each of them is, and how it went so far.
#[derive(Clone, Copy, Debug)]
pub struct Sensors {
    adapter: Id,
    lid: Id,
    batteries: [Id; BATTERIES],
    zones: [Id; ZONES],
    fans: [Id; FANS],
    failed: [u8; ALL],
    next: usize,
    readings: Readings,
}

impl Sensors {
    pub const NEW: Self = Self {
        adapter: 0,
        lid: 0,
        batteries: [0; BATTERIES],
        zones: [0; ZONES],
        fans: [0; FANS],
        failed: [0; ALL],
        next: 0,
        readings: Readings { adapter: None, lid_open: None, batteries: [None; BATTERIES], zones: [None; ZONES], fans: [None; FANS] },
    };

    /// Look for them in the tables. True if there is anything to ask for.
    pub fn find<const N: usize, const B: usize, const C: usize>(&mut self, vm: &mut Vm<'_, N, B, C>, host: &mut dyn Host) -> bool {
        *self = Self::NEW;
        for id in vm.ids() {
            if vm.is_thermal_zone(id) {
                take(&mut self.zones, id);
            } else if vm.is_device(id) {
                if vm.is(host, id, b"PNP0C0A") {
                    take(&mut self.batteries, id);
                } else if vm.is(host, id, b"PNP0C0B") {
                    take(&mut self.fans, id);
                } else if self.lid == 0 && vm.is(host, id, b"PNP0C0D") {
                    self.lid = id;
                } else if self.adapter == 0 && vm.child(id, b"_PSR").is_some() {
                    self.adapter = id;
                }
            }
        }
        self.places().any(|id| id != 0)
    }

    fn places(&self) -> impl Iterator<Item = Id> {
        [self.adapter, self.lid].into_iter().chain(self.batteries).chain(self.zones).chain(self.fans)
    }

    /// How many there are of each: adapters, lids, batteries, zones, fans.
    pub fn counts(&self) -> [usize; 5] {
        let count = |ids: &[Id]| ids.iter().filter(|&&id| id != 0).count();
        [count(&[self.adapter]), count(&[self.lid]), count(&self.batteries), count(&self.zones), count(&self.fans)]
    }

    pub const fn readings(&self) -> &Readings {
        &self.readings
    }

    /// Ask for the next one that is there. True after the last of a round.
    pub fn step<const N: usize, const B: usize, const C: usize>(&mut self, vm: &mut Vm<'_, N, B, C>, host: &mut dyn Host) -> bool {
        while self.next < ALL {
            let at = self.next;
            self.next += 1;
            let id = self.places().nth(at).unwrap_or(0);
            if id == 0 || self.failed[at] >= TRIES {
                continue;
            }
            let done = self.ask(vm, host, at, id);
            self.failed[at] = if done.is_ok() { 0 } else { self.failed[at] + 1 };
            if self.failed[at] >= TRIES {
                self.nothing(at);
            }
            return false;
        }
        self.next = 0;
        true
    }

    /// Those that failed so often that they are left alone.
    pub fn given_up(&self) -> usize {
        self.failed.iter().filter(|&&failed| failed >= TRIES).count()
    }

    /// An old value is worse than none.
    fn nothing(&mut self, at: usize) {
        match at {
            0 => self.readings.adapter = None,
            1 => self.readings.lid_open = None,
            _ if at < 2 + BATTERIES => self.readings.batteries[at - 2] = None,
            _ if at < 2 + BATTERIES + ZONES => self.readings.zones[at - 2 - BATTERIES] = None,
            _ => self.readings.fans[at - 2 - BATTERIES - ZONES] = None,
        }
    }

    #[inline(never)]
    fn ask<const N: usize, const B: usize, const C: usize>(
        &mut self,
        vm: &mut Vm<'_, N, B, C>,
        host: &mut dyn Host,
        at: usize,
        id: Id,
    ) -> Result<(), Error> {
        match at {
            0 => self.readings.adapter = Some(vm.number(host, id, b"_PSR", &[])? != 0),
            1 => self.readings.lid_open = Some(vm.number(host, id, b"_LID", &[])? != 0),
            _ if at < 2 + BATTERIES => self.readings.batteries[at - 2] = battery(vm, host, id)?,
            _ if at < 2 + BATTERIES + ZONES => self.readings.zones[at - 2 - BATTERIES] = zone(vm, host, id)?,
            _ => self.readings.fans[at - 2 - BATTERIES - ZONES] = Some(fan(vm, host, id)?),
        }
        Ok(())
    }
}

fn take(places: &mut [Id], id: Id) {
    if let Some(free) = places.iter_mut().find(|place| **place == 0) {
        *free = id;
    }
}

/// Number `index` of a package, or none where the firmware does not know it.
fn known<const N: usize, const B: usize, const C: usize>(
    vm: &mut Vm<'_, N, B, C>,
    host: &mut dyn Host,
    package: Value,
    index: usize,
) -> Option<u32> {
    let value = vm.element(host, package, index).ok()?;
    let Value::Int(number) = value else { return None };
    // Some firmware computes a signed 16-bit rate and leaves the sign on.
    u32::try_from(number).ok().filter(|&number| u64::from(number) != UNKNOWN)
}

/// A battery that is there; `Ok(None)` for one that was taken out.
fn battery<const N: usize, const B: usize, const C: usize>(
    vm: &mut Vm<'_, N, B, C>,
    host: &mut dyn Host,
    id: Id,
) -> Result<Option<Battery>, Error> {
    const PRESENT: u64 = 1 << 4;
    match vm.number(host, id, b"_STA", &[]) {
        Ok(status) if status & PRESENT == 0 => return Ok(None),
        Ok(_) | Err(Error::NotFound) => {}
        Err(why) => return Err(why),
    }
    // The newer form has its revision before the unit, and the cycles.
    let extended = vm.child(id, b"_BIX").is_some();
    let info = vm.evaluate(host, id, if extended { b"_BIX" } else { b"_BIF" }, &[])?;
    let shift = usize::from(extended);
    let mut battery = Battery {
        current: match known(vm, host, info, shift) {
            Some(unit @ (0 | 1)) => unit == 1,
            _ => return Err(Error::Kind),
        },
        design: known(vm, host, info, shift + 1),
        full: known(vm, host, info, shift + 2),
        low: known(vm, host, info, shift + 6),
        cycles: if extended { known(vm, host, info, 8) } else { None },
        ..Battery::default()
    };
    let status = vm.evaluate(host, id, b"_BST", &[])?;
    let state = known(vm, host, status, 0).ok_or(Error::Kind)?;
    battery.flow = match state & 3 {
        1 => Flow::Discharging,
        2 => Flow::Charging,
        // Both at once is nonsense.
        _ => Flow::Idle,
    };
    battery.critical = state & 4 != 0;
    battery.rate = known(vm, host, status, 1);
    battery.remaining = known(vm, host, status, 2);
    battery.millivolts = known(vm, host, status, 3);
    Ok(Some(battery))
}

/// Tenths of a kelvin as tenths of a degree Celsius. What no machine can be
/// is a sensor that is not there.
fn celsius(kelvin: u64) -> Option<i32> {
    i32::try_from(kelvin).ok().map(|kelvin| kelvin - 2732).filter(|celsius| (-400..=1500).contains(celsius))
}

fn zone<const N: usize, const B: usize, const C: usize>(
    vm: &mut Vm<'_, N, B, C>,
    host: &mut dyn Host,
    id: Id,
) -> Result<Option<Zone>, Error> {
    let Some(now) = celsius(vm.number(host, id, b"_TMP", &[])?) else { return Ok(None) };
    let mut limit = |name| vm.number(host, id, name, &[]).ok().and_then(celsius).filter(|&limit| limit > 0);
    let (passive, critical) = (limit(b"_PSV"), limit(b"_CRT"));
    Ok(Some(Zone { name: vm.name(id), now, passive, critical }))
}

fn fan<const N: usize, const B: usize, const C: usize>(vm: &mut Vm<'_, N, B, C>, host: &mut dyn Host, id: Id) -> Result<Fan, Error> {
    if vm.child(id, b"_FST").is_some() {
        let status = vm.evaluate(host, id, b"_FST", &[])?;
        let speed = known(vm, host, status, 2);
        let level = known(vm, host, status, 1);
        return Ok(Fan { speed, running: speed.or(level).map(|speed| speed != 0) });
    }
    // An older one is on while its power resource is.
    let powers = vm.evaluate(host, id, b"_PR0", &[])?;
    let resource = vm.element_id(powers, 0).ok_or(Error::NotFound)?;
    Ok(Fan { speed: None, running: Some(vm.number(host, resource, b"_STA", &[])? != 0) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aml_vm::{Done, ROOT, Space};
    use std::{boxed::Box, vec::Vec};

    type Tables = Vm<'static, 256, 8192, 256>;

    /// `scripts/acpi/laptop.asl` as `iasl` made it: the table a QEMU test runs.
    fn laptop() -> &'static [u8] {
        let text: Vec<u8> = include_str!("../../scripts/acpi/laptop.aml.hex").bytes().filter(u8::is_ascii_hexdigit).collect();
        let digit = |byte: u8| (byte as char).to_digit(16).unwrap() as u8;
        Box::leak(text.chunks(2).map(|pair| digit(pair[0]) << 4 | digit(pair[1])).collect::<Vec<u8>>().into_boxed_slice())
    }

    /// The four bytes the table reads.
    struct State([u8; 4]);

    impl Host for State {
        fn read(&mut self, space: Space, at: u64, bytes: u8) -> Done<u64> {
            assert_eq!((space, bytes), (Space::Io, 1));
            Ok(self.0[at as usize - 0xe0].into())
        }
        fn write(&mut self, _: Space, _: u64, _: u8, _: u64) -> Done<()> {
            panic!("nothing is written to read a sensor");
        }
        fn wait(&mut self, _: u64) {}
        fn clock(&mut self) -> u64 {
            0
        }
    }

    fn machine(host: &mut State) -> (Box<Tables>, Sensors) {
        let mut vm: Box<Tables> = Box::new(Tables::EMPTY);
        vm.start(2).unwrap();
        vm.load(host, &laptop()[36..]).unwrap();
        assert_eq!((vm.loaded().left_out, vm.loaded().first), (0, None));
        let mut sensors = Sensors::NEW;
        assert!(sensors.find(&mut vm, host));
        (vm, sensors)
    }

    fn round(vm: &mut Tables, sensors: &mut Sensors, host: &mut State, state: [u8; 4]) -> Readings {
        host.0 = state;
        while !sensors.step(vm, host) {}
        *sensors.readings()
    }

    #[test]
    fn a_laptops_table_tells_of_its_battery_and_the_rest() {
        let mut host = State([0; 4]);
        let (mut vm, mut sensors) = machine(&mut host);
        assert_eq!(sensors.counts(), [1, 1, 1, 1, 1]);
        let now = round(&mut vm, &mut sensors, &mut host, [57, 0, 41, 23]);
        assert_eq!((now.adapter, now.lid_open), (Some(false), Some(true)));
        let battery = now.batteries[0].unwrap();
        let known = Battery {
            current: false, design: Some(50000), full: Some(40000), low: Some(2000), cycles: None, flow: Flow::Discharging,
            critical: false, rate: Some(10000), remaining: Some(22800), millivolts: Some(11400),
        };
        assert_eq!(battery, known);
        assert_eq!((battery.percent(), battery.health(), battery.minutes()), (Some(57), Some(80), Some(136)));
        assert_eq!(now.zones[0], Some(Zone { name: *b"THM0", now: 410, passive: Some(850), critical: Some(1050) }));
        assert_eq!((now.warm(), now.too_hot(), now.warmest()), (false, false, Some(410)));
        assert_eq!(now.fans[0], Some(Fan { speed: Some(2300), running: Some(true) }));
        // On the wall, closed and warm.
        let now = round(&mut vm, &mut sensors, &mut host, [50, 3, 90, 0]);
        assert_eq!((now.adapter, now.lid_open), (Some(true), Some(false)));
        assert_eq!(now.charge(), Some(Charge { percent: 50, flow: Flow::Charging, minutes: Some(120), critical: false }));
        assert_eq!((now.warm(), now.too_hot(), now.fans[0].unwrap().running), (true, false, Some(false)));
        // Nearly empty, and then too hot.
        let now = round(&mut vm, &mut sensors, &mut host, [3, 0, 105, 0]);
        assert_eq!(now.charge(), Some(Charge { percent: 3, flow: Flow::Discharging, minutes: Some(7), critical: true }));
        assert!(now.too_hot());
        // Taken out: the machine has no charge, not an empty one.
        let now = round(&mut vm, &mut sensors, &mut host, [3, 5, 20, 0]);
        assert_eq!((now.batteries[0], now.charge()), (None, None));
    }

    #[test]
    fn one_that_fails_is_nothing_after_a_while_and_the_others_go_on() {
        let mut host = State([0; 4]);
        let (mut vm, mut sensors) = machine(&mut host);
        assert!(round(&mut vm, &mut sensors, &mut host, [80, 0, 30, 1]).batteries[0].is_some());
        for _ in 1..TRIES {
            // What it said last stands for a moment.
            assert!(round(&mut vm, &mut sensors, &mut host, [70, 8, 30, 1]).batteries[0].is_some());
        }
        let now = round(&mut vm, &mut sensors, &mut host, [70, 8, 31, 1]);
        assert_eq!((now.batteries[0], sensors.given_up()), (None, 1));
        assert_eq!(now.zones[0].unwrap().now, 310);
        assert_eq!(vm.number(&mut host, ROOT, b"_REV", &[]), Ok(2));
    }

    #[test]
    fn what_makes_no_sense_is_not_shown() {
        let mut battery = Battery { remaining: Some(5), rate: Some(1), flow: Flow::Discharging, ..Battery::default() };
        assert_eq!((battery.percent(), battery.health(), battery.minutes()), (None, None, Some(300)));
        battery.full = Some(0);
        assert_eq!(battery.percent(), None);
        (battery.design, battery.remaining) = (Some(100), Some(130));
        assert_eq!((battery.percent(), battery.health()), (Some(100), None));
        battery.remaining = Some(u32::MAX - 1);
        assert_eq!((battery.percent(), battery.minutes()), (Some(100), None));
        assert_eq!([0, 2732, 3282, 5000, u64::MAX].map(celsius), [None, Some(0), Some(550), None, None]);
    }

    #[test]
    fn two_batteries_are_weighed_by_what_they_hold() {
        let one = Battery { full: Some(30000), remaining: Some(30000), flow: Flow::Idle, ..Battery::default() };
        // 2000 of 4000 mAh at 10 V: 20 of 40 Wh.
        let two = Battery {
            current: true, full: Some(4000), remaining: Some(2000), millivolts: Some(10000), rate: Some(1000), flow: Flow::Discharging,
            ..Battery::default()
        };
        let mut now = Readings { batteries: [Some(one), Some(two)], ..Readings::default() };
        assert_eq!(now.charge(), Some(Charge { percent: 71, flow: Flow::Discharging, minutes: Some(300), critical: false }));
        assert_eq!(now.drawn(), Some(10000));
        // Without a voltage they can't be added, only averaged.
        now.batteries[1].as_mut().unwrap().millivolts = None;
        assert_eq!(now.charge().map(|charge| (charge.percent, charge.minutes)), Some((75, None)));
        assert_eq!(now.drawn(), None);
        now.batteries = [None; 2];
        assert_eq!((now.charge(), now.drawn()), (None, None));
    }

    /// Whatever stands in the table, reading it ends.
    #[test]
    fn a_damaged_table_ends_in_an_error_and_nothing_worse() {
        let whole = laptop();
        for at in 36..whole.len() {
            for change in [0xff, 0x01, 0x80] {
                let mut damaged = whole.to_vec();
                damaged[at] ^= change;
                let damaged: &'static [u8] = Box::leak(damaged.into_boxed_slice());
                let mut host = Anything;
                let mut vm: Box<Tables> = Box::new(Tables::EMPTY);
                vm.start(2).unwrap();
                vm.load(&mut host, &damaged[36..]).unwrap();
                let mut sensors = Sensors::NEW;
                sensors.find(&mut vm, &mut host);
                for _ in 0..2 {
                    while !sensors.step(&mut vm, &mut host) {}
                }
            }
        }
    }

    struct Anything;
    impl Host for Anything {
        fn read(&mut self, _: Space, at: u64, _: u8) -> Done<u64> {
            Ok(at.wrapping_mul(0x9e37_79b9_7f4a_7c15))
        }
        fn write(&mut self, _: Space, _: u64, _: u8, _: u64) -> Done<()> {
            Err(Error::Denied)
        }
        fn wait(&mut self, _: u64) {}
        fn clock(&mut self) -> u64 {
            0
        }
    }
}
