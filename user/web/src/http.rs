//! HTTP/1.1, as a client: addresses, one request a connection, and the
//! answer's head and body, whichever way its length is told.
//!
//! A server is not trusted to be right: what is not HTTP, is too long, or
//! can be read two ways is refused rather than guessed at.
use alloc::{string::String, vec::Vec};
use core::fmt;

use crate::tls::{self, Secure, Wire};

/// The longest address, and an answer's longest head.
pub const MOST_ADDRESS: usize = 2048;
const MOST_HEAD: usize = 32 * 1024;

#[derive(Debug)]
pub enum Error {
    /// Not an `http://` or `https://` address this can ask for.
    Address,
    Tls(tls::Error),
    /// The connection failed, with this error number.
    Wire(u64),
    /// The answer is not HTTP.
    NotHttp,
    /// The answer ended before it was whole.
    CutOff,
}

impl From<tls::Error> for Error {
    fn from(error: tls::Error) -> Self {
        match error {
            tls::Error::Wire(why) => Error::Wire(why),
            tls::Error::CutOff => Error::CutOff,
            error => Error::Tls(error),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Address => f.write_str("not an address of a page"),
            Error::Tls(why) => why.fmt(f),
            Error::Wire(_) => f.write_str("the connection failed"),
            Error::NotHttp => f.write_str("the answer is not HTTP"),
            Error::CutOff => f.write_str("the answer was cut off"),
        }
    }
}

/// `http://` or `https://`, a host, maybe a port, and the rest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    /// From the first `/`, without a fragment.
    pub path: String,
}

impl Address {
    /// An address as it is typed; without a scheme it is an `https` one.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() > MOST_ADDRESS || !text.bytes().all(|b| (0x21..0x7f).contains(&b)) {
            return None;
        }
        let (secure, rest) = match text.split_once("://") {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => (true, rest),
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => (false, rest),
            Some((scheme, _)) if !scheme.contains(['/', '?', '#']) => return None,
            _ => (true, text),
        };
        let rest = rest.split('#').next()?;
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (place, path) = rest.split_at(end);
        // A name and password in an address mislead; none is ever sent.
        if place.contains('@') {
            return None;
        }
        let (host, port) = match place.rsplit_once(':') {
            Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => {
                (host, port.parse().ok().filter(|&port| port != 0)?)
            }
            Some(_) => return None,
            None => (place, if secure { 443 } else { 80 }),
        };
        let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
        if host.is_empty() || host.len() > 253 || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.')) {
            return None;
        }
        let mut whole = String::new();
        if !path.starts_with('/') {
            whole.push('/');
        }
        whole.push_str(path);
        Some(Self { secure, host, port, path: whole })
    }

    /// Where a `Location` leads from here: a whole address, or a path here.
    /// Never from a secret page to one that can be read on the way.
    pub fn follow(&self, location: &str) -> Option<Self> {
        self.join(location).filter(|next| next.secure || !self.secure)
    }

    /// Where `location`, as a page here writes it, is: for a person who asks
    /// to go there.
    pub fn join(&self, location: &str) -> Option<Self> {
        Some(if let Some(rest) = location.strip_prefix("//") {
            let mut whole = String::from(if self.secure { "https://" } else { "http://" });
            whole.push_str(rest);
            Self::parse(&whole)?
        } else if location.split(['/', '?', '#']).next()?.contains(':') {
            Self::parse(location)?
        } else {
            let base = self.path.split('?').next()?;
            let mut path = String::new();
            if location.starts_with('?') {
                path.push_str(base);
            } else if !location.starts_with('/') {
                path.push_str(&base[..base.rfind('/')? + 1]);
            }
            path.push_str(location.split('#').next()?);
            if path.len() > MOST_ADDRESS || !path.bytes().all(|b| (0x21..0x7f).contains(&b)) {
                return None;
            }
            Self { path: tidy(&path), ..self.clone() }
        })
    }
}

/// An address as pages write it, as it is sent: blanks and letters of other
/// alphabets by their bytes' numbers, line ends not at all.
pub fn clean(text: &str) -> String {
    let mut out = String::new();
    for b in text.trim_matches(|c: char| c <= ' ').bytes().filter(|b| !matches!(b, b'\t' | b'\n' | b'\r')) {
        if (0x21..0x7f).contains(&b) && !matches!(b, b'"' | b'<' | b'>') {
            out.push(b.into());
        } else {
            let _ = fmt::Write::write_fmt(&mut out, format_args!("%{b:02X}"));
        }
    }
    out
}

