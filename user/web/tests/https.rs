//! The client against a real rustls server over TCP on this machine, and
//! against servers that lie, stop early or are not who they say.
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use rcgen::{BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair};
use rustls::pki_types::{PrivateKeyDer, UnixTime};
use rustls::{ServerConfig, ServerConnection, StreamOwned, SupportedProtocolVersion, version};
use wolfos_web::http::{Address, Answer, Error, Link, clean};
use wolfos_web::tls::{self, Secure, Trust, Wire};

const DAY: Duration = Duration::from_secs(86400);

fn now() -> Option<UnixTime> {
    Some(UnixTime::now())
}

/// A test's own authority, and what it vouches for.
struct Authority {
    issuer: Issuer<'static, KeyPair>,
    pem: String,
}

struct Server {
    chain: Vec<rustls::pki_types::CertificateDer<'static>>,
    key: Vec<u8>,
}

fn authority(name: &str) -> Authority {
    let mut params = CertificateParams::new(Vec::new()).unwrap();
    params.distinguished_name.push(DnType::CommonName, name);
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let key = KeyPair::generate().unwrap();
    let pem = params.self_signed(&key).unwrap().pem();
    Authority { issuer: Issuer::new(params, key), pem }
}

impl Authority {
    fn vouch(&self, name: &str, change: impl FnOnce(&mut CertificateParams)) -> Server {
        let mut params = CertificateParams::new(vec![name.to_string()]).unwrap();
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        change(&mut params);
        let key = KeyPair::generate().unwrap();
        let certificate = params.signed_by(&key, &self.issuer).unwrap();
        Server { chain: vec![certificate.der().clone()], key: key.serialize_der() }
    }
}

