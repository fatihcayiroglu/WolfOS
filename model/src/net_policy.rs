//! What the user decided about the network for good (ADR-0464): whether it is
//! used at all, what each program may do without being asked again, and the
//! firewall's rules. Kept as text, a line each, in `FILE`:
//!
//! ```text
//! network off
//! app fetch allow            ask | allow | serve | serve-all | block
//! rule block out 10.0.0.0/8
//! rule allow out any 443 for get
//! rule block in any
//! ```
//!
//! The first rule that names a connection decides; what no rule names is
//! left to the program's own permission. A rule can only take away: `allow`
//! exempts from the rules after it and gives no program any permission.

use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub const FILE: &str = "network.conf";
pub const APPS: usize = 16;
pub const RULES: usize = 16;
pub const NAME_BYTES: usize = 16;
/// The longest text `store` makes: a line for each, and the switch.
pub const FILE_BYTES: usize = 13 + APPS * (4 + NAME_BYTES + 11) + RULES * 90;

/// Which of the rules are about a program, a bit each.
pub type Mask = u16;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Name {
    bytes: [u8; NAME_BYTES],
    len: u8,
}

impl Name {
    pub fn new(name: &str) -> Option<Self> {
        let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
        let mut bytes = [0; NAME_BYTES];
        bytes.get_mut(..name.len())?.copy_from_slice(name.as_bytes());
        (!name.is_empty() && name.bytes().all(plain)).then_some(Self { bytes, len: name.len() as u8 })
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len.into()]).unwrap_or("")
    }
}

/// What a program may do from its start.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Access {
    /// Nothing, until `net allow PID`.
    #[default]
    Ask,
    Allow,
    Serve,
    ServeAll,
    /// Nothing, and `net allow PID` is refused.
    Block,
}

impl Access {
    pub const ALL: [Self; 5] = [Self::Ask, Self::Allow, Self::Serve, Self::ServeAll, Self::Block];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Allow => "allow",
            Self::Serve => "serve",
            Self::ServeAll => "serve-all",
            Self::Block => "block",
        }
    }

    pub fn find(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|access| access.name() == name)
    }

    pub fn step(self, by: i8) -> Self {
        let at = Self::ALL.iter().position(|access| *access == self).unwrap_or(0) as isize;
        Self::ALL[(at + isize::from(by)).rem_euclid(Self::ALL.len() as isize) as usize]
    }
}

/// Which connections a rule names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Filter {
    pub allow: bool,
    /// Those from others (true), or to them; None for both.
    pub inward: Option<bool>,
    /// The other side: an address and how many of its bits count.
    pub network: Option<(IpAddr, u8)>,
    /// The port that is called: the other side's going out, one's own when
    /// others call.
    pub port: Option<u16>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rule {
    pub filter: Filter,
    pub app: Option<Name>,
}

fn width(ip: IpAddr) -> u8 {
    if ip.is_ipv4() { 32 } else { 128 }
}

/// `ip` with only its first `bits` bits.
fn cut(ip: IpAddr, bits: u8) -> IpAddr {
    match ip {
        IpAddr::V4(ip) => Ipv4Addr::from(u32::from(ip) & u32::MAX.checked_shl(32 - u32::from(bits)).unwrap_or(0)).into(),
        IpAddr::V6(ip) => Ipv6Addr::from(u128::from(ip) & u128::MAX.checked_shl(128 - u32::from(bits)).unwrap_or(0)).into(),
    }
}

impl Filter {
    pub fn names(&self, inward: bool, ip: IpAddr, port: u16) -> bool {
        self.inward.is_none_or(|way| way == inward)
            && self.port.is_none_or(|own| own == port)
            && self.network.is_none_or(|(own, bits)| own.is_ipv4() == ip.is_ipv4() && cut(ip, bits) == own)
    }
}

/// Whether the rules of `mask` let a connection be.
pub fn permits(filters: &[Option<Filter>; RULES], mask: Mask, inward: bool, ip: IpAddr, port: u16) -> bool {
    let mut own = filters.iter().enumerate().filter(|(n, _)| mask & 1 << n != 0).filter_map(|(_, filter)| filter.as_ref());
    own.find(|filter| filter.names(inward, ip, port)).is_none_or(|filter| filter.allow)
}

