//! What a Bluetooth keyboard or mouse needs to be asked before it tells what
//! is done with it: the HID service (HID over GATT Profile 1.0).
//!
//! Pure logic: attribute messages in, the next question out. It learns which
//! reports the device sends, their numbers and the map that explains them,
//! then has it send them. Nothing the device answers is trusted: every list
//! must go on past the last, and all of them have room for a fixed number.

/// Reports of one device that are listened to.
pub const REPORTS: usize = 8;
/// The longest an attribute may be (Bluetooth Core, volume 3 part F, 3.2.9).
pub const MAP_MAX: usize = 512;
/// The longest question.
pub const QUESTION_MAX: usize = 7;

const ERROR: u8 = 0x01;
const FIND: u8 = 0x04;
const READ_BY_TYPE: u8 = 0x08;
const READ: u8 = 0x0a;
const READ_BLOB: u8 = 0x0c;
const WRITE: u8 = 0x12;

const NOT_FOUND: u8 = 0x0a;
const BAD_OFFSET: u8 = 0x07;
const NOT_LONG: u8 = 0x0b;

const CHARACTERISTIC: u16 = 0x2803;
const REPORT_MAP: u16 = 0x2a4b;
const REPORT: u16 = 0x2a4d;
const CONFIGURATION: u16 = 0x2902;
const REPORT_REFERENCE: u16 = 0x2908;
const NOTIFY: u8 = 0x10;
const INPUT: u8 = 1;

/// One report the device can send.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Report {
    value: u16,
    /// The last handle that is its.
    end: u16,
    /// Turns it on, and tells its number.
    switch: u16,
    reference: u16,
    /// 0 where the map uses no numbers.
    id: u8,
    input: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// Characteristics, from this handle on.
    List(u16),
    /// What belongs to this report, from this handle on.
    Parts(usize, u16),
    Reference(usize),
    Map,
    Switch(usize),
    Ready,
}

/// What an answer led to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    /// Another question is to be sent.
    Ask,
    /// Its reports come from now on.
    Ready,
}

/// One question.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Question {
    bytes: [u8; QUESTION_MAX],
    len: usize,
}

