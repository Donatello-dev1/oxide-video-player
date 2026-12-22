//! Shows the film on a television with Chromecast in the same network. The film is converted on the way, as televisions
//! know few formats, with the subtitles drawn into it the way they are seen here. Nothing leaves the own network.
use crate::clip::{self, Job, Lines, Order};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub struct Tv {
    pub name: String,
    pub at: SocketAddr,
}

/// Only addresses of homes; a film is never sent out into the internet.
fn near(ip: &IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v) if v.is_private() || v.is_link_local() || v.is_loopback())
}

/// "192.168.1.20", with or without a port.
pub fn by_address(t: &str) -> Option<Tv> {
    let t = t.trim();
    let at = t.parse().or_else(|_| t.parse::<Ipv4Addr>().map(|ip| SocketAddr::new(ip.into(), 8009))).ok().filter(|a: &SocketAddr| near(&a.ip()))?;
    Some(Tv { name: t.into(), at })
}

// --------------------------------------------------------------------------------------------------- finding them

const SERVICE: &str = "_googlecast._tcp.local";

/// Asks around in the own network for some seconds and tells of every television as it answers.
pub fn find(stop: Arc<AtomicBool>) -> Receiver<Tv> {
    let (tx, rx) = channel();
    let host = std::env::var("COMPUTERNAME").unwrap_or_default();
    std::thread::spawn(move || {
        use std::net::ToSocketAddrs;
        let own: Vec<SocketAddr> = (host.as_str(), 0).to_socket_addrs().map(|a| a.filter(|a| a.is_ipv4()).collect()).unwrap_or_default();
        let sockets: Vec<UdpSocket> = own.iter().filter_map(|a| UdpSocket::bind(a).ok()).filter(|s| s.set_read_timeout(Some(Duration::from_millis(120))).is_ok()).collect();
        let mut q = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for l in SERVICE.split('.') {
            q.push(l.len() as u8);
            q.extend(l.as_bytes());
        }
        q.extend([0, 0, 12, 0x80, 1]); // names of such services, answered directly to us
        let (began, mut asked) = (Instant::now(), None::<Instant>);
        let mut known = vec![];
        while began.elapsed() < Duration::from_secs(8) && !stop.load(SeqCst) && !sockets.is_empty() {
            if asked.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
                asked = Some(Instant::now());
                sockets.iter().for_each(|s| _ = s.send_to(&q, (Ipv4Addr::new(224, 0, 0, 251), 5353)));
            }
            for s in &sockets {
                let mut b = [0u8; 9000];
                let Ok((n, from)) = s.recv_from(&mut b) else { continue };
                if !near(&from.ip()) {
                    continue;
                }
                for (name, port) in answer(&b[..n]) {
                    let tv = Tv { name, at: SocketAddr::new(from.ip(), port) };
                    if !known.contains(&tv.at) {
                        known.push(tv.at);
                        let _ = tx.send(tv);
                    }
                }
            }
        }
    });
    rx
}

/// A name in an answer, and where it ends.
fn word(b: &[u8], mut i: usize) -> Option<(String, usize)> {
    let (mut out, mut end, mut jumps) = (String::new(), None, 0);
    loop {
        let n = *b.get(i)? as usize;
        if n == 0 {
            return Some((out, end.unwrap_or(i + 1)));
        }
        if n & 0xc0 == 0xc0 {
            end = end.or(Some(i + 2));
            i = (n & 0x3f) << 8 | *b.get(i + 1)? as usize;
            jumps += 1;
            if jumps > 20 {
                return None;
            }
            continue;
        }
        if !out.is_empty() {
            out.push('.');
        }
        out += &String::from_utf8_lossy(b.get(i + 1..i + 1 + n)?);
        i += n + 1;
    }
}