impl Rule {
    /// `allow|block [in|out] ADDRESS[/BITS]|any [PORT] [for APP]`.
    pub fn parse(words: &str) -> Option<Self> {
        let mut words = words.split_ascii_whitespace().peekable();
        let allow = match words.next()? { "allow" => true, "block" => false, _ => return None };
        let inward = words.next_if(|word| matches!(*word, "in" | "out")).map(|word| word == "in");
        let network = match words.next()? {
            "any" => None,
            word => {
                let (ip, bits) = word.split_once('/').map_or((word, None), |(ip, bits)| (ip, Some(bits)));
                let ip = ip.parse::<IpAddr>().ok()?;
                let bits = bits.map_or(Some(width(ip)), number)?;
                // One that says more than it means was meant otherwise.
                if bits > width(ip) || cut(ip, bits) != ip { return None }
                Some((ip, bits))
            }
        };
        let port = match words.next_if(|word| *word != "for") {
            Some(port) => Some(number::<u16>(port).filter(|&port| port != 0)?),
            None => None,
        };
        let app = match words.next() {
            Some("for") => Some(Name::new(words.next()?)?),
            Some(_) => return None,
            None => None,
        };
        words.next().is_none().then_some(Self { filter: Filter { allow, inward, network, port }, app })
    }
}

/// Plain digits only: no sign, no zero before them.
fn number<T: core::str::FromStr>(text: &str) -> Option<T> {
    let plain = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) && (text.len() == 1 || !text.starts_with('0'));
    text.parse().ok().filter(|_| plain)
}

impl core::fmt::Display for Rule {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let Filter { allow, inward, network, port } = self.filter;
        f.write_str(if allow { "allow" } else { "block" })?;
        if let Some(inward) = inward { f.write_str(if inward { " in" } else { " out" })? }
        match network {
            None => f.write_str(" any")?,
            Some((ip, bits)) if bits == width(ip) => write!(f, " {ip}")?,
            Some((ip, bits)) => write!(f, " {ip}/{bits}")?,
        }
        if let Some(port) = port { write!(f, " {port}")? }
        if let Some(app) = self.app { write!(f, " for {}", app.as_str())? }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Policy {
    pub off: bool,
    /// The file could not be read, so the network is off until the user says
    /// otherwise.
    pub damaged: bool,
    apps: [Option<(Name, Access)>; APPS],
    /// Without gaps, in the order they are asked.
    rules: [Option<Rule>; RULES],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Full,
    /// There is no such rule.
    Unknown,
    /// The line of the text, counted from 1, that says nothing known.
    Line(usize),
}

impl Default for Policy {
    fn default() -> Self { Self::new() }
}

impl Policy {
    pub const fn new() -> Self {
        Self { off: false, damaged: false, apps: [None; APPS], rules: [None; RULES] }
    }

    pub fn access(&self, app: &str) -> Access {
        self.apps().find(|(name, _)| name.as_str() == app).map_or(Access::Ask, |(_, access)| access)
    }

    pub fn apps(&self) -> impl Iterator<Item = (Name, Access)> {
        self.apps.into_iter().flatten()
    }

    pub fn set_access(&mut self, app: Name, access: Access) -> Result<(), Error> {
        let known = self.apps.iter().position(|entry| entry.is_some_and(|(name, _)| name == app));
        if access == Access::Ask {
            if let Some(known) = known { self.apps[known] = None }
            return Ok(());
        }
        let at = known.or_else(|| self.apps.iter().position(Option::is_none)).ok_or(Error::Full)?;
        self.apps[at] = Some((app, access));
        Ok(())
    }

    pub fn rules(&self) -> impl Iterator<Item = Rule> {
        self.rules.into_iter().flatten()
    }

    pub fn filters(&self) -> [Option<Filter>; RULES] {
        self.rules.map(|rule| rule.map(|rule| rule.filter))
    }

    /// The last one asked.
    pub fn add(&mut self, rule: Rule) -> Result<(), Error> {
        *self.rules.iter_mut().find(|entry| entry.is_none()).ok_or(Error::Full)? = Some(rule);
        Ok(())
    }