impl Server {
    fn config(self, versions: &[&'static SupportedProtocolVersion]) -> Arc<ServerConfig> {
        #[expect(deprecated, reason = "the test's server needs no post-quantum keys")]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let key = PrivateKeyDer::try_from(self.key).unwrap();
        Arc::new(ServerConfig::builder_with_provider(provider).with_protocol_versions(versions).unwrap()
            .with_no_client_auth().with_single_cert(self.chain, key).unwrap())
    }
}

/// What a test does with bytes on their way to the client.
type Meddle = Box<dyn FnMut(&mut [u8], usize) -> usize + Send>;

struct Tcp {
    stream: TcpStream,
    so_far: usize,
    meddle: Meddle,
}

impl Tcp {
    fn to(port: u16) -> Self {
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        Self { stream, so_far: 0, meddle: Box::new(|_, _| usize::MAX) }
    }
}

impl Wire for Tcp {
    fn read(&mut self, into: &mut [u8]) -> Result<usize, u64> {
        // Odd sizes, so that records and lines are cut everywhere.
        let most = into.len().min(1 + self.so_far % 1371);
        let n = self.stream.read(&mut into[..most]).map_err(|_| 104u64)?;
        let keep = (self.meddle)(&mut into[..n], self.so_far).min(n);
        self.so_far += n;
        Ok(keep)
    }
    fn write(&mut self, data: &[u8]) -> Result<(), u64> {
        self.stream.write_all(data).map_err(|_| 104)
    }
}

/// Serve one TLS connection: `answer` gets the request.
fn serve(config: Arc<ServerConfig>, answer: impl FnOnce(&mut StreamOwned<ServerConnection, TcpStream>, Vec<u8>) + Send + 'static)
    -> (u16, JoinHandle<Result<(), std::io::Error>>)
{
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    (port, std::thread::spawn(move || {
        let (tcp, _) = listener.accept()?;
        tcp.set_read_timeout(Some(Duration::from_secs(20)))?;
        let mut tls = StreamOwned::new(ServerConnection::new(config).unwrap(), tcp);
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") {
            if tls.read(&mut byte)? == 0 {
                break;
            }
            request.push(byte[0]);
        }
        answer(&mut tls, request);
        Ok(())
    }))
}

fn trusting(authority: &Authority) -> Arc<rustls::ClientConfig> {
    let mut trust = Trust::with_clock(now);
    assert_eq!(trust.also(authority.pem.as_bytes()).unwrap(), 1);
    trust.config().unwrap()
}

fn body(answer: &mut Answer<Tcp>) -> Result<Vec<u8>, Error> {
    let (mut whole, mut part) = (Vec::new(), [0; 777]);
    loop {
        match answer.read(&mut part)? {
            0 => return Ok(whole),
            n => whole.extend_from_slice(&part[..n]),
        }
    }
}

fn page() -> Vec<u8> {
    (0..200_000u32).map(|n| (n.wrapping_mul(2654435761) >> 24) as u8).collect()
}

#[test]
fn a_page_comes_whole_over_both_protocols() {
    for (versions, name) in [(&[&version::TLS13][..], "TLS 1.3"), (&[&version::TLS12], "TLS 1.2")] {
        let ours = authority("ours");
        let config = ours.vouch("wolfos.test", |_| {}).config(versions);
        let (port, server) = serve(config, |tls, request| {
            let text = String::from_utf8(request).unwrap();
            assert!(text.starts_with("GET /a?b HTTP/1.1\r\nHost: wolfos.test:4430\r\n"), "{text}");
            assert!(text.contains("\r\nConnection: close\r\n"));
            write!(tls, "HTTP/1.1 200 Fine\r\nContent-Length: 200000\r\n\r\n").unwrap();
            tls.write_all(&page()).unwrap();
            tls.conn.send_close_notify();
            tls.flush().unwrap();
        });
        let secure = Secure::open(Tcp::to(port), "wolfos.test", trusting(&ours)).unwrap();
        assert_eq!(secure.agreed().0, name);
        let address = Address::parse("https://wolfos.test:4430/a?b#c").unwrap();
        let mut answer = Answer::get(Link::Secure(secure), &address).unwrap();
        assert_eq!((answer.status, answer.header("content-length")), (200, Some("200000")));
        assert!(body(&mut answer).unwrap() == page());
        answer.close();
        server.join().unwrap().unwrap();
    }
}

/// Why a handshake with `server` as `name` was refused, and that the server
/// was told.
fn refused(config: Arc<ServerConfig>, name: &str, trust: Arc<rustls::ClientConfig>) -> String {
    let (why, told) = both_ends(config, name, trust);
    assert!(told.contains("alert"), "{told}");
    why
}

/// What the client, then the server, makes of a refused handshake.
fn both_ends(config: Arc<ServerConfig>, name: &str, trust: Arc<rustls::ClientConfig>) -> (String, String) {
    let (port, server) = serve(config, |_, _| panic!("a refused server got a request"));
    let why = Secure::open(Tcp::to(port), name, trust).err().expect("refused");
    let told = server.join().unwrap().unwrap_err().to_string();
    (why.to_string(), told)
}

#[test]
fn a_server_that_cannot_prove_its_name_is_refused() {
    let (ours, other) = (authority("ours"), authority("another"));
    let both = [&version::TLS13, &version::TLS12];
    for versions in [&both[..1], &both[1..]] {
        let good = |change: fn(&mut CertificateParams)| ours.vouch("wolfos.test", change).config(versions);
        assert_eq!(refused(good(|_| {}), "wolf0s.test", trusting(&ours)), "the server's certificate is for another name");
        assert_eq!(refused(good(|_| {}), "sub.wolfos.test", trusting(&ours)), "the server's certificate is for another name");
        assert_eq!(refused(good(|_| {}), "127.0.0.1", trusting(&ours)), "the server's certificate is for another name");
        assert_eq!(refused(good(|_| {}), "wolfos.test", trusting(&other)), "nobody trusted vouches for the server's certificate");
        assert_eq!(refused(good(|_| {}), "wolfos.test", Trust::with_clock(now).config().unwrap()),
            "nobody trusted vouches for the server's certificate");
        assert_eq!(refused(good(|p| p.not_after = (SystemTime::now() - DAY).into()), "wolfos.test", trusting(&ours)),
            "the server's certificate has expired");
        assert_eq!(refused(good(|p| p.not_before = (SystemTime::now() + DAY).into()), "wolfos.test", trusting(&ours)),
            "the server's certificate is not valid yet");
        assert_eq!(refused(good(|p| p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth]), "wolfos.test", trusting(&ours)),
            "the certificate is not one for a server");
        // An authority that only calls itself ours.
        let forger = authority("ours").vouch("wolfos.test", |_| {}).config(versions);
        assert_eq!(refused(forger, "wolfos.test", trusting(&ours)), "the server's certificate is forged");
        // One it signed for itself.
        let key = KeyPair::generate().unwrap();
        let own = CertificateParams::new(vec!["wolfos.test".into()]).unwrap().self_signed(&key).unwrap();
        let own = Server { chain: vec![own.der().clone()], key: key.serialize_der() }.config(versions);
        assert_eq!(refused(own, "wolfos.test", trusting(&ours)), "nobody trusted vouches for the server's certificate");
        // A chain whose middle may vouch for nobody.
        let leaf_key = KeyPair::generate().unwrap();
        let mut middle = CertificateParams::new(vec!["evil.test".into()]).unwrap();
        middle.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let middle_certificate = middle.signed_by(&leaf_key, &ours.issuer).unwrap();
        let false_authority = Authority { issuer: Issuer::new(middle, leaf_key), pem: String::new() };
        let mut chain = false_authority.vouch("wolfos.test", |_| {});
        chain.chain.push(middle_certificate.der().clone());
        let why = refused(chain.config(versions), "wolfos.test", trusting(&ours));
        assert!(why.contains("certificate"), "{why}");
    }
    // Without a clock nothing can be checked; that is the client's own
    // trouble, and the server only sees it leave.
    let mut trust = Trust::with_clock(|| None);
    trust.also(ours.pem.as_bytes()).unwrap();
    let config = ours.vouch("wolfos.test", |_| {}).config(&both);
    let (why, told) = both_ends(config, "wolfos.test", trust.config().unwrap());
    assert_eq!((why.as_str(), told.as_str()), ("the time is not known, so no certificate can be checked", "unexpected end of file"));
}