/// Names and ports of televisions in one answer.
fn answer(b: &[u8]) -> Vec<(String, u16)> {
    let two = |i: usize| b.get(i..i + 2).map(|x| u16::from_be_bytes([x[0], x[1]]));
    let mut all: BTreeMap<String, (Option<String>, Option<u16>)> = BTreeMap::new();
    let mut read = || -> Option<()> {
        let records = two(6)? + two(8)? + two(10)?;
        let mut i = 12;
        for _ in 0..two(4)? {
            i = word(b, i)?.1 + 4;
        }
        for _ in 0..records {
            let (name, at) = word(b, i)?;
            let (kind, n) = (two(at)?, two(at + 8)? as usize);
            let data = b.get(at + 10..at + 10 + n)?;
            if name.ends_with(SERVICE) && name != SERVICE {
                let e = all.entry(name).or_default();
                match kind {
                    33 => e.1 = two(at + 14),
                    16 => {
                        let mut k = 0;
                        while k < data.len() {
                            let m = data[k] as usize;
                            let t = String::from_utf8_lossy(data.get(k + 1..k + 1 + m)?).into_owned();
                            if let Some(v) = t.strip_prefix("fn=") {
                                e.0 = Some(v.into());
                            }
                            k += m + 1;
                        }
                    }
                    _ => {}
                }
            }
            i = at + 10 + n;
        }
        Some(())
    };
    let _ = read();
    all.into_iter().filter_map(|(n, (name, port))| Some((name.unwrap_or_else(|| n.split('.').next().unwrap_or("Chromecast").into()), port?))).collect()
}

// ------------------------------------------------------------------------------------------------------ talking

/// One message: from, to, subject and text, as numbered fields.
fn pack(to: &str, about: &str, text: &str) -> Vec<u8> {
    let mut b = vec![0, 0, 0, 0, 0x08, 0, 0x28, 0]; // length, version, and that it is text
    for (n, t) in [(2, "sender-0"), (3, to), (4, about), (6, text)] {
        b.push(n << 3 | 2);
        let mut l = t.len();
        while l > 127 {
            b.push(l as u8 | 128);
            l >>= 7;
        }
        b.push(l as u8);
        b.extend(t.as_bytes());
    }
    let n = b.len() as u32 - 4;
    b[..4].copy_from_slice(&n.to_be_bytes());
    b
}

/// From, subject and text of a message.
fn unpack(b: &[u8]) -> Option<(String, String, String)> {
    let mut f: [String; 8] = Default::default();
    let mut i = 0;
    let number = |i: &mut usize| -> Option<usize> {
        let (mut v, mut s) = (0usize, 0);
        loop {
            let c = *b.get(*i)?;
            *i += 1;
            v |= ((c & 127) as usize) << s;
            s += 7;
            if c < 128 || s > 35 {
                return Some(v);
            }
        }
    };
    while i < b.len() {
        let k = number(&mut i)?;
        match k & 7 {
            0 => _ = number(&mut i)?,
            2 => {
                let n = number(&mut i)?;
                let t = b.get(i..i.checked_add(n)?)?;
                if let Some(x) = f.get_mut(k >> 3) {
                    *x = String::from_utf8_lossy(t).into_owned();
                }
                i += n;
            }
            _ => return None,
        }
    }
    let [_, _, from, _, about, _, text, _] = f;
    Some((from, about, text))
}

const CONNECT: &str = "urn:x-cast:com.google.cast.tp.connection";
const BEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
const RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
const MEDIA: &str = "urn:x-cast:com.google.cast.media";
/// The player that every such television has.
const PLAYER: &str = "CC1AD845";

struct Line {
    tls: native_tls::TlsStream<TcpStream>,
    have: Vec<u8>,
    last: Instant,
    beat: Instant,
    number: u32,
}

impl Line {
    fn new(at: SocketAddr) -> Result<Self> {
        let s = TcpStream::connect_timeout(&at, Duration::from_secs(6)).map_err(|_| anyhow!("The TV does not answer"))?;
        s.set_read_timeout(Some(Duration::from_secs(6)))?;
        s.set_write_timeout(Some(Duration::from_secs(6)))?;
        let _ = s.set_nodelay(true);
        // Televisions sign for themselves, so there is nobody to ask about them. Addresses are limited to the own network.
        let c = native_tls::TlsConnector::builder().danger_accept_invalid_certs(true).danger_accept_invalid_hostnames(true).use_sni(false).build()?;
        let tls = c.connect("chromecast", s).map_err(|e| anyhow!("The TV does not answer as expected ({e})"))?;
        tls.get_ref().set_read_timeout(Some(Duration::from_millis(60)))?;
        Ok(Self { tls, have: vec![], last: Instant::now(), beat: Instant::now(), number: 0 })
    }

    fn say(&mut self, to: &str, about: &str, mut v: Value) -> Result<u32> {
        self.number += 1;
        v["requestId"] = self.number.into();
        self.tls.write_all(&pack(to, about, &v.to_string())).map_err(|_| anyhow!("The connection to the TV was lost"))?;
        Ok(self.number)
    }

