//! Rust's own library on macOS, for scripts/qemu_desktop_mac_smoke.py: threads,
//! panics that are caught, files, time, sockets and processes as every program in Rust
//! has them. Ends with 49.

use std::{
    collections::HashMap,
    env, fs,
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    net::{Shutdown, TcpListener, TcpStream, ToSocketAddrs, UdpSocket},
    os::unix::net::UnixStream,
    panic,
    process::{Command, Stdio, exit},
    sync::{Arc, Barrier, Condvar, Mutex, OnceLock, RwLock, atomic::{AtomicUsize, Ordering}, mpsc},
    thread,
    time::{Duration, Instant, SystemTime},
};

static GONE: AtomicUsize = AtomicUsize::new(0);
struct Counted;
impl Drop for Counted {
    fn drop(&mut self) {
        GONE.fetch_add(1, Ordering::Relaxed);
    }
}

#[inline(never)]
fn deep(depth: u32) -> u32 {
    let _here = Counted;
    if depth == 0 {
        panic!("at the bottom");
    }
    deep(depth - 1) + 1
}

fn panics() {
    let hook = panic::take_hook();
    let said = Arc::new(Mutex::new(String::new()));
    let kept = said.clone();
    panic::set_hook(Box::new(move |why| *kept.lock().unwrap() = why.to_string()));
    let caught = panic::catch_unwind(|| deep(30)).unwrap_err();
    assert_eq!(*caught.downcast::<&str>().unwrap(), "at the bottom");
    assert_eq!(GONE.load(Ordering::Relaxed), 31);
    assert!(said.lock().unwrap().contains("kit.rs"));
    let empty: Vec<u8> = Vec::new();
    assert!(panic::catch_unwind(|| empty[std::hint::black_box(3)]).is_err());
    let failed = thread::spawn(|| -> u32 { std::panic::resume_unwind(Box::new(77u32)) }).join().unwrap_err();
    assert_eq!(*failed.downcast::<u32>().unwrap(), 77);
    // One that panics with a lock leaves it marked.
    let lock = Arc::new(Mutex::new(1));
    let held = lock.clone();
    assert!(thread::spawn(move || { let _held = held.lock().unwrap(); panic!("with a lock") }).join().is_err());
    assert!(lock.is_poisoned());
    panic::set_hook(hook);
}

fn threads() {
    thread_local!(static OWN: std::cell::Cell<u32> = const { std::cell::Cell::new(5) });
    static ONCE: OnceLock<u32> = OnceLock::new();
    let (sum, barrier, words) = (Arc::new(AtomicUsize::new(0)), Arc::new(Barrier::new(4)), Arc::new(RwLock::new(HashMap::new())));
    let all: Vec<_> = (0..4usize)
        .map(|n| {
            let (sum, barrier, words) = (sum.clone(), barrier.clone(), words.clone());
            thread::Builder::new().name(format!("worker {n}")).stack_size(256 << 10).spawn(move || {
                barrier.wait();
                ONCE.get_or_init(|| 9);
                OWN.with(|own| own.set(own.get() + n as u32));
                for round in 0..500 {
                    sum.fetch_add(round, Ordering::Relaxed);
                    words.write().unwrap().insert((n, round % 10), round);
                }
                assert_eq!(thread::current().name(), Some(&*format!("worker {n}")));
                OWN.with(|own| own.get())
            }).unwrap()
        })
        .collect();
    assert_eq!(all.into_iter().map(|t| t.join().unwrap()).collect::<Vec<_>>(), [5, 6, 7, 8]);
    assert_eq!((sum.load(Ordering::Relaxed), words.read().unwrap().len(), ONCE.get()), (4 * 124_750, 40, Some(&9)));
    let (give, take) = mpsc::channel();
    let far = thread::spawn(move || (0..1000u64).for_each(|n| give.send(n).unwrap()));
    assert_eq!(take.iter().sum::<u64>(), 499_500);
    far.join().unwrap();
    let pair = (Mutex::new(false), Condvar::new());
    let begin = Instant::now();
    let late = pair.1.wait_timeout_while(pair.0.lock().unwrap(), Duration::from_millis(60), |done| !*done).unwrap().1;
    assert!(late.timed_out() && begin.elapsed() >= Duration::from_millis(50));
    assert_eq!(thread::scope(|s| s.spawn(|| 11).join().unwrap()), 11);
}