impl Question {
    fn new(parts: &[&[u8]]) -> Self {
        let mut new = Self { bytes: [0; QUESTION_MAX], len: 0 };
        for part in parts {
            new.bytes[new.len..new.len + part.len()].copy_from_slice(part);
            new.len += part.len();
        }
        new
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

#[derive(Clone)]
pub struct Client {
    end: u16,
    step: Step,
    reports: [Report; REPORTS],
    count: usize,
    map_at: u16,
    map: [u8; MAP_MAX],
    map_len: usize,
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

impl Client {
    /// For the HID service with these handles, the last one included.
    pub fn new(start: u16, end: u16) -> Self {
        Self {
            end, step: Step::List(start), reports: [Report::default(); REPORTS], count: 0, map_at: 0,
            map: [0; MAP_MAX], map_len: 0,
        }
    }

    /// What to ask now, if anything.
    pub fn question(&self) -> Option<Question> {
        let of = |index: usize| self.reports[index];
        Some(match self.step {
            Step::List(from) => Question::new(&[
                &[READ_BY_TYPE], &from.to_le_bytes(), &self.end.to_le_bytes(), &CHARACTERISTIC.to_le_bytes(),
            ]),
            Step::Parts(index, from) => Question::new(&[&[FIND], &from.to_le_bytes(), &of(index).end.to_le_bytes()]),
            Step::Reference(index) => Question::new(&[&[READ], &of(index).reference.to_le_bytes()]),
            Step::Map if self.map_len == 0 => Question::new(&[&[READ], &self.map_at.to_le_bytes()]),
            Step::Map => Question::new(&[&[READ_BLOB], &self.map_at.to_le_bytes(), &(self.map_len as u16).to_le_bytes()]),
            Step::Switch(index) => Question::new(&[&[WRITE], &of(index).switch.to_le_bytes(), &[1, 0]]),
            Step::Ready => return None,
        })
    }

    /// The report descriptor, once it is ready.
    pub fn map(&self) -> &[u8] {
        &self.map[..self.map_len]
    }

    /// The number of the report whose value has this handle, if it is one
    /// that was asked for.
    pub fn report(&self, handle: u16) -> Option<u8> {
        let ready = self.step == Step::Ready;
        self.reports[..self.count].iter().find(|report| ready && report.input && report.value == handle).map(|report| report.id)
    }

    /// An answer to the last question, or why the device cannot be used.
    /// `mtu` is the longest message it may send.
    pub fn answer(&mut self, message: &[u8], mtu: usize) -> Result<Progress, &'static str> {
        const BROKEN: &str = "bad_input_answer";
        let question = self.question().ok_or(BROKEN)?;
        let (&code, body) = message.split_first().ok_or(BROKEN)?;
        if code == ERROR {
            let &[asked, _, _, why] = body else { return Err(BROKEN) };
            if asked != question.bytes[0] {
                return Err(BROKEN);
            }
            match (self.step, why) {
                (Step::List(_), NOT_FOUND) => self.listed()?,
                (Step::Parts(index, _), NOT_FOUND) => self.parted(index),
                (Step::Map, BAD_OFFSET | NOT_LONG) if self.map_len != 0 => self.mapped()?,
                (_, 0x05 | 0x08 | 0x0c | 0x0f) => return Err("input_needs_more_security"),
                _ => return Err("input_question_refused"),
            }
        } else if code != question.bytes[0] + 1 {
            return Err(BROKEN);
        } else {
            match self.step {
                Step::List(from) => self.list(from, body)?,
                Step::Parts(index, from) => self.parts(index, from, body)?,
                Step::Reference(index) => {
                    let &[id, kind] = body else { return Err(BROKEN) };
                    (self.reports[index].id, self.reports[index].input) = (id, kind == INPUT);
                    self.after_parts(index);
                }
                Step::Map => {
                    let end = self.map_len + body.len();
                    self.map.get_mut(self.map_len..end).ok_or("input_map_too_long")?.copy_from_slice(body);
                    self.map_len = end;
                    // One that is full may go on.
                    if body.len() + 1 < mtu || end == MAP_MAX {
                        self.mapped()?;
                    }
                }
                Step::Switch(index) => {
                    if !body.is_empty() {
                        return Err(BROKEN);
                    }
                    self.switch(index + 1)?;
                }
                Step::Ready => return Err(BROKEN),
            }
        }
        Ok(if self.step == Step::Ready { Progress::Ready } else { Progress::Ask })
    }

    fn list(&mut self, from: u16, body: &[u8]) -> Result<(), &'static str> {
        const BROKEN: &str = "bad_characteristic_list";
        let (&each, list) = body.split_first().ok_or(BROKEN)?;
        // Handle, properties, the value's handle and its name.
        if !matches!(each, 7 | 21) || list.is_empty() || list.len() % usize::from(each) != 0 {
            return Err(BROKEN);
        }
        let mut next = from;
        for one in list.chunks_exact(each.into()) {
            let (handle, notifies, value) = (le16(one, 0), one[2] & NOTIFY != 0, le16(one, 3));
            if handle < next || value <= handle || value > self.end {
                return Err(BROKEN);
            }
            // What came before ends here.
            if let Some(last) = self.reports[..self.count].last_mut()
                && last.end == self.end
            {
                last.end = handle - 1;
            }
            match le16(one, 5) {
                _ if each != 7 => {}
                REPORT_MAP if self.map_at == 0 => self.map_at = value,
                REPORT if notifies && self.count < REPORTS => {
                    self.reports[self.count] = Report { value, end: self.end, ..Report::default() };
                    self.count += 1;
                }
                _ => {}
            }
            if value == self.end {
                return self.listed();
            }
            next = value + 1;
        }
        self.step = Step::List(next);
        Ok(())
    }

    fn listed(&mut self) -> Result<(), &'static str> {
        if self.map_at == 0 || self.count == 0 {
            return Err("no_input_reports");
        }
        self.look_at(0);
        Ok(())
    }

    /// Look at the parts of this report, or read the map after the last.
    fn look_at(&mut self, index: usize) {
        self.step = match self.reports[..self.count].get(index) {
            // Nothing but its value: it cannot be turned on.
            Some(report) if report.value == report.end => return self.look_at(index + 1),
            Some(report) => Step::Parts(index, report.value + 1),
            None => Step::Map,
        };
    }