#[test]
fn addresses_are_proven_too_and_nonsense_names_are_not_asked_for() {
    let ours = authority("ours");
    let config = ours.vouch("10.0.2.2", |_| {}).config(&[&version::TLS13]);
    let (port, server) = serve(config, |_, _| {});
    drop(Secure::open(Tcp::to(port), "10.0.2.2", trusting(&ours)).unwrap());
    let _ = server.join().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    for name in ["", "a b", "a..b", "ü.test"] {
        assert!(matches!(Secure::open(Tcp::to(port), name, trusting(&ours)), Err(tls::Error::Name)), "{name}");
    }
    for pem in [&b"nothing"[..], b"", b"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n"] {
        assert!(matches!(Trust::with_clock(now).also(pem), Err(tls::Error::Authority)));
    }
}

/// Fetch a page of a server that sends `length`, half of it, and stops.
fn meddled(meddle: Meddle, say_goodbye: bool, length: &'static str) -> Result<Vec<u8>, Error> {
    let ours = authority("ours");
    let config = ours.vouch("wolfos.test", |_| {}).config(&[&version::TLS13]);
    let (port, server) = serve(config, move |tls, _| {
        let _ = write!(tls, "HTTP/1.1 200 Fine\r\n{length}\r\n");
        let _ = tls.write_all(&[b'x'; 5000]);
        if say_goodbye {
            tls.conn.send_close_notify();
        }
        let _ = tls.flush();
        let _ = tls.sock.shutdown(std::net::Shutdown::Write);
        let _ = tls.sock.read(&mut [0; 4096]);
    });
    let mut wire = Tcp::to(port);
    wire.meddle = meddle;
    let result = Secure::open(wire, "wolfos.test", trusting(&ours)).map_err(Error::from)
        .and_then(|secure| Answer::get(Link::Secure(secure), &Address::parse("wolfos.test").unwrap()))
        .and_then(|mut answer| {
            let whole = body(&mut answer);
            answer.close();
            whole
        });
    let _ = server.join().unwrap();
    result
}

#[test]
fn an_answer_changed_or_cut_on_the_way_is_never_taken_for_whole() {
    let through = || -> Meddle { Box::new(|_, _| usize::MAX) };
    // The end the server declared is the end; a connection that only stops
    // may have been cut by anyone.
    assert_eq!(meddled(through(), true, "").unwrap(), [b'x'; 5000]);
    assert!(matches!(meddled(through(), false, ""), Err(Error::CutOff)));
    assert!(matches!(meddled(through(), true, "Content-Length: 10000\r\n"), Err(Error::CutOff)));
    assert_eq!(meddled(through(), false, "Content-Length: 5000\r\n").unwrap(), [b'x'; 5000]);
    // One bit flipped anywhere behind the first bytes of the handshake. How long
    // a certificate is differs, so what is hit is not always the same.
    let mut refused = 0;
    for at in (0..5600usize).step_by(211) {
        let (flip, was_version) = flipped(move |pos, _| pos == at);
        match meddled(flip, true, "") {
            Err(_) => refused += 1,
            // Nothing depends on that one, as below.
            Ok(whole) if was_version.load(SeqCst) => {
                assert_eq!(whole, [b'x'; 5000]);
                refused += 1;
            }
            Ok(whole) => panic!("bit at {at} changed unnoticed: {} bytes", whole.len()),
        }
    }
    assert_eq!(refused, 27);
}