    /// Take away rule `n`, counted from 1 as they are shown.
    pub fn remove(&mut self, n: usize) -> Result<(), Error> {
        let at = n.checked_sub(1).filter(|&at| at < self.rules().count()).ok_or(Error::Unknown)?;
        self.rules.copy_within(at + 1.., at);
        self.rules[RULES - 1] = None;
        Ok(())
    }

    /// The rules about the program `app`.
    pub fn mask(&self, app: &str) -> Mask {
        self.rules.iter().enumerate()
            .filter(|(_, rule)| rule.is_some_and(|rule| rule.app.is_none_or(|name| name.as_str() == app)))
            .fold(0, |mask, (n, _)| mask | 1 << n)
    }

    /// Read the file's text. One line that cannot be understood may be the
    /// one that was to protect: nothing is taken from such a file.
    pub fn parse(text: &str) -> Result<Self, Error> {
        let mut policy = Self::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split('#').next().unwrap_or("").trim_ascii();
            let bad = Error::Line(n + 1);
            let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
            match verb {
                "" => {}
                "network" => policy.off = match rest { "off" => true, "on" => false, _ => return Err(bad) },
                "app" => {
                    let (name, access) = rest.split_once(' ').ok_or(bad)?;
                    policy.set_access(Name::new(name).ok_or(bad)?, Access::find(access).ok_or(bad)?).map_err(|_| bad)?;
                }
                "rule" => policy.add(Rule::parse(rest).ok_or(bad)?).map_err(|_| bad)?,
                _ => return Err(bad),
            }
        }
        Ok(policy)
    }

    /// What a file's text asks for; one that cannot be read, for nothing.
    pub fn load(text: &[u8]) -> Self {
        core::str::from_utf8(text).ok().and_then(|text| Self::parse(text).ok())
            .unwrap_or(Self { off: true, damaged: true, ..Self::new() })
    }

    /// The file's text, as `parse` reads it.
    pub fn store(&self, out: &mut [u8; FILE_BYTES]) -> usize {
        let mut text = Text { out, len: 0 };
        // Every line fits: `FILE_BYTES` is that of the longest ones.
        let _ = self.write(&mut text);
        text.len
    }

    fn write(&self, text: &mut Text<'_>) -> core::fmt::Result {
        use core::fmt::Write;
        if self.off { text.write_str("network off\n")? }
        for (name, access) in self.apps() { writeln!(text, "app {} {}", name.as_str(), access.name())? }
        for rule in self.rules() { writeln!(text, "rule {rule}")? }
        Ok(())
    }
}

struct Text<'a> {
    out: &'a mut [u8; FILE_BYTES],
    len: usize,
}

