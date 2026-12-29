//! What the machine does by itself about power and heat (ADR-0487).
//!
//! Three profiles decide how soon an unused screen is darkened and how fast
//! the processors may run. Whatever the profile: a battery that is about to be
//! empty and a machine that is too hot end in a clean power-off that is told
//! of first, and heat slows the processors down before that. Readings come
//! from the firmware, so a single one never decides anything final.
use crate::power_sensors::{Flow, Readings};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Profile {
    Saver,
    #[default]
    Balanced,
    Performance,
}

impl Profile {
    pub const ALL: [Self; 3] = [Self::Saver, Self::Balanced, Self::Performance];

    /// The word for it in `settings.conf` and in WolfTerminal.
    pub fn code(self) -> &'static str {
        ["saver", "balanced", "performance"][self as usize]
    }
    pub fn name(self) -> &'static str {
        ["Power saver", "Balanced", "Performance"][self as usize]
    }
    pub fn find(code: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|profile| profile.code().as_bytes() == code)
    }
    pub fn step(self, step: i8) -> Self {
        Self::ALL[(self as i8 + step).rem_euclid(3) as usize]
    }

    /// Seconds without input until the screen is dimmed, and until it is dark.
    pub fn darkens(self, battery: bool) -> Option<(u32, u32)> {
        match (self, battery) {
            (Self::Saver, true) => Some((60, 120)),
            (Self::Saver, false) => Some((120, 300)),
            (Self::Balanced, true) => Some((120, 300)),
            (Self::Balanced, false) => Some((300, 600)),
            (Self::Performance, true) => Some((300, 600)),
            (Self::Performance, false) => None,
        }
    }

    /// The most the processors may do, in percent, on a cool machine.
    pub fn ceiling(self, battery: bool) -> u8 {
        match (self, battery) {
            (Self::Saver, true) => 50,
            (Self::Saver, false) => 70,
            (Self::Balanced | Self::Performance, _) => 100,
        }
    }
}

/// Whether nothing but a battery keeps the machine on.
pub fn on_battery(readings: &Readings) -> bool {
    readings.adapter == Some(false) || readings.charge().is_some_and(|charge| charge.flow == Flow::Discharging)
}

/// What closing the lid does.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Lid {
    Nothing,
    #[default]
    Dark,
    Sleep,
    /// Off, with the session kept on the disk (ADR-0509).
    Hibernate,
    PowerOff,
}

/// Where the machine keeps its session while it rests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rest {
    Memory,
    Disk,
}

impl Lid {
    pub const ALL: [Self; 5] = [Self::Nothing, Self::Dark, Self::Sleep, Self::Hibernate, Self::PowerOff];
    pub fn code(self) -> &'static str {
        ["nothing", "dark", "sleep", "hibernate", "off"][self as usize]
    }
    pub fn name(self) -> &'static str {
        ["Nothing", "Screen off", "Sleep", "Hibernate", "Power off"][self as usize]
    }
    pub fn find(code: &[u8]) -> Option<Self> {
        Self::ALL.into_iter().find(|lid| lid.code().as_bytes() == code)
    }
    pub fn step(self, step: i8) -> Self {
        Self::ALL[(self as i8 + step).rem_euclid(Self::ALL.len() as i8) as usize]
    }
    fn rest(self) -> Option<Rest> {
        match self {
            Self::Sleep => Some(Rest::Memory),
            Self::Hibernate => Some(Rest::Disk),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Light {
    #[default]
    On,
    Dim,
    Dark,
}

/// Why the machine switches itself off.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    Empty,
    Hot,
    Lid,
}

impl Reason {
    pub fn code(self) -> &'static str {
        match self {
            Self::Empty => "battery_empty",
            Self::Hot => "too_hot",
            Self::Lid => "lid_closed",
        }
    }
    pub fn text(self) -> &'static str {
        match self {
            Self::Empty => "The battery is empty",
            Self::Hot => "The machine is too hot",
            Self::Lid => "The lid was closed",
        }
    }
}

/// What is new since the last step.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Step {
    /// The screen is to be like this now.
    pub light: Option<Light>,
    /// The processors may do this much now, in percent.
    pub ceiling: Option<u8>,
    /// Tell the user: off in this many seconds.
    pub warn: Option<(Reason, u32)>,
    /// What was warned of is not so any more.
    pub calm: bool,
    pub off: Option<Reason>,
    /// The machine is to sleep, or to hibernate.
    pub rest: Option<Rest>,
}