/// `path` without `.` and `..` steps, as RFC 3986 5.2.4 takes them out.
fn tidy(path: &str) -> String {
    let (path, query) = path.split_at(path.find('?').unwrap_or(path.len()));
    let mut kept: Vec<&str> = Vec::new();
    let mut parts = path.split('/').skip(1).peekable();
    while let Some(part) = parts.next() {
        let last = parts.peek().is_none();
        match part {
            "." if last => kept.push(""),
            "." => {}
            ".." => {
                kept.pop();
                if last {
                    kept.push("");
                }
            }
            part => kept.push(part),
        }
    }
    let mut whole = String::new();
    for part in kept {
        whole.push('/');
        whole.push_str(part);
    }
    if whole.is_empty() {
        whole.push('/');
    }
    whole + query
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}://{}", if self.secure { "https" } else { "http" }, self.host)?;
        if self.port != if self.secure { 443 } else { 80 } {
            write!(f, ":{}", self.port)?;
        }
        f.write_str(&self.path)
    }
}

/// A connection to a web server: open for all to read, or not.
pub enum Link<W: Wire> {
    Plain(W),
    Secure(Secure<W>),
}

impl<W: Wire> Link<W> {
    fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        match self {
            Link::Plain(wire) => wire.write(data).map_err(Error::Wire),
            Link::Secure(tls) => Ok(tls.write(data)?),
        }
    }
    fn read(&mut self, into: &mut [u8]) -> Result<usize, Error> {
        match self {
            Link::Plain(wire) => wire.read(into).map_err(Error::Wire),
            Link::Secure(tls) => Ok(tls.read(into)?),
        }
    }
}

/// How the answer says where its body ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Length {
    /// This many bytes to go.
    Bytes(u64),
    /// This many to go of the chunk at hand; `true` once one was read, whose
    /// line end comes first.
    Chunks(u64, bool),
    /// When the connection ends.
    End,
    Over,
}

/// What is asked of a server.
#[derive(Clone, Copy, Debug)]
pub struct Request<'a> {
    pub method: &'a str,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: Option<&'a str>,
    pub cookies: Option<&'a str>,
}

/// An answer whose head has come. `read` gives its body.
pub struct Answer<W: Wire> {
    link: Link<W>,
    pub status: u16,
    head: Vec<u8>,
    /// What came after the head and is not used yet.
    ahead: Vec<u8>,
    at: usize,
    length: Length,
}

/// A header's value without the blanks around it.
fn trimmed(value: &[u8]) -> Option<&str> {
    core::str::from_utf8(value).ok().map(|value| value.trim_matches([' ', '\t']))
}

/// Each header's name and value; `None` for one that is not a header.
fn headers(head: &[u8]) -> impl Iterator<Item = Option<(&str, &str)>> {
    head.split(|&b| b == b'\n').skip(1).filter_map(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        (!line.is_empty()).then(|| {
            let colon = line.iter().position(|&b| b == b':')?;
            let name = core::str::from_utf8(&line[..colon]).ok()?;
            let token = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
            // A value in another alphabet is not one this asks about.
            token.then(|| (name, trimmed(&line[colon + 1..]).unwrap_or("")))
        })
    })
}

impl<W: Wire> Answer<W> {
    /// Ask `link`, connected to it, for the page at `address`.
    pub fn get(link: Link<W>, address: &Address) -> Result<Self, Error> {
        Self::ask(link, address, None, None)
    }

    /// The same, or send it `form`, fields as `application/x-www-form-urlencoded`,
    /// and with what a [`crate::cookies::Jar`] gives for it.
    pub fn ask(link: Link<W>, address: &Address, form: Option<&str>, cookies: Option<&str>) -> Result<Self, Error> {
        let kind = [("Content-Type", "application/x-www-form-urlencoded")];
        let headers = if form.is_some() { &kind[..] } else { &[] };
        Self::request(link, address, &Request { method: if form.is_some() { "POST" } else { "GET" }, headers, body: form, cookies })
    }