/// Flips a bit of every byte that `which` picks, by its place in all and in its
/// record. Says whether one was the second of a record's `legacy_record_version`.
fn flipped(which: impl Fn(usize, usize) -> bool + Send + 'static) -> (Meddle, Arc<AtomicBool>) {
    let was_version = Arc::new(AtomicBool::new(false));
    let (said, mut record, mut length) = (was_version.clone(), 0, 0);
    let flip = move |bytes: &mut [u8], so_far: usize| {
        for (pos, byte) in (so_far..).zip(bytes) {
            if pos >= 5 && pos == record + 5 + length {
                (record, length) = (pos, 0);
            }
            let inside = pos - record;
            if matches!(inside, 3 | 4) {
                length = length << 8 | usize::from(*byte);
            }
            if which(pos, inside) {
                *byte ^= 0x10;
                said.fetch_or(inside == 2, SeqCst);
            }
        }
        usize::MAX
    };
    (Box::new(flip), was_version)
}

/// TLS 1.3 has a version in every record that "MUST be ignored for all purposes"
/// (RFC 8446, 5.1). Changing it changes nothing: neither what is read nor what
/// is accepted. Its first byte still has to be right for rustls.
#[test]
fn the_version_that_means_nothing_changes_nothing() {
    let (flip, was_version) = flipped(|_, inside| inside == 2);
    assert_eq!(meddled(flip, true, "").unwrap(), [b'x'; 5000]);
    assert!(was_version.load(SeqCst));
    for other in [0, 1, 4, 5] {
        let (flip, _) = flipped(move |_, inside| inside == other);
        assert!(meddled(flip, true, "").is_err(), "{other}");
    }
}

/// What the client makes of `answer` over an open connection.
fn plain(answer: &'static [u8]) -> Result<(u16, Vec<u8>), Error> {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\n") && tcp.read(&mut byte).unwrap() == 1 {
            request.push(byte[0]);
        }
        let _ = tcp.write_all(answer);
        request
    });
    let result = Answer::get(Link::Plain(Tcp::to(port)), &Address::parse("http://a.test").unwrap())
        .and_then(|mut answer| Ok((answer.status, body(&mut answer)?)));
    assert!(server.join().unwrap().starts_with(b"GET / HTTP/1.1\r\nHost: a.test\r\n"));
    result
}