/// At this charge, in percent, a battery that is not charged is empty.
const EMPTY: u8 = 3;
/// Seconds it must have been so, and those that are left after the warning.
/// Firmware wants a machine at its critical temperature off at once.
const SURE: u32 = 5;
const LEFT: [u32; 3] = [60, 10, 10];
/// Heat takes and gives back this much speed, this often in seconds.
const NOTCH: u8 = 10;
const NOTCH_EVERY: u32 = 5;
/// No less than this: a machine that stands still can't be told to stop.
const FLOOR: u8 = 20;

/// Times are in seconds since the desktop started.
#[derive(Clone, Copy, Debug)]
pub struct Policy {
    used: u32,
    light: Light,
    ceiling: u8,
    /// What heat takes from the ceiling.
    slowed: u8,
    slowed_at: u32,
    danger: Option<(Reason, u32)>,
    warned: bool,
    lid_open: bool,
    /// Since when it is closed, until the machine was sent to sleep for it.
    lid_shut: Option<u32>,
    /// The lid went dark; input from under it does not light the screen.
    covered: bool,
    ended: bool,
}

impl Policy {
    pub const NEW: Self = Self {
        used: 0, light: Light::On, ceiling: 100, slowed: 0, slowed_at: 0, danger: None, warned: false, lid_open: true, lid_shut: None, covered: false, ended: false,
    };

    pub fn light(&self) -> Light { self.light }
    pub fn slowed(&self) -> u8 { self.slowed }
    pub fn ceiling(&self) -> u8 { self.ceiling }

    /// Somebody uses the machine. True if that only lit the dark screen
    /// again and is to do nothing else.
    pub fn touch(&mut self, now: u32) -> bool {
        self.used = now;
        self.light == Light::Dark
    }

    /// The machine slept: its screens are on, nobody has been away, and what
    /// it was to be switched off for is looked at anew.
    pub fn woken(&mut self, now: u32) {
        (self.used, self.light) = (now, Light::On);
        (self.danger, self.warned, self.ended) = (None, false, false);
    }