    /// Ask in any way.
    pub fn request(mut link: Link<W>, address: &Address, asked: &Request<'_>) -> Result<Self, Error> {
        let token = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
        if !token(asked.method) {
            return Err(Error::Address);
        }
        let mut request = String::new();
        let port = address.port != if address.secure { 443 } else { 80 };
        fmt::Write::write_fmt(&mut request, format_args!("{} {} HTTP/1.1\r\nHost: {}", asked.method, address.path, address.host))
            .and_then(|()| if port { fmt::Write::write_fmt(&mut request, format_args!(":{}", address.port)) } else { Ok(()) })
            .map_err(|_| Error::Address)?;
        request.push_str("\r\nUser-Agent: WolfOS\r\n");
        if !asked.headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("accept")) {
            request.push_str("Accept: */*\r\n");
        }
        request.push_str("Accept-Encoding: identity\r\nConnection: close\r\n");
        let cookies = asked.cookies.map(|cookies| ("Cookie", cookies));
        for (name, value) in cookies.into_iter().chain(asked.headers.iter().copied()) {
            // Nothing in it may begin another header.
            if !token(name) || value.bytes().any(|b| b < b' ' && b != b'\t' || b == 0x7f) {
                return Err(Error::Address);
            }
            fmt::Write::write_fmt(&mut request, format_args!("{name}: {value}\r\n")).map_err(|_| Error::Address)?;
        }
        if let Some(body) = asked.body {
            fmt::Write::write_fmt(&mut request, format_args!("Content-Length: {}\r\n", body.len())).map_err(|_| Error::Address)?;
        }
        request.push_str("\r\n");
        request.push_str(asked.body.unwrap_or(""));
        link.write(request.as_bytes())?;
        let mut answer = Self { link, status: 0, head: Vec::new(), ahead: Vec::new(), at: 0, length: Length::Over };
        // 1xx answers are told before the real one.
        for _ in 0..8 {
            answer.take_head()?;
            if !(100..200).contains(&answer.status) {
                // Only its head was asked for.
                answer.length = if asked.method == "HEAD" { Length::Over } else { answer.measure()? };
                return Ok(answer);
            }
        }
        Err(Error::NotHttp)
    }

    /// More of the connection behind `ahead`; whether there was any.
    fn more(&mut self) -> Result<bool, Error> {
        if self.at != 0 {
            self.ahead.drain(..self.at);
            self.at = 0;
        }
        let had = self.ahead.len();
        self.ahead.resize(had + 4096, 0);
        let read = self.link.read(&mut self.ahead[had..]);
        self.ahead.truncate(had + *read.as_ref().unwrap_or(&0));
        Ok(read? != 0)
    }

    fn take_head(&mut self) -> Result<(), Error> {
        let end = loop {
            let have = &self.ahead[self.at..];
            // The end is an empty line, whichever way lines end.
            let end = have.iter().enumerate().filter(|(_, b)| **b == b'\n').find_map(|(at, _)| {
                let rest = &have[at + 1..];
                if rest.starts_with(b"\r\n") { Some(at + 3) } else if rest.starts_with(b"\n") { Some(at + 2) } else { None }
            });
            match end {
                Some(end) if end <= MOST_HEAD => break end,
                None if have.len() < MOST_HEAD => {}
                _ => return Err(Error::NotHttp),
            }
            if !self.more()? {
                return Err(if self.ahead.is_empty() { Error::CutOff } else { Error::NotHttp });
            }
        };
        self.head = self.ahead[self.at..self.at + end].to_vec();
        self.at += end;
        let line = self.head.split(|&b| b == b'\n').next().and_then(trimmed).ok_or(Error::NotHttp)?;
        let line = line.trim_end_matches('\r').strip_prefix("HTTP/1.").ok_or(Error::NotHttp)?;
        let line = line.strip_prefix(['0', '1']).and_then(|line| line.strip_prefix(' ')).ok_or(Error::NotHttp)?;
        let code = line.split(' ').next().filter(|code| code.len() == 3 && code.bytes().all(|b| b.is_ascii_digit()));
        self.status = code.and_then(|code| code.parse().ok()).filter(|&code| code >= 100).ok_or(Error::NotHttp)?;
        if headers(&self.head).any(|header| header.is_none()) {
            return Err(Error::NotHttp);
        }
        Ok(())
    }

    /// All headers but cookies, which are nobody's business but the jar's.
    pub fn all_headers(&self) -> impl Iterator<Item = (&str, &str)> {
        headers(&self.head).flatten().filter(|(name, _)| !name.eq_ignore_ascii_case("set-cookie") && !name.eq_ignore_ascii_case("set-cookie2"))
    }

    /// The first header `name`'s value.
    pub fn header(&self, name: &str) -> Option<&str> {
        headers(&self.head).flatten().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value)
    }

    /// The values of every header `name`.
    pub fn headers<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        headers(&self.head).flatten().filter(move |(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value)
    }

    /// How the body's length is told (RFC 9112 6.3). Two ways at once, or
    /// two lengths, are how one answer is passed off as another: refused.
    fn measure(&self) -> Result<Length, Error> {
        if self.status == 204 || self.status == 304 {
            return Ok(Length::Over);
        }
        let (mut length, mut chunked) = (None, false);
        for (name, value) in headers(&self.head).flatten() {
            if name.eq_ignore_ascii_case("transfer-encoding") {
                if chunked || !value.eq_ignore_ascii_case("chunked") {
                    return Err(Error::NotHttp);
                }
                chunked = true;
            } else if name.eq_ignore_ascii_case("content-length") {
                let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
                let value: u64 = value.parse().ok().filter(|_| digits).ok_or(Error::NotHttp)?;
                if length.is_some_and(|length| length != value) {
                    return Err(Error::NotHttp);
                }
                length = Some(value);
            }
        }
        match (chunked, length) {
            (true, None) => Ok(Length::Chunks(0, false)),
            (true, Some(_)) => Err(Error::NotHttp),
            (false, Some(0)) => Ok(Length::Over),
            (false, Some(length)) => Ok(Length::Bytes(length)),
            (false, None) => Ok(Length::End),
        }
    }

    /// The next line, without its end.
    fn line(&mut self) -> Result<Vec<u8>, Error> {
        loop {
            let have = &self.ahead[self.at..];
            if let Some(end) = have.iter().position(|&b| b == b'\n') {
                let line = have[..end].strip_suffix(b"\r").unwrap_or(&have[..end]).to_vec();
                self.at += end + 1;
                return Ok(line);
            }
            if have.len() > 1024 {
                return Err(Error::NotHttp);
            }
            if !self.more()? {
                return Err(Error::CutOff);
            }
        }
    }

    /// The next chunk's length; its extensions say nothing to a client.
    fn chunk(&mut self, read_one: bool) -> Result<u64, Error> {
        if read_one && !self.line()?.is_empty() {
            return Err(Error::NotHttp);
        }
        let line = self.line()?;
        let size = line.split(|&b| b == b';').next().and_then(trimmed).ok_or(Error::NotHttp)?;
        if size.is_empty() || size.len() > 15 || !size.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::NotHttp);
        }
        u64::from_str_radix(size, 16).map_err(|_| Error::NotHttp)
    }

    /// More of the body; 0 once it was whole.
    pub fn read(&mut self, into: &mut [u8]) -> Result<usize, Error> {
        let left = match self.length {
            Length::Over => return Ok(0),
            _ if into.is_empty() => return Ok(0),
            Length::Bytes(left) => left,
            Length::End => u64::MAX,
            Length::Chunks(0, read_one) => {
                let size = self.chunk(read_one)?;
                if size == 0 {
                    // What follows the last chunk ends with an empty line.
                    for _ in 0..64 {
                        if self.line()?.is_empty() {
                            self.length = Length::Over;
                            return Ok(0);
                        }
                    }
                    return Err(Error::NotHttp);
                }
                self.length = Length::Chunks(size, true);
                size
            }
            Length::Chunks(left, _) => left,
        };
        if self.at == self.ahead.len() && !self.more()? {
            if self.length != Length::End {
                return Err(Error::CutOff);
            }
            self.length = Length::Over;
            return Ok(0);
        }
        let have = &self.ahead[self.at..];
        let n = into.len().min(have.len()).min(usize::try_from(left).unwrap_or(usize::MAX));
        into[..n].copy_from_slice(&have[..n]);
        self.at += n;
        self.length = match self.length {
            Length::Bytes(left) if left == n as u64 => Length::Over,
            Length::Bytes(left) => Length::Bytes(left - n as u64),
            Length::Chunks(left, _) => Length::Chunks(left - n as u64, true),
            other => other,
        };
        Ok(n)
    }

    pub fn link(&self) -> &Link<W> {
        &self.link
    }

    /// Say goodbye.
    pub fn close(self) {
        if let Link::Secure(tls) = self.link {
            let _ = tls.close();
        }
    }
}