impl core::fmt::Write for Text<'_> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let end = self.len + text.len();
        self.out.get_mut(self.len..end).ok_or(core::fmt::Error)?.copy_from_slice(text.as_bytes());
        self.len = end;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(policy: &Policy) -> String {
        let mut out = [0; FILE_BYTES];
        let n = policy.store(&mut out);
        String::from_utf8(out[..n].to_vec()).unwrap()
    }

    fn check(policy: &Policy, app: &str, inward: bool, ip: &str, port: u16) -> bool {
        permits(&policy.filters(), policy.mask(app), inward, ip.parse().unwrap(), port)
    }

    #[test]
    fn the_first_rule_that_names_a_connection_decides() {
        let policy = Policy::parse("rule allow out 10.0.2.2 80 for fetch\nrule block 10.0.0.0/8\nrule block out any 25\nrule block in 2001:db8::/32\n").unwrap();
        assert!(check(&policy, "fetch", false, "10.0.2.2", 80));
        for (app, inward, ip, port) in [("ask", false, "10.0.2.2", 80), ("fetch", false, "10.0.2.2", 81), ("fetch", true, "10.0.2.2", 80),
            ("fetch", false, "10.255.0.1", 80), ("ask", false, "1.1.1.1", 25), ("ask", false, "2001:db8::1", 25), ("ask", true, "2001:db8:ffff::1", 9)] {
            assert!(!check(&policy, app, inward, ip, port), "{app} {ip} {port}");
        }
        for (inward, ip, port) in [(false, "11.0.0.0", 80), (true, "1.1.1.1", 25), (false, "2001:db8::1", 80), (true, "2001:db9::1", 9), (false, "::a00:202", 80)] {
            assert!(check(&policy, "ask", inward, ip, port), "{ip} {port}");
        }
        // Every address of one kind, and none of the other.
        let policy = Policy::parse("rule block 0.0.0.0/0\n").unwrap();
        assert!(!check(&policy, "ask", false, "255.1.2.3", 1) && check(&policy, "ask", false, "2001:db8::1", 1));
    }

    #[test]
    fn the_text_comes_back_as_it_was() {
        let full = "network off\napp fetch allow\napp serve serve-all\napp ask block\nrule block out 10.0.0.0/8\nrule allow any 443 for get\nrule block in fe80::/10 65535\nrule block 2001:db8::1\n";
        let policy = Policy::parse(full).unwrap();
        assert_eq!(text(&policy), full);
        assert_eq!(Policy::parse(&format!("# mine\n\n  {}  # that\r\n", "network off")).unwrap(), Policy { off: true, ..Policy::new() });
        assert_eq!(Policy::parse(""), Ok(Policy::new()));
        assert_eq!(text(&Policy::new()), "");
    }

    #[test]
    fn a_text_that_cannot_be_read_is_refused_whole() {
        for bad in ["network", "network maybe", "app fetch", "app fetch yes", "app a/b allow", "app 12345678901234567 allow", "rule", "rule deny any",
            "rule block", "rule block 10.0.0.1/8", "rule block 10.0.0.0/33", "rule block 10.0.0.0/08", "rule block ::/129", "rule block any 0",
            "rule block any 65536", "rule block any +5", "rule block any 80 fetch", "rule block any for", "rule block any for a b", "rule block host.test", "blok any"] {
            assert_eq!(Policy::parse(&format!("network on\n{bad}\n")), Err(Error::Line(2)), "{bad}");
        }
        for bad in [&b"rule\n"[..], b"\xff"] {
            let policy = Policy::load(bad);
            assert!(policy.off && policy.damaged);
        }
        assert_eq!(Policy::load(b"network off\n"), Policy { off: true, ..Policy::new() });
        let many = "rule block any\n".repeat(RULES + 1);
        assert_eq!(Policy::parse(&many), Err(Error::Line(RULES + 1)));
    }

    #[test]
    fn the_longest_text_fits() {
        let mut policy = Policy { off: true, ..Policy::new() };
        for n in 0..APPS { policy.set_access(Name::new(&format!("{n:0>16}")).unwrap(), Access::ServeAll).unwrap(); }
        assert_eq!(policy.set_access(Name::new("more").unwrap(), Access::Allow), Err(Error::Full));
        let rule = Rule::parse("block out 1111:2222:3333:4444:5555:6666:7777:8800/121 65535 for 1234567890123456").unwrap();
        for _ in 0..RULES { policy.add(rule).unwrap(); }
        assert_eq!(policy.add(rule), Err(Error::Full));
        assert_eq!(Policy::parse(&text(&policy)), Ok(policy));
    }

    #[test]
    fn rules_are_taken_away_by_their_number_and_apps_are_forgotten() {
        let mut policy = Policy::parse("rule block any 1\nrule block any 2\nrule block any 3\n").unwrap();
        assert_eq!(policy.remove(0), Err(Error::Unknown));
        assert_eq!(policy.remove(4), Err(Error::Unknown));
        policy.remove(2).unwrap();
        assert_eq!(text(&policy), "rule block any 1\nrule block any 3\n");
        let app = Name::new("fetch").unwrap();
        policy.set_access(app, Access::Block).unwrap();
        policy.set_access(app, Access::Allow).unwrap();
        assert_eq!((policy.access("fetch"), policy.access("fetc"), policy.apps().count()), (Access::Allow, Access::Ask, 1));
        policy.set_access(app, Access::Ask).unwrap();
        assert_eq!(policy.apps().count(), 0);
        assert_eq!((Access::Ask.step(-1), Access::Block.step(1)), (Access::Block, Access::Ask));
    }
}