    /// `busy`: something is played or filmed that wants to be watched.
    pub fn step(&mut self, now: u32, profile: Profile, lid: Lid, readings: &Readings, busy: bool) -> Step {
        let mut step = Step::default();
        if self.ended { return step; }
        let charge = readings.charge();
        let battery = on_battery(readings);
        if busy { self.used = now; }

        let open = readings.lid_open.unwrap_or(true);
        if open && !self.lid_open { self.used = now; }
        if open { self.lid_shut = None; } else if self.lid_open { self.lid_shut = Some(now); }
        self.lid_open = open;
        // Once for each time it is closed: a machine that is woken under a
        // closed lid, or can't sleep, is not sent to sleep over and over.
        if let Some(rest) = lid.rest() && self.lid_shut.is_some_and(|since| now.saturating_sub(since) >= SURE) {
            self.lid_shut = None;
            step.rest = Some(rest);
        }
        self.covered = !open && lid != Lid::Nothing;

        let idle = now.saturating_sub(self.used);
        let light = match profile.darkens(battery) {
            _ if self.covered => Light::Dark,
            Some((_, dark)) if idle >= dark => Light::Dark,
            Some((dim, _)) if idle >= dim => Light::Dim,
            _ => Light::On,
        };
        if light != self.light {
            self.light = light;
            step.light = Some(light);
        }

        if now.saturating_sub(self.slowed_at) >= NOTCH_EVERY {
            let slowed = if readings.warm() || readings.too_hot() {
                (self.slowed + NOTCH).min(100 - FLOOR)
            } else { self.slowed.saturating_sub(NOTCH) };
            if slowed != self.slowed { (self.slowed, self.slowed_at) = (slowed, now); }
        }
        let ceiling = profile.ceiling(battery).saturating_sub(self.slowed).max(FLOOR);
        if ceiling != self.ceiling {
            self.ceiling = ceiling;
            step.ceiling = Some(ceiling);
        }

        // Charging counts, however little is left: it only gets more.
        let empty = charge.is_some_and(|charge| charge.flow == Flow::Discharging && (charge.critical || charge.percent <= EMPTY))
            && readings.adapter != Some(true);
        let danger = if readings.too_hot() { Some(Reason::Hot) } else if empty { Some(Reason::Empty) }
            else if !open && lid == Lid::PowerOff { Some(Reason::Lid) } else { None };
        match (danger, self.danger) {
            (Some(reason), Some((known, since))) if reason == known => {
                let left = LEFT[reason as usize];
                let passed = now.saturating_sub(since);
                if passed >= SURE + left {
                    self.ended = true;
                    step.off = Some(reason);
                } else if passed >= SURE && !self.warned {
                    self.warned = true;
                    step.warn = Some((reason, SURE + left - passed));
                }
            }
            (Some(reason), _) => (self.danger, self.warned) = (Some((reason, now)), false),
            (None, _) => {
                step.calm = self.warned;
                (self.danger, self.warned) = (None, false);
            }
        }
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::power_sensors::{Battery, Zone};

    const WALL: Readings = Readings { adapter: Some(true), lid_open: None, batteries: [None; 2], zones: [None; 6], fans: [None; 4] };

    fn battery(percent: u32, flow: Flow) -> Readings {
        let battery = Battery { full: Some(100), remaining: Some(percent), flow, ..Battery::default() };
        Readings { adapter: Some(flow != Flow::Discharging), batteries: [Some(battery), None], ..WALL }
    }
    fn heat(now: i32) -> Readings {
        let zone = Zone { name: *b"CPU0", now, passive: Some(800), critical: Some(1000) };
        let mut readings = WALL;
        readings.zones[0] = Some(zone);
        readings
    }
    /// Run from `from` to `to`; what was new, and when.
    fn run(policy: &mut Policy, from: u32, to: u32, readings: &Readings) -> Vec<(u32, Step)> {
        (from..to).map(|now| (now, policy.step(now, Profile::Balanced, Lid::Dark, readings, false))).filter(|(_, step)| *step != Step::default()).collect()
    }

    #[test]
    fn an_unused_screen_goes_dark_in_two_steps_and_comes_back() {
        let mut policy = Policy::NEW;
        let light = |light| Step { light: Some(light), ..Step::default() };
        assert_eq!(run(&mut policy, 0, 700, &WALL), [(300, light(Light::Dim)), (600, light(Light::Dark))]);
        assert!(policy.touch(700));
        assert_eq!(run(&mut policy, 700, 1001, &WALL), [(700, light(Light::On)), (1000, light(Light::Dim))]);
        // Dimmed, the screen can be read: what is pressed counts.
        assert!(!policy.touch(1001));
        // On the battery sooner.
        let mut policy = Policy::NEW;
        assert_eq!(run(&mut policy, 0, 400, &battery(80, Flow::Discharging)), [(120, light(Light::Dim)), (300, light(Light::Dark))]);
        // Never while something is watched, nor at full performance.
        let mut policy = Policy::NEW;
        assert!((0..5000).all(|now| policy.step(now, Profile::Balanced, Lid::Dark, &WALL, true) == Step::default()));
        let mut policy = Policy::NEW;
        assert!((0..5000).all(|now| policy.step(now, Profile::Performance, Lid::Dark, &WALL, false) == Step::default()));
    }

    #[test]
    fn a_lid_does_what_was_chosen() {
        let shut = Readings { lid_open: Some(false), ..WALL };
        let open = Readings { lid_open: Some(true), ..WALL };
        let mut policy = Policy::NEW;
        policy.step(0, Profile::Performance, Lid::Dark, &open, false);
        assert_eq!(policy.step(1, Profile::Performance, Lid::Dark, &shut, false).light, Some(Light::Dark));
        // A key pressed by the lid does not light it.
        assert!(policy.touch(2));
        assert_eq!(policy.step(2, Profile::Performance, Lid::Dark, &shut, false), Step::default());
        assert_eq!(policy.step(3, Profile::Performance, Lid::Dark, &open, false).light, Some(Light::On));
        let mut policy = Policy::NEW;
        assert!((0..100).all(|now| policy.step(now, Profile::Performance, Lid::Nothing, &shut, false) == Step::default()));
        let mut policy = Policy::NEW;
        let off = (0..100).find(|&now| policy.step(now, Profile::Balanced, Lid::PowerOff, &shut, false).off == Some(Reason::Lid));
        assert_eq!(off, Some(15));
    }

    #[test]
    fn a_closed_lid_sends_the_machine_to_sleep_once() {
        let shut = Readings { lid_open: Some(false), ..WALL };
        let open = Readings { lid_open: Some(true), ..WALL };
        let mut policy = Policy::NEW;
        let mut sleeps = |from: u32, to: u32, readings: &Readings| {
            (from..to).filter(|&now| policy.step(now, Profile::Balanced, Lid::Sleep, readings, false).rest.is_some()).collect::<Vec<_>>()
        };
        assert_eq!(sleeps(0, 10, &open), []);
        assert_eq!(sleeps(10, 1000, &shut), [15]);
        assert_eq!(sleeps(1000, 1010, &open), []);
        // Closed for a moment only.
        assert_eq!(sleeps(1010, 1013, &shut), []);
        assert_eq!(sleeps(1013, 1020, &open), []);
        assert_eq!(sleeps(1020, 1100, &shut), [1025]);
        // Woken under the lid, the screen goes dark again.
        policy.woken(1100);
        assert_eq!(policy.light(), Light::On);
        let mut policy = policy;
        assert_eq!((1101..1200).find_map(|now| {
            let step = policy.step(now, Profile::Balanced, Lid::Hibernate, if now < 1105 { &open } else { &shut }, false);
            step.rest.map(|rest| (now, rest))
        }), Some((1110, Rest::Disk)));
        policy.woken(1200);
        assert_eq!(policy.step(1200, Profile::Balanced, Lid::Sleep, &shut, false).light, Some(Light::Dark));
    }

    #[test]
    fn an_empty_battery_ends_in_a_warned_power_off_unless_it_is_charged() {
        let empty = battery(3, Flow::Discharging);
        let mut policy = Policy::NEW;
        let steps = run(&mut policy, 0, 200, &empty);
        assert_eq!(steps, [
            (5, Step { warn: Some((Reason::Empty, 60)), ..Step::default() }), (65, Step { off: Some(Reason::Empty), ..Step::default() }),
        ]);
        // Whoever comes back from the disk may still have no charger.
        assert_eq!(run(&mut policy, 200, 300, &empty), []);
        policy.woken(300);
        assert_eq!(run(&mut policy, 300, 400, &empty).iter().map(|step| step.0).collect::<Vec<_>>(), [305, 365]);
        let mut policy = Policy::NEW;
        assert_eq!(run(&mut policy, 0, 60, &empty).len(), 1);
        assert_eq!(run(&mut policy, 60, 100, &battery(3, Flow::Charging)), [(60, Step { calm: true, ..Step::default() })]);
        // One wrong reading does nothing, nor do many that come and go.
        let mut policy = Policy::NEW;
        for now in 0..100 {
            let readings = if now % 5 == 0 { battery(60, Flow::Discharging) } else { empty };
            assert_eq!(policy.step(now, Profile::Performance, Lid::Dark, &readings, false), Step::default());
        }
        // The firmware's word counts at any charge.
        let mut readings = battery(20, Flow::Discharging);
        readings.batteries[0].as_mut().unwrap().critical = true;
        let mut policy = Policy::NEW;
        assert_eq!(run(&mut policy, 0, 6, &readings).len(), 1);
    }

    #[test]
    fn heat_slows_down_first_and_then_ends_it() {
        let mut policy = Policy::NEW;
        run(&mut policy, 0, 10, &heat(799));
        assert_eq!(policy.ceiling(), 100);
        let ceilings: Vec<_> = run(&mut policy, 10, 100, &heat(850)).iter().filter_map(|(now, step)| Some((*now, step.ceiling?))).collect();
        assert_eq!(ceilings[..3], [(10, 90), (15, 80), (20, 70)]);
        assert_eq!(policy.ceiling(), FLOOR);
        run(&mut policy, 100, 200, &heat(700));
        assert_eq!((policy.ceiling(), policy.slowed()), (100, 0));
        let hot = run(&mut policy, 200, 300, &heat(1000));
        assert!(hot.iter().any(|(now, step)| (*now, step.warn) == (205, Some((Reason::Hot, 10)))));
        assert_eq!(hot.last().map(|(now, step)| (*now, step.off)), Some((215, Some(Reason::Hot))));
        // Heat counts before the battery.
        let mut both = battery(1, Flow::Discharging);
        both.zones = heat(1000).zones;
        let mut policy = Policy::NEW;
        assert_eq!(run(&mut policy, 0, 100, &both).last().unwrap().1.off, Some(Reason::Hot));
        // A saver's ceiling and heat add up.
        let mut policy = Policy::NEW;
        assert_eq!(policy.step(0, Profile::Saver, Lid::Dark, &WALL, false).ceiling, Some(70));
        assert_eq!(policy.step(5, Profile::Saver, Lid::Dark, &heat(850), false).ceiling, Some(60));
    }

    #[test]
    fn words() {
        for profile in Profile::ALL {
            assert_eq!(Profile::find(profile.code().as_bytes()), Some(profile));
            assert_eq!(profile.step(1).step(-1), profile);
        }
        for lid in Lid::ALL {
            assert_eq!(Lid::find(lid.code().as_bytes()), Some(lid));
            assert_eq!(lid.step(-1).step(1), lid);
        }
        assert_eq!((Profile::find(b"fast"), Lid::find(b"")), (None, None));
    }
}