    /// The next message, if one is there.
    fn hear(&mut self) -> Result<Option<(String, String, Value)>> {
        let lost = || anyhow!("The connection to the TV was lost");
        if self.beat.elapsed() > Duration::from_secs(5) {
            self.beat = Instant::now();
            self.say("receiver-0", BEAT, json!({ "type": "PING" }))?;
        }
        if self.last.elapsed() > Duration::from_secs(25) {
            return Err(lost());
        }
        loop {
            if self.have.len() >= 4 {
                let n = u32::from_be_bytes(self.have[..4].try_into().unwrap()) as usize;
                if n > 1 << 20 {
                    return Err(lost());
                }
                if self.have.len() >= 4 + n {
                    let m = unpack(&self.have[4..4 + n]);
                    self.have.drain(..4 + n);
                    self.last = Instant::now();
                    let Some((from, about, text)) = m else { continue };
                    let v: Value = serde_json::from_str(&text).unwrap_or_default();
                    if about == BEAT {
                        if v["type"] == "PING" {
                            self.say(&from, BEAT, json!({ "type": "PONG" }))?;
                        }
                        continue;
                    }
                    return Ok(Some((from, about, v)));
                }
            }
            let mut b = [0u8; 8192];
            match self.tls.read(&mut b) {
                Ok(0) => return Err(lost()),
                Ok(n) => self.have.extend(&b[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => return Ok(None),
                Err(_) => return Err(lost()),
            }
        }
    }
}

// ------------------------------------------------------------------------------------------- handing out the film

/// Gives the pieces of the film to the television, and nothing else to nobody else.
struct Server {
    at: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl Server {
    fn new(own: IpAddr, dir: PathBuf, guest: IpAddr) -> Result<Self> {
        let l = TcpListener::bind((own, 0))?;
        l.set_nonblocking(true)?;
        let (at, stop) = (l.local_addr()?, Arc::new(AtomicBool::new(false)));
        let s = stop.clone();
        std::thread::spawn(move || {
            while !s.load(SeqCst) {
                match l.accept() {
                    Ok((c, from)) if from.ip() == guest => {
                        let d = dir.clone();
                        std::thread::spawn(move || drop(serve(c, &d)));
                    }
                    Ok(_) => {}
                    Err(_) => std::thread::sleep(Duration::from_millis(15)),
                }
            }
        });
        Ok(Self { at, stop })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
    }
}

fn serve(mut c: TcpStream, dir: &Path) -> std::io::Result<()> {
    c.set_nonblocking(false)?;
    c.set_read_timeout(Some(Duration::from_secs(5)))?;
    c.set_write_timeout(Some(Duration::from_secs(60)))?;
    let (mut head, mut b) = (vec![], [0u8; 2048]);
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16 << 10 {
        let n = c.read(&mut b)?;
        if n == 0 {
            return Ok(());
        }
        head.extend(&b[..n]);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let mut first = head.lines().next().unwrap_or("").split(' ');
    let (how, path) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    // "/12/s00003.ts": the number of the conversion, then a name of ours.
    let parts: Vec<&str> = path.trim_start_matches('/').split('?').next().unwrap_or("").split('/').collect();
    let fine = |t: &str| !t.is_empty() && t.len() < 40 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') && !t.contains("..");
    let found = match parts[..] {
        [a, b] if fine(a) && fine(b) && matches!(how, "GET" | "HEAD") => std::fs::read(dir.join(a).join(b)).ok().map(|d| (d, b.ends_with("m3u8"))),
        _ => None,
    };
    let more = "Access-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: *\r\nCache-Control: no-store\r\nConnection: close";
    match found {
        Some((d, list)) => {
            let kind = if list { "application/vnd.apple.mpegurl" } else { "video/mp2t" };
            write!(c, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{more}\r\n\r\n", d.len())?;
            if how == "GET" {
                c.write_all(&d)?;
            }
        }
        None if how == "OPTIONS" => write!(c, "HTTP/1.1 204 No Content\r\n{more}\r\n\r\n")?,
        None => write!(c, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n{more}\r\n\r\n")?,
    }
    c.flush()
}

// ------------------------------------------------------------------------------------------------------- the show

pub enum Do {
    Play,
    Pause,
    Seek(f64),
}

#[derive(Clone, Default, Debug)]
pub struct State {
    /// What is being done, until the film runs.
    pub step: &'static str,
    pub running: bool,
    pub playing: bool,
    /// In the film.
    pub time: f64,
    pub error: Option<String>,
    pub over: bool,
}

/// What is to be shown.
pub struct Film {
    pub path: PathBuf,
    pub title: String,
    pub from: f64,
    pub long: f64,
    pub audio: Option<i32>,
    pub lines: Option<Lines>,
}

pub struct Show {
    pub tv: Tv,
    pub title: String,
    pub long: f64,
    state: Arc<Mutex<State>>,
    to: Sender<Do>,
    stop: Arc<AtomicBool>,
    done: Receiver<()>,
}

impl Drop for Show {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
        let _ = self.done.recv_timeout(Duration::from_secs(2));
    }
}

impl Show {
    pub fn start(tv: Tv, film: Film) -> Self {
        let state = Arc::new(Mutex::new(State { step: "Connecting...", time: film.from, ..Default::default() }));
        let (to, orders) = channel();
        let (tx, done) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let show = Self { tv: tv.clone(), title: film.title.clone(), long: film.long, state: state.clone(), to, stop: stop.clone(), done };
        std::thread::spawn(move || {
            static NUMBER: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(crate::name::FOLDER).join(format!("tv-{}-{}", std::process::id(), NUMBER.fetch_add(1, SeqCst)));
            let r = run(&tv, film, &dir, &state, &orders, &stop);
            // The encoder lets go of its files a moment after it was told to stop.
            for _ in 0..20 {
                if !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let mut s = state.lock().unwrap();
            (s.over, s.playing) = (true, false);
            s.error = r.err().map(|e| e.to_string());
            drop(s);
            let _ = tx.send(());
        });
        show
    }

    /// Ends it; `state` tells when it is over.
    pub fn end(&self) {
        self.stop.store(true, SeqCst);
    }

    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    pub fn tell(&self, d: Do) {
        let _ = self.to.send(d);
    }
}

/// One conversion, from a moment of the film to its end.
struct Pass {
    job: Job,
    /// All of it is converted.
    whole: bool,
    from: f64,
    /// How far the television is, in milliseconds since `from`; the conversion stays a little ahead of it.
    at: Arc<AtomicU64>,
    dir: PathBuf,
    number: u32,
}

impl Pass {
    fn new(film: &Film, from: f64, dir: &Path, number: u32) -> Result<Self> {
        let dir = dir.join(number.to_string());
        std::fs::create_dir_all(&dir)?;
        let at = Arc::new(AtomicU64::new(0));
        let lines = film.lines.as_ref().map(|l| Lines { items: l.items.clone(), timing: l.timing, style: l.style.clone(), effects: l.effects });
        let job = Job::start(Order { film: film.path.clone(), from, to: film.long, audio: film.audio, lines, out: dir.join("film.m3u8"), tv: Some(at.clone()) });
        Ok(Self { job, whole: false, from, at, dir, number })
    }

    /// Seconds that are ready.
    fn ready(&self) -> f64 {
        let t = std::fs::read_to_string(self.dir.join("film.m3u8")).unwrap_or_default();
        t.lines().filter_map(|l| l.strip_prefix("#EXTINF:")?.trim_end_matches(',').parse::<f64>().ok()).sum()
    }

    /// Pieces that were seen long ago need no room on the disk.
    fn tidy(&self, seen: f64) {
        let list = std::fs::read_to_string(self.dir.join("film.m3u8")).unwrap_or_default();
        let mut t = 0.0;
        for (i, l) in list.lines().filter_map(|l| l.strip_prefix("#EXTINF:")?.trim_end_matches(',').parse::<f64>().ok()).enumerate() {
            t += l;
            if t > seen - KEPT {
                break;
            }
            let _ = std::fs::remove_file(self.dir.join(format!("s{i:05}.ts")));
        }
    }
}

/// So many seconds that were seen stay, for going back.
const KEPT: f64 = 180.0;

fn run(tv: &Tv, film: Film, dir: &Path, state: &Mutex<State>, orders: &Receiver<Do>, stop: &AtomicBool) -> Result<()> {
    let step = |t: &'static str| state.lock().unwrap().step = t;
    let mut line = Line::new(tv.at)?;
    // The address under which the television sees this computer.
    let own = line.tls.get_ref().local_addr()?.ip();
    line.say("receiver-0", CONNECT, json!({ "type": "CONNECT" }))?;
    line.say("receiver-0", RECEIVER, json!({ "type": "LAUNCH", "appId": PLAYER }))?;
    let mut number = 1;
    let mut pass = Pass::new(&film, film.from, dir, number)?;
    let server = Server::new(own, dir.to_path_buf(), tv.at.ip())?;
    step("Starting the player on the TV...");
    let (mut app, mut session) = (None::<(String, String)>, None::<i64>);
    let mut loaded = false;
    let began = Instant::now();
    let (mut asked, mut told) = (Instant::now(), Instant::now());
    let r = loop {
        if stop.load(SeqCst) {
            break Ok(());
        }
        if !pass.whole {
            match pass.job.result() {
                Some(Err(e)) => break Err(anyhow!("The film could not be converted: {e}")),
                r => pass.whole = r.is_some(),
            }
        }
        let m = match line.hear() {
            Ok(m) => m,
            Err(e) => break Err(e),
        };
        if let Some((_, about, v)) = m {
            match v["type"].as_str().unwrap_or("") {
                "RECEIVER_STATUS" => {
                    let a = v["status"]["applications"].as_array().into_iter().flatten().find(|a| a["appId"] == PLAYER);
                    match (a, &app) {
                        (Some(a), None) => {
                            let t = a["transportId"].as_str().unwrap_or("").to_string();
                            line.say(&t, CONNECT, json!({ "type": "CONNECT" }))?;
                            app = Some((t, a["sessionId"].as_str().unwrap_or("").to_string()));
                            step("Preparing the film...");
                        }
                        // Somebody else took the television over, or switched it off.
                        (None, Some(_)) => {
                            app = None;
                            break Ok(());
                        }
                        _ => {}
                    }
                }
                "LAUNCH_ERROR" => break Err(anyhow!("The TV did not start its player")),
                "LOAD_FAILED" | "LOAD_CANCELLED" | "INVALID_REQUEST" if about == MEDIA && session.is_none() => break Err(anyhow!("The TV did not take the film")),
                "MEDIA_STATUS" if loaded => {
                    if let Some(m) = v["status"].as_array().and_then(|s| s.first()) {
                        session = m["mediaSessionId"].as_i64().or(session);
                        let mut s = state.lock().unwrap();
                        if let Some(t) = m["currentTime"].as_f64() {
                            s.time = pass.from + t;
                            pass.at.store((t * 1000.0) as u64, SeqCst);
                        }
                        told = Instant::now();
                        let how = m["playerState"].as_str().unwrap_or("");
                        s.playing = matches!(how, "PLAYING" | "BUFFERING");
                        s.running |= s.playing;
                        match (how, m["idleReason"].as_str().unwrap_or("")) {
                            ("IDLE", "FINISHED") => {
                                s.time = film.long;
                                break Ok(());
                            }
                            ("IDLE", "ERROR") => break Err(anyhow!("The TV cannot play the film. Windows may be blocking it: allow Rust Video Player in the firewall.")),
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let Some((to, _)) = app.clone() else {
            if began.elapsed() > Duration::from_secs(20) {
                break Err(anyhow!("The TV did not start its player"));
            }
            continue;
        };
        let load = |line: &mut Line, pass: &Pass| {
            let url = format!("http://{}/{}/film.m3u8", server.at, pass.number);
            let media = json!({ "contentId": url, "contentUrl": url, "contentType": "application/x-mpegURL", "streamType": "BUFFERED", "hlsSegmentFormat": "ts", "duration": film.long - pass.from, "metadata": { "metadataType": 0, "title": film.title } });
            line.say(&to, MEDIA, json!({ "type": "LOAD", "media": media, "autoplay": true, "currentTime": 0 }))
        };
        if !loaded && (pass.ready() >= 2.5 * clip::PIECE || pass.ready() >= film.long - pass.from - 0.5) {
            load(&mut line, &pass)?;
            (loaded, told) = (true, Instant::now());
            step("Waiting for the TV...");
        }
        // Between its reports the time goes on.
        if loaded && asked.elapsed() > Duration::from_secs(1) {
            asked = Instant::now();
            line.say(&to, MEDIA, json!({ "type": "GET_STATUS" }))?;
            pass.tidy(pass.at.load(SeqCst) as f64 / 1000.0);
            if told.elapsed() > Duration::from_secs(40) {
                break Err(anyhow!("The TV does not answer"));
            }
        }
        // Of several jumps in a row only the last one matters.
        let mut jump = None;
        while let Ok(d) = orders.try_recv() {
            let Some(n) = session else { continue };
            match d {
                Do::Play => _ = line.say(&to, MEDIA, json!({ "type": "PLAY", "mediaSessionId": n }))?,
                Do::Pause => _ = line.say(&to, MEDIA, json!({ "type": "PAUSE", "mediaSessionId": n }))?,
                Do::Seek(t) => jump = Some(t.clamp(0.0, (film.long - 5.0).max(0.0))),
            }
        }
        if let (Some(t), Some(n)) = (jump, session) {
            let (at, seen) = (t - pass.from, pass.at.load(SeqCst) as f64 / 1000.0);
            state.lock().unwrap().time = t;
            if at >= (seen - KEPT + 30.0).max(0.0) && at < pass.ready() - clip::PIECE {
                line.say(&to, MEDIA, json!({ "type": "SEEK", "mediaSessionId": n, "currentTime": at }))?;
            } else {
                // Not converted yet, or not any more: another conversion from there.
                number += 1;
                pass = Pass::new(&film, t, dir, number)?;
                (loaded, session) = (false, None);
                let mut s = state.lock().unwrap();
                (s.running, s.step) = (false, "Preparing the film...");
            }
        }
    };
    if let Some((_, id)) = app {
        let _ = line.say("receiver-0", RECEIVER, json!({ "type": "STOP", "sessionId": id }));
        let _ = line.tls.shutdown();
    }
    pass.job.abandon();
    drop(server);
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_way() {
        let long = "x".repeat(300);
        let b = pack("web-1", MEDIA, &long);
        assert_eq!(u32::from_be_bytes(b[..4].try_into().unwrap()) as usize, b.len() - 4);
        assert_eq!(unpack(&b[4..]).unwrap(), ("sender-0".into(), MEDIA.into(), long));
        assert_eq!(unpack(&[0x12, 200, 1, 2]), None);
    }

    #[test]
    fn finds_names_and_ports_in_an_answer() {
        // One television: its name in a TXT record, its port in an SRV record, names pointing back.
        let mut b = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 2];
        let label = |b: &mut Vec<u8>, t: &str| {
            b.push(t.len() as u8);
            b.extend(t.as_bytes());
        };
        for l in SERVICE.split('.') {
            label(&mut b, l);
        }
        b.extend([0, 0, 12, 0, 1, 0, 0, 0, 120]);
        b.extend([0, 7]);
        let one = b.len() as u8;
        label(&mut b, "Tv-1");
        b.extend([0xc0, 12]);
        b.extend([0xc0, one, 0, 16, 0x80, 1, 0, 0, 0, 120, 0, 14]);
        label(&mut b, "id=abc");
        label(&mut b, "fn=Wohn");
        b.truncate(b.len() - 1);
        b[one as usize + 7 + 11] = 14;
        b.extend([0xc0, one, 0, 33, 0x80, 1, 0, 0, 0, 120, 0, 8, 0, 0, 0, 0, 0x1f, 0x49, 0xc0, one]);
        // The text above was cut by one letter; its own length says so.
        let at = b.windows(3).position(|w| w == b"fn=").unwrap() - 1;
        b[at] = 6;
        assert_eq!(answer(&b), [("Woh".to_string(), 8009)]);
        for n in 0..b.len() {
            let _ = answer(&b[..n]); // cut anywhere, it must not fall over
        }
    }

    #[test]
    fn only_homes_and_only_our_files() {
        assert_eq!(by_address("192.168.1.20").unwrap().at.port(), 8009);
        assert!(by_address("127.0.0.1:9000").is_some() && by_address("8.8.8.8").is_none() && by_address("tv").is_none());
        let d = std::env::temp_dir().join(format!("rust-video-player-cast-{}", std::process::id()));
        std::fs::create_dir_all(d.join("1")).unwrap();
        std::fs::write(d.join("1").join("s00000.ts"), b"abc").unwrap();
        std::fs::write(d.join("secret"), b"no").unwrap();
        let s = Server::new(Ipv4Addr::LOCALHOST.into(), d.clone(), Ipv4Addr::LOCALHOST.into()).unwrap();
        let get = |p: &str| {
            let mut c = TcpStream::connect(s.at).unwrap();
            write!(c, "GET {p} HTTP/1.1\r\n\r\n").unwrap();
            let mut t = String::new();
            let _ = c.read_to_string(&mut t);
            t
        };
        assert!(get("/1/s00000.ts").ends_with("abc"));
        for p in ["/secret", "/1/../secret", "/../x/secret", "/1/..", "/", "/C:/Windows"] {
            assert!(get(p).starts_with("HTTP/1.1 404"), "{p}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