    fn parts(&mut self, index: usize, from: u16, body: &[u8]) -> Result<(), &'static str> {
        const BROKEN: &str = "bad_descriptor_list";
        let (&format, list) = body.split_first().ok_or(BROKEN)?;
        let each = match format {
            1 => 4,
            2 => 18,
            _ => return Err(BROKEN),
        };
        if list.is_empty() || list.len() % each != 0 {
            return Err(BROKEN);
        }
        let (mut next, report) = (from, &mut self.reports[index]);
        for one in list.chunks_exact(each) {
            let handle = le16(one, 0);
            if handle < next || handle > report.end {
                return Err(BROKEN);
            }
            match le16(one, 2) {
                CONFIGURATION if each == 4 => report.switch = handle,
                REPORT_REFERENCE if each == 4 => report.reference = handle,
                _ => {}
            }
            if handle == report.end {
                self.parted(index);
                return Ok(());
            }
            next = handle + 1;
        }
        self.step = Step::Parts(index, next);
        Ok(())
    }

    /// All parts of this report are known.
    fn parted(&mut self, index: usize) {
        match self.reports[index] {
            Report { switch: 0, .. } | Report { reference: 0, .. } => self.after_parts(index),
            _ => self.step = Step::Reference(index),
        }
    }

    fn after_parts(&mut self, index: usize) {
        self.look_at(index + 1);
    }

    fn mapped(&mut self) -> Result<(), &'static str> {
        if self.map_len == 0 {
            return Err("input_map_empty");
        }
        self.switch(0)
    }

    /// Turn on the first report from `index` on.
    fn switch(&mut self, index: usize) -> Result<(), &'static str> {
        let inputs = &self.reports[..self.count];
        if !inputs.iter().any(|report| report.input) {
            return Err("no_input_reports");
        }
        let next = (index..self.count).find(|&at| inputs[at].input);
        self.step = next.map_or(Step::Ready, Step::Switch);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{vec, vec::Vec};

    /// A device's attributes: handle, name, value.
    struct Server {
        attributes: Vec<(u16, u16, Vec<u8>)>,
        switched: Vec<u16>,
    }

    fn characteristic(handle: u16, properties: u8, uuid: u16) -> (u16, u16, Vec<u8>) {
        (handle, CHARACTERISTIC, [&[properties][..], &(handle + 1).to_le_bytes(), &uuid.to_le_bytes()].concat())
    }

    const MTU: usize = 23;

    impl Server {
        /// A keyboard with lamps and a mouse in one, and a map of 60 bytes.
        fn new() -> Self {
            Self {
                attributes: vec![
                    characteristic(10, 2, 0x2a4a), (11, 0x2a4a, vec![1; 4]),
                    characteristic(12, 2, REPORT_MAP), (13, REPORT_MAP, (0..60).collect()),
                    characteristic(14, 0x12, REPORT), (15, REPORT, vec![0; 8]), (16, CONFIGURATION, vec![0; 2]), (17, REPORT_REFERENCE, vec![1, 1]),
                    characteristic(18, 0x0e, REPORT), (19, REPORT, vec![0]), (20, REPORT_REFERENCE, vec![1, 2]),
                    characteristic(21, 0x12, REPORT), (22, REPORT, vec![0; 4]), (23, REPORT_REFERENCE, vec![2, 1]), (24, CONFIGURATION, vec![0; 2]),
                    characteristic(25, 4, 0x2a4c), (26, 0x2a4c, vec![0]),
                ],
                switched: vec![],
            }
        }

        fn answer(&mut self, question: &[u8]) -> Vec<u8> {
            let (code, from) = (question[0], le16(question, 1));
            let error = |why| vec![ERROR, code, question[1], question[2], why];
            let value = |handle| self.attributes.iter().find(|a| a.0 == handle).map(|a| a.2.clone());
            match code {
                READ_BY_TYPE => {
                    let list: Vec<u8> = self.attributes.iter().filter(|a| (from..=le16(question, 3)).contains(&a.0) && a.1 == le16(question, 5))
                        .take((MTU - 2) / 7).flat_map(|a| [&a.0.to_le_bytes()[..], &a.2].concat()).collect();
                    if list.is_empty() { error(NOT_FOUND) } else { [&[9, 7][..], &list].concat() }
                }
                FIND => {
                    let list: Vec<u8> = self.attributes.iter().filter(|a| (from..=le16(question, 3)).contains(&a.0))
                        .take(1).flat_map(|a| [a.0.to_le_bytes(), a.1.to_le_bytes()].concat()).collect();
                    if list.is_empty() { error(NOT_FOUND) } else { [&[5, 1][..], &list].concat() }
                }
                READ | READ_BLOB => {
                    let at = if code == READ { 0 } else { le16(question, 3).into() };
                    let value = value(from).unwrap();
                    if at > value.len() { return error(BAD_OFFSET); }
                    let rest = &value[at..];
                    [&[code + 1][..], &rest[..rest.len().min(MTU - 1)]].concat()
                }
                WRITE => {
                    assert_eq!(question[3..], [1, 0]);
                    self.switched.push(from);
                    vec![WRITE + 1]
                }
                _ => panic!("{question:x?}"),
            }
        }

        fn open(&mut self) -> Result<Client, &'static str> {
            let mut client = Client::new(9, 26);
            for _ in 0..100 {
                assert_eq!(client.report(15), None, "not before it is ready");
                let question = client.question().unwrap();
                if client.answer(&self.answer(question.bytes()), MTU)? == Progress::Ready {
                    assert_eq!(client.question(), None);
                    return Ok(client);
                }
            }
            panic!("it never ends")
        }
    }

    #[test]
    fn every_input_report_is_found_and_turned_on() {
        let mut server = Server::new();
        let client = server.open().unwrap();
        assert_eq!(client.map(), (0..60).collect::<Vec<u8>>());
        assert_eq!(server.switched, [16, 24]);
        assert_eq!([15, 19, 22, 13].map(|handle| client.report(handle)), [Some(1), None, Some(2), None]);
    }

    #[test]
    fn a_map_that_fills_its_messages_ends_too() {
        for length in [21, 22, 23, 44, 66, 511, 512] {
            let mut server = Server::new();
            server.attributes[3].2 = vec![7; length];
            assert_eq!(server.open().unwrap().map().len(), length);
        }
        let mut server = Server::new();
        server.attributes[3].2 = vec![];
        assert_eq!(server.open().err(), Some("input_map_empty"));
    }

    #[test]
    fn a_device_without_what_is_needed_is_refused() {
        let without = |handles: &[u16]| {
            let mut server = Server::new();
            server.attributes.retain(|a| !handles.contains(&a.0));
            server.open().err()
        };
        assert_eq!(without(&[12, 13]), Some("no_input_reports"));
        assert_eq!(without(&[14, 21]), Some("no_input_reports"));
        assert_eq!(without(&[16, 24]), Some("no_input_reports"));
        assert_eq!(without(&[17]), None, "the other one is enough");
    }

    #[test]
    fn answers_that_do_not_fit_are_refused() {
        let first = |message: &[u8]| Client::new(9, 26).answer(message, MTU).err();
        assert_eq!(first(&[]), Some("bad_input_answer"));
        assert_eq!(first(&[11, 1]), Some("bad_input_answer"));
        assert_eq!(first(&[ERROR, READ, 0, 0, 10]), Some("bad_input_answer"));
        assert_eq!(first(&[ERROR, READ_BY_TYPE, 9, 0, 15]), Some("input_needs_more_security"));
        assert_eq!(first(&[9, 7]), Some("bad_characteristic_list"));
        // Backwards, a value before its own handle, one beyond the service.
        assert_eq!(first(&[9, 7, 8, 0, 2, 9, 0, 0x4d, 0x2a]), Some("bad_characteristic_list"));
        assert_eq!(first(&[9, 7, 12, 0, 2, 12, 0, 0x4d, 0x2a]), Some("bad_characteristic_list"));
        assert_eq!(first(&[9, 7, 12, 0, 2, 27, 0, 0x4d, 0x2a]), Some("bad_characteristic_list"));
    }

    #[test]
    fn no_answer_panics_and_none_goes_on_for_ever() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut byte = move || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed >> 32) as u8 };
        for _ in 0..20_000 {
            let mut server = Server::new();
            let mut client = Client::new(9, 26);
            let mut asked = 0;
            while let Some(question) = client.question() {
                asked += 1;
                assert!(asked < 200, "{:?}", client.step);
                let mut answer = server.answer(question.bytes());
                if byte() < 60 {
                    let at = usize::from(byte()) % answer.len();
                    answer[at] = byte();
                }
                if client.answer(&answer, MTU).is_err() { break; }
            }
        }
    }
}