#[test]
fn answers_are_read_one_way_or_refused() {
    let fine: &[(&[u8], u16, &[u8])] = &[
        (b"HTTP/1.1 200 OK\r\n\r\nto the end", 200, b"to the end"),
        (b"HTTP/1.0 404\r\nContent-Length: 4\r\n\r\ngone and more", 404, b"gone"),
        (b"HTTP/1.1 200 OK\nContent-Length: 2\nContent-Length: 2\n\nok", 200, b"ok"),
        (b"HTTP/1.1 200 OK\r\nTransfer-Encoding: Chunked\r\n\r\n5;x=y\r\nhello\r\n00A\r\n, chunked!\r\n0\r\nT: x\r\n\r\n", 200, b"hello, chunked!"),
        (b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 204 None\r\n\r\nrest", 204, b""),
        (b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n", 200, b""),
    ];
    for (answer, status, whole) in fine {
        assert_eq!(plain(answer).unwrap(), (*status, whole.to_vec()), "{}", String::from_utf8_lossy(answer));
    }
    let not_http: &[&[u8]] = &[
        b"SSH-2.0-x\r\n\r\n", b"HTTP/2 200 OK\r\n\r\n", b"HTTP/1.1 20 OK\r\n\r\n", b"HTTP/1.1 099 OK\r\n\r\n", b"half a line",
        b"HTTP/1.1 200 OK\r\nno colon\r\n\r\n", b"HTTP/1.1 200 OK\r\nname : v\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello!",
        b"HTTP/1.1 200 OK\r\nContent-Length: +5\r\n\r\nhello", b"HTTP/1.1 200 OK\r\nContent-Length: 5, 5\r\n\r\nhello",
        b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999999999999999\r\n\r\nhello",
        b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n-5\r\nhello\r\n0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhelloX\r\n0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\nhello",
    ];
    for answer in not_http {
        assert!(matches!(plain(answer), Err(Error::NotHttp)), "{}", String::from_utf8_lossy(answer));
    }
    for answer in [&b""[..], b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nhello",
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhel"]
    {
        assert!(matches!(plain(answer), Err(Error::CutOff)), "{}", String::from_utf8_lossy(answer));
    }
    // A head without end.
    let long: &'static [u8] = Box::leak([&b"HTTP/1.1 200 OK\r\n"[..], &b"a: b\r\n".repeat(20_000)].concat().into_boxed_slice());
    assert!(matches!(plain(long), Err(Error::NotHttp)));
}

#[test]
fn addresses_are_taken_apart_and_followed() {
    let parsed = |text: &str| Address::parse(text).map(|address| address.to_string());
    for (text, whole) in [
        ("wolfos.test", "https://wolfos.test/"), ("HTTP://A.Test:80", "http://a.test/"), ("a.test:8443/x?y#z", "https://a.test:8443/x?y"),
        ("https://a.test.?q", "https://a.test/?q"), ("http://10.0.2.2:81/http://b/", "http://10.0.2.2:81/http://b/"),
        ("a.test/?u=http://b", "https://a.test/?u=http://b"),
    ] {
        assert_eq!(parsed(text).as_deref(), Some(whole), "{text}");
    }
    for text in ["", "ftp://a", "https://", "a b", "https://bank.test@evil.test/", "a:0", "a:65536", "a:+1", "a:", "a\r\nX: y", "ü.test", "[::1]", "a_b"] {
        assert_eq!(parsed(text), None, "{text}");
    }
    let here = Address::parse("https://a.test/x/y/z?q").unwrap();
    for (to, whole) in [
        ("/n", "https://a.test/n"), ("n", "https://a.test/x/y/n"), ("../n?r#s", "https://a.test/x/n?r"), ("../../../..", "https://a.test/"),
        ("?r", "https://a.test/x/y/z?r"), ("//b.test/n", "https://b.test/n"), ("https://b.test", "https://b.test/"), ("./", "https://a.test/x/y/"),
    ] {
        assert_eq!(here.follow(to).map(|address| address.to_string()).as_deref(), Some(whole), "{to}");
    }
    // Never from a secret page to an open one; never out of a line.
    for to in ["http://a.test/n", "javascript:alert(1)", "/a b", "/a\r\nX: y", "file:///etc"] {
        assert_eq!(here.follow(to), None, "{to}");
    }
    assert!(Address::parse("http://a.test").unwrap().follow("http://b.test").is_some());
    // Where a person asks to go is another matter.
    assert_eq!(here.join("http://b.test/n").map(|address| address.to_string()).as_deref(), Some("http://b.test/n"));
    assert_eq!(here.join("javascript:alert(1)"), None);
    assert_eq!(clean(" /a b/ş\n?q=\"%41\" "), "/a%20b/%C5%9F?q=%22%41%22");
}

#[test]
fn a_form_is_sent_as_a_body() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        let mut request = Vec::new();
        let mut byte = [0];
        while !request.ends_with(b"\r\n\r\nq=a+b") && tcp.read(&mut byte).unwrap() == 1 {
            request.push(byte[0]);
        }
        tcp.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").unwrap();
        String::from_utf8(request).unwrap()
    });
    let mut answer = Answer::ask(Link::Plain(Tcp::to(port)), &Address::parse("http://a.test/f").unwrap(), Some("q=a+b"), Some("id=1; b=2")).unwrap();
    assert_eq!(body(&mut answer).unwrap(), b"ok");
    let request = server.join().unwrap();
    assert!(request.starts_with("POST /f HTTP/1.1\r\nHost: a.test\r\n"), "{request}");
    assert!(request.contains("\r\nCookie: id=1; b=2\r\n"), "{request}");
    assert!(request.contains("\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: 5\r\n"), "{request}");
}