fn files() -> io::Result<()> {
    let folder = env::temp_dir().join(format!("kit.{}", std::process::id()));
    fs::create_dir_all(folder.join("a/b"))?;
    let path = folder.join("a/lines");
    let mut file = fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
    writeln!(file, "one\ntwo\nşöyle")?;
    file.seek(SeekFrom::Start(4))?;
    let mut rest = String::new();
    file.read_to_string(&mut rest)?;
    assert_eq!(rest, "two\nşöyle\n");
    file.set_len(8)?;
    let about = fs::metadata(&path)?;
    assert!(about.is_file() && about.len() == 8 && about.modified()?.elapsed().unwrap_or_default() < Duration::from_secs(60));
    assert_eq!(BufReader::new(fs::File::open(&path)?).lines().collect::<Result<Vec<_>, _>>()?, ["one", "two"]);
    fs::copy(&path, folder.join("c"))?;
    fs::rename(folder.join("c"), folder.join("a/d"))?;
    let mut names: Vec<_> = fs::read_dir(folder.join("a"))?.map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["b", "d", "lines"]);
    assert_eq!(fs::read(folder.join("none")).unwrap_err().kind(), io::ErrorKind::NotFound);
    assert_eq!(fs::File::create_new(&path).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert!(fs::canonicalize(folder.join("a/../a/lines"))?.ends_with("a/lines"));
    fs::remove_dir_all(&folder)?;
    assert!(!folder.exists());
    Ok(())
}

fn sockets() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let at = listener.local_addr()?;
    let server = thread::spawn(move || {
        for one in listener.incoming().take(3) {
            let (mut from, mut to) = (one.as_ref().unwrap(), one.as_ref().unwrap());
            io::copy(&mut from, &mut to).unwrap();
        }
    });
    let all: Vec<_> = (0..3u8)
        .map(|n| {
            thread::spawn(move || {
                let mut one = TcpStream::connect_timeout(&at, Duration::from_secs(5)).unwrap();
                one.set_nodelay(true).unwrap();
                one.write_all(&vec![n; 3000]).unwrap();
                one.shutdown(Shutdown::Write).unwrap();
                let mut back = Vec::new();
                one.read_to_end(&mut back).unwrap();
                assert!(back == vec![n; 3000]);
            })
        })
        .collect();
    all.into_iter().for_each(|t| t.join().unwrap());
    server.join().unwrap();
    assert_eq!(TcpStream::connect(at).unwrap_err().kind(), io::ErrorKind::ConnectionRefused);
    let (one, other) = (UdpSocket::bind("127.0.0.1:0")?, UdpSocket::bind("127.0.0.1:0")?);
    one.set_read_timeout(Some(Duration::from_millis(40)))?;
    assert_eq!(one.recv(&mut [0; 9]).unwrap_err().kind(), io::ErrorKind::WouldBlock);
    other.send_to(b"letter", one.local_addr()?)?;
    let mut room = [0; 9];
    assert_eq!(one.recv_from(&mut room)?, (6, other.local_addr()?));
    assert!(("localhost", 80).to_socket_addrs()?.any(|a| a.to_string() == "127.0.0.1:80"));
    let (mut near, far) = UnixStream::pair()?;
    drop(far);
    assert_eq!(near.write(b"x").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    Ok(())
}

fn processes() -> io::Result<()> {
    let own = env::current_exe()?;
    let mut child = Command::new(&own).arg("child").env("WOLF", "grey").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    child.stdin.take().unwrap().write_all(b"howl")?;
    let done = child.wait_with_output()?;
    assert_eq!((done.status.code(), &*done.stdout, &*done.stderr), (Some(9), &b"grey howl"[..], &b"to the other"[..]));
    let ended = Command::new(&own).arg("panic").stderr(Stdio::piped()).output()?;
    assert_eq!(ended.status.code(), Some(101));
    assert!(String::from_utf8_lossy(&ended.stderr).contains("nobody takes it"));
    assert_eq!(Command::new("no-such-program").spawn().unwrap_err().kind(), io::ErrorKind::NotFound);
    Ok(())
}

fn main() {
    match env::args().nth(1).as_deref() {
        Some("child") => {
            let mut said = String::new();
            io::stdin().read_to_string(&mut said).unwrap();
            print!("{} {said}", env::var("WOLF").unwrap());
            eprint!("to the other");
            io::stdout().flush().unwrap();
            exit(9)
        }
        Some("panic") => panic!("nobody takes it"),
        _ => {}
    }
    panics();
    threads();
    files().unwrap();
    sockets().unwrap();
    assert!(SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() > 1_700_000_000);
    if env::args().nth(1).is_none() {
        processes().unwrap();
    }
    println!("kit: all of it is as it should be");
    exit(49)
}
