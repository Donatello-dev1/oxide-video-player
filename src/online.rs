//! Subtitles from opensubtitles.com, with the user's own free account. Nothing is sent before the user searches.
//!
//! The service wants three things: a key, which every user makes on its site, and the name and password of the account
//! for downloads. They are kept on this computer, locked by Windows for this user, and go to that site only.
use crate::app::UiState;
use crate::episodes;
use crate::look;
use crate::player::Player;
use crate::subtrack;
use anyhow::{anyhow, bail, Result};
use egui::{Align, Color32, Layout, RichText, Ui};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex, OnceLock};

const HOME: &str = "https://api.opensubtitles.com";
/// Says what asks, and nothing about who.
const AGENT: &str = "SubtitleClient v1.0";
const LIMIT: usize = 10 << 20;

/// For tests: another server, on this computer only.
pub static SERVER: OnceLock<String> = OnceLock::new();

pub fn pretend(server: String) {
    if server.starts_with("http://127.0.0.1:") {
        let _ = SERVER.set(server);
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Account {
    key: String,
    name: String,
    password: String,
}

impl Account {
    fn whole(&self) -> bool {
        [&self.key, &self.name, &self.password].iter().all(|x| !x.trim().is_empty())
    }
}

/// Locks or unlocks bytes for this user of Windows.
fn guard(data: &[u8], lock: bool) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::*;
    let from = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut to = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if lock {
            CryptProtectData(&from, windows::core::PCWSTR::null(), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut to).ok()?;
        } else {
            CryptUnprotectData(&from, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut to).ok()?;
        }
        let v = std::slice::from_raw_parts(to.pbData, to.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(to.pbData as _)));
        Some(v)
    }
}

fn load(folder: Option<&Path>) -> Account {
    let read = || serde_json::from_slice(&guard(&std::fs::read(folder?.join("opensubtitles.bin")).ok()?, false)?).ok();
    read().unwrap_or_default()
}

fn keep(folder: Option<&Path>, a: &Account) -> bool {
    let Some(f) = folder.map(|d| d.join("opensubtitles.bin")) else { return false };
    if !a.whole() {
        return std::fs::remove_file(f).is_ok();
    }
    let _ = std::fs::create_dir_all(f.parent().unwrap());
    serde_json::to_vec(a).ok().and_then(|b| guard(&b, true)).is_some_and(|b| std::fs::write(f, b).is_ok())
}

// ---------------------------------------------------------------------------------------------------------- network

struct Handle(*mut core::ffi::c_void);
impl Handle {
    fn new(h: *mut core::ffi::c_void) -> Result<Self> {
        if h.is_null() { Err(windows::core::Error::from_thread().into()) } else { Ok(Self(h)) }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { windows::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0) };
    }
}

struct Answer {
    status: u16,
    body: Vec<u8>,
    /// Where it has moved to.
    location: Option<String>,
}

/// Scheme is https, host, port, path.
fn parts(url: &str) -> Result<(bool, &str, u16, &str)> {
    let (safe, rest) = match url.split_once("://") {
        Some((s, r)) if s.eq_ignore_ascii_case("https") => (true, r),
        Some((s, r)) if s.eq_ignore_ascii_case("http") => (false, r),
        _ => bail!("not a web address"),
    };
    let at = rest.find(['/', '?']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(at);
    let (host, port) = match host.split_once(':') {
        Some((h, p)) => (h, p.parse()?),
        None => (host, if safe { 443 } else { 80 }),
    };
    let test = SERVER.get().is_some() || cfg!(test);
    if host.is_empty() || host.contains('@') || !(safe || (test && host == "127.0.0.1")) {
        bail!("not a safe web address");
    }
    Ok((safe, host, port, path))
}

/// Key, name and password go nowhere else.
fn trusted(url: &str) -> bool {
    parts(url).is_ok_and(|(safe, host, ..)| !safe || host == "opensubtitles.com" || host.ends_with(".opensubtitles.com"))
}

fn fetch(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<Answer> {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Networking::WinHttp::*;
    let (safe, host, port, path) = parts(url)?;
    let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    // A line break in a pasted key would begin another header.
    if headers.iter().any(|h| h.1.chars().any(|c| c.is_control() || !c.is_ascii())) {
        bail!("The key has letters that do not belong in it. Please copy it again.");
    }
    unsafe {
        let session = Handle::new(WinHttpOpen(&HSTRING::from(AGENT), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 20_000, 25_000)?;
        let server = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), port, 0))?;
        let flags = if safe { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
        let r = Handle::new(WinHttpOpenRequest(server.0, &HSTRING::from(method), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), flags))?;
        // Followed by hand, so that the key is never taken along to another site.
        WinHttpSetOption(Some(r.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes()))?;
        let _ = WinHttpSetOption(Some(r.0), WINHTTP_OPTION_DECOMPRESSION, Some(&(WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE).to_ne_bytes()));
        let text: Vec<u16> = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect::<String>().encode_utf16().collect();
        let b = body.unwrap_or(&[]);
        WinHttpSendRequest(r.0, (!text.is_empty()).then_some(&text[..]), (!b.is_empty()).then_some(b.as_ptr() as _), b.len() as u32, b.len() as u32, 0)?;
        WinHttpReceiveResponse(r.0, std::ptr::null_mut())?;
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, w!(""), Some(&mut status as *mut u32 as _), &mut size, std::ptr::null_mut())?;
        let mut to = [0u16; 4096];
        let mut size = 8190u32;
        let location = WinHttpQueryHeaders(r.0, WINHTTP_QUERY_LOCATION, w!(""), Some(to.as_mut_ptr() as _), &mut size, std::ptr::null_mut()).is_ok().then(|| String::from_utf16_lossy(&to[..size as usize / 2]));
        let (mut out, mut part) = (vec![], vec![0u8; 64 << 10]);
        loop {
            let mut n = 0;
            WinHttpReadData(r.0, part.as_mut_ptr() as _, part.len() as u32, &mut n)?;
            if n == 0 {
                break;
            }
            out.extend_from_slice(&part[..n as usize]);
            if out.len() > LIMIT {
                bail!("The file is too large for subtitles.");
            }
        }
        Ok(Answer { status: status as u16, body: out, location })
    }
}

/// Status and contents of a page, without saying who asks.
pub fn get(url: &str) -> Result<(u16, Vec<u8>)> {
    fetch("GET", url, &[], None).map(|a| (a.status, a.body))
}

/// Like [`fetch`], and goes on where it is sent to as long as `may` allows it.
fn follow(method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>, may: fn(&str) -> bool) -> Result<Answer> {
    let mut url = url.to_string();
    for _ in 0..4 {
        if !may(&url) {
            bail!("OpenSubtitles sent the player to another site, so it stopped.");
        }
        let a = fetch(method, &url, headers, body).map_err(|e| if e.is::<windows::core::Error>() { anyhow!("OpenSubtitles cannot be reached. Is the computer online?") } else { e })?;
        match &a.location {
            Some(l) if (300..400).contains(&a.status) => {
                url = if l.contains("://") {
                    l.clone()
                } else {
                    let end = url.find("://").map_or(0, |i| i + 3);
                    let root = url[end..].find(['/', '?']).map_or(url.len(), |i| end + i);
                    format!("{}/{}", &url[..root], l.trim_start_matches('/'))
                };
            }
            _ => return Ok(a),
        }
    }
    bail!("OpenSubtitles is not answering properly right now. Try again later.")
}

fn encode(t: &str) -> String {
    t.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else if b == b' ' { "+".into() } else { format!("%{b:02X}") }).collect()
}

// ---------------------------------------------------------------------------------------------------------- service

/// Address and pass of a signed-in account, which last for a day.
type Pass = Arc<Mutex<Option<(String, String)>>>;

struct Service {
    account: Account,
    pass: Pass,
}

/// What went wrong, for the user.
fn complaint(a: &Answer, signing_in: bool) -> anyhow::Error {
    let said = serde_json::from_slice::<Value>(&a.body).unwrap_or_default();
    let detail = said["message"].as_str().or_else(|| said["errors"][0].as_str()).unwrap_or("").chars().take(160).collect::<String>();
    match a.status {
        400 | 401 if signing_in => anyhow!("OpenSubtitles does not know this name and password."),
        401 => anyhow!("OpenSubtitles does not accept the account. Please check it."),
        403 => anyhow!("OpenSubtitles does not accept the key. Please check it."),
        406 | 407 => anyhow!("Your downloads for today are used up. More are possible tomorrow."),
        410 => anyhow!("The download has expired. Please try again."),
        429 => anyhow!("Too many requests in a short time. Try again in a minute."),
        500..=599 => anyhow!("OpenSubtitles is not answering properly right now. Try again later."),
        n => anyhow!("OpenSubtitles refused ({n}) {detail}"),
    }
}

impl Service {
    fn base(&self) -> String {
        SERVER.get().cloned().unwrap_or_else(|| HOME.into())
    }

    fn call(&self, method: &str, base: &str, path: &str, token: Option<&str>, body: Option<Value>) -> Result<Answer> {
        let bearer = token.map(|t| format!("Bearer {t}"));
        let mut h = vec![("Api-Key", self.account.key.trim()), ("Accept", "application/json"), ("Content-Type", "application/json")];
        if let Some(b) = &bearer {
            h.push(("Authorization", b));
        }
        let body = body.map(|b| b.to_string());
        follow(method, &format!("{base}/api/v1{path}"), &h, body.as_ref().map(|b| b.as_bytes()), trusted)
    }

    fn sign_in(&self) -> Result<(String, String)> {
        let a = self.call("POST", &self.base(), "/login", None, Some(json!({ "username": self.account.name.trim(), "password": self.account.password })))?;
        if a.status != 200 {
            return Err(complaint(&a, true));
        }
        let v: Value = serde_json::from_slice(&a.body)?;
        let token = v["token"].as_str().filter(|t| !t.is_empty()).ok_or_else(|| complaint(&a, true))?.to_string();
        // Some accounts are served from another address of the same site.
        let own = v["base_url"].as_str().filter(|_| SERVER.get().is_none()).map(|h| format!("https://{}", h.trim_start_matches("https://").trim_end_matches('/')));
        let pass = (own.filter(|b| trusted(b)).unwrap_or_else(|| self.base()), token);
        *self.pass.lock().unwrap() = Some(pass.clone());
        Ok(pass)
    }

    fn ask(&self, q: &[(&str, String)]) -> Result<Vec<Hit>> {
        // In order and in small letters, or the service sends one on to the address it prefers.
        let mut q: Vec<String> = q.iter().map(|(k, v)| format!("{k}={}", encode(&v.to_lowercase()))).collect();
        q.sort();
        let a = self.call("GET", &self.base(), &format!("/subtitles?{}", q.join("&")), None, None)?;
        if a.status != 200 {
            return Err(complaint(&a, false));
        }
        Ok(hits(&serde_json::from_slice(&a.body)?))
    }

    fn search(&self, w: &Wanted) -> Result<Vec<Hit>> {
        let common = || vec![("languages", w.codes.to_string()), ("ai_translated", "exclude".into()), ("machine_translated", "exclude".into())];
        let mut out = vec![];
        if let Some(h) = w.film.as_deref().and_then(fingerprint) {
            let mut q = common();
            q.push(("moviehash", h));
            out = self.ask(&q)?;
            out.retain(|h| h.exact);
        }
        // Seasons are counted in more than one way, so a few are tried until something is found.
        let mut ways = vec![];
        match w.number {
            Some((season, n)) => {
                ways.push((Some(season).filter(|s| *s > 0), Some(n)));
                if let Some(r) = w.film.as_deref().and_then(crate::subfind::running).filter(|r| *r != n) {
                    ways.push((Some(1), Some(r)));
                }
                if season > 0 {
                    ways.push((None, Some(n)));
                }
            }
            None => ways.push((None, None)),
        }
        for (season, n) in ways {
            let mut q = common();
            q.push(("query", w.text.replace(['\'', '\u{2019}'], "")));
            season.map(|s| q.push(("season_number", s.to_string())));
            n.map(|n| q.push(("episode_number", n.to_string())));
            w.year.filter(|_| n.is_none()).map(|y| q.push(("year", y.to_string())));
            let mut found = self.ask(&q)?;
            found.retain(|h| (n.is_none() || h.number.is_none() || h.number == n) && (season.is_none() || h.season.is_none() || h.season == season));
            found.sort_by_key(|h| std::cmp::Reverse(h.downloads));
            let any = !found.is_empty();
            for h in found {
                if !out.iter().any(|o| o.file == h.file) {
                    out.push(h);
                }
            }
            if any {
                break;
            }
        }
        Ok(out)
    }

    fn download(&self, h: &Hit, to: &Path) -> Result<Option<i64>> {
        if to.is_file() {
            return Ok(None); // fetched before
        }
        let mut pass = self.pass.lock().unwrap().clone();
        let fresh = pass.is_none();
        if fresh {
            pass = Some(self.sign_in()?);
        }
        let body = json!({ "file_id": h.file, "sub_format": "srt" });
        let (base, token) = pass.unwrap();
        let mut a = self.call("POST", &base, "/download", Some(&token), Some(body.clone()))?;
        if a.status == 401 && !fresh {
            let (base, token) = self.sign_in()?;
            a = self.call("POST", &base, "/download", Some(&token), Some(body))?;
        }
        if a.status != 200 {
            return Err(complaint(&a, false));
        }
        let v: Value = serde_json::from_slice(&a.body)?;
        let link = v["link"].as_str().ok_or_else(|| complaint(&a, false))?;
        // Key and pass are not needed for the file itself, so it may lie anywhere.
        let f = follow("GET", link, &[], None, |u| parts(u).is_ok())?;
        if f.status != 200 {
            return Err(complaint(&f, false));
        }
        let name = to.file_name().unwrap_or_default().to_string_lossy().into_owned();
        std::fs::create_dir_all(to.parent().unwrap())?;
        let temp = to.with_file_name(format!("new-{name}"));
        std::fs::write(&temp, &f.body)?;
        let lines = crate::subs::load(&temp, 0, 0.0, &Arc::new(false.into())).map_or(0, |l| l.len());
        if lines == 0 {
            let _ = std::fs::remove_file(&temp);
            bail!("That file holds no subtitles. Please take another one.");
        }
        std::fs::rename(temp, to)?;
        Ok(v["remaining"].as_i64())
    }
}

/// What is looked for.
#[derive(Clone, Debug, PartialEq)]
struct Wanted {
    text: String,
    /// Season, 0 when unknown, and episode.
    number: Option<(u32, u32)>,
    year: Option<u32>,
    codes: &'static str,
    film: Option<PathBuf>,
}

/// Name of the series or film as the world knows it, whatever it was renamed to here.
fn wanted(film: &Path) -> Wanted {
    let stem = film.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let there = Some(film.to_path_buf()).filter(|f| f.is_file());
    if let Some(e) = episodes::of(film).filter(|_| !episodes::is_extra(&stem)) {
        let text = if e.named() {
            e.series().to_string()
        } else {
            let up = |d: &Path| d.file_name().map(|n| episodes::plain(&crate::history::film_name(&n.to_string_lossy()))).unwrap_or_default();
            let dir = film.parent().unwrap_or(Path::new(""));
            let own = up(dir);
            if own.starts_with("season") || own.len() < 2 { dir.parent().map(up).unwrap_or_default() } else { own }
        };
        return Wanted { text, number: Some((e.season, e.number)), year: None, codes: "", film: there };
    }
    let name = crate::history::film_name(&stem);
    let year = crate::subfind::year(&name);
    let text = match year.and_then(|y| name.find(&y.to_string())) {
        Some(i) if i > 0 => &name[..i],
        _ => &name,
    };
    Wanted { text: episodes::plain(text), number: None, year, codes: "", film: there }
}

/// The service's own sum over a file: its size and the first and last 64 KB. Says nothing about where it lies.
fn fingerprint(film: &Path) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    const PART: usize = 64 << 10;
    let mut f = std::fs::File::open(film).ok()?;
    let size = f.metadata().ok()?.len();
    if size < 2 * PART as u64 {
        return None;
    }
    let (mut sum, mut b) = (size, vec![0u8; PART]);
    for at in [0, size - PART as u64] {
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut b).ok()?;
        sum = b.chunks_exact(8).fold(sum, |s, c| s.wrapping_add(u64::from_le_bytes(c.try_into().unwrap())));
    }
    Some(format!("{sum:016x}"))
}

#[derive(Clone, Debug, PartialEq)]
struct Hit {
    file: i64,
    release: String,
    language: String,
    downloads: i64,
    /// Made for this very file.
    exact: bool,
    deaf: bool,
    season: Option<u32>,
    number: Option<u32>,
    title: String,
}

fn hits(v: &Value) -> Vec<Hit> {
    let yes = |v: &Value| v.as_bool().unwrap_or(v.as_i64() == Some(1));
    let one = |x: &Value| {
        let a = &x["attributes"];
        // The user wants none that a machine has translated.
        if yes(&a["ai_translated"]) || yes(&a["machine_translated"]) {
            return None;
        }
        // Those in several parts are for films on two discs.
        let f = a["files"].as_array().filter(|f| f.len() == 1)?.first()?;
        let d = &a["feature_details"];
        let n = |v: &Value| v.as_u64().filter(|n| *n > 0).map(|n| n as u32);
        let text = |v: &Value| v.as_str().unwrap_or("").replace(['\r', '\n'], " ").trim().to_string();
        let release = Some(text(&a["release"])).filter(|r| !r.is_empty()).unwrap_or_else(|| text(&f["file_name"]));
        Some(Hit {
            file: f["file_id"].as_i64()?,
            release,
            language: text(&a["language"]),
            downloads: a["download_count"].as_i64().unwrap_or(0),
            exact: yes(&a["moviehash_match"]),
            deaf: yes(&a["hearing_impaired"]),
            season: n(&d["season_number"]),
            number: n(&d["episode_number"]),
            title: Some(text(&d["title"])).filter(|t| !t.is_empty()).unwrap_or_else(|| text(&d["movie_name"])),
        })
    };
    v["data"].as_array().into_iter().flatten().filter_map(one).collect()
}

fn codes(language: &str) -> &'static str {
    match language {
        "Arabic" => "ar",
        "French" => "fr",
        "Spanish" => "es",
        "German" => "de",
        "Turkish" => "tr",
        "Japanese" => "ja",
        "Italian" => "it",
        "Portuguese" => "pt-br,pt-pt",
        "Russian" => "ru",
        "Korean" => "ko",
        "Chinese" => "zh-cn,zh-tw",
        _ => "en",
    }
}

/// Where a subtitle goes: the player's own folder, as the films' folders are the user's. Its name begins like the film's.
fn place(folder: Option<&Path>, title: &str, film: &Path, h: &Hit) -> PathBuf {
    let tidy = |t: &str| t.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { ' ' } else { c }).collect::<String>().trim_matches([' ', '.']).chars().take(80).collect::<String>();
    let language: String = h.language.chars().filter(|c| c.is_ascii_alphabetic() || *c == '-').collect();
    let root = folder.map_or_else(|| std::env::temp_dir().join(crate::name::FOLDER), Path::to_path_buf).join("downloaded");
    root.join(Some(tidy(title)).filter(|t| !t.is_empty()).unwrap_or("other".into())).join(format!("{}.{language}.{}.srt", film.file_stem().unwrap_or_default().to_string_lossy(), h.file))
}

// ----------------------------------------------------------------------------------------------------------- window

enum Outcome {
    Found(Result<Vec<Hit>>),
    /// Film it is for, the file, downloads left today.
    File(PathBuf, Result<(PathBuf, Option<i64>)>),
    Checked(Account, Result<()>),
}

#[derive(Default)]
pub struct Online {
    pub open: bool,
    ready: bool,
    folder: Option<PathBuf>,
    account: Account,
    /// What is typed into the form, while it is shown.
    form: Option<Account>,
    pass: Pass,
    film: PathBuf,
    text: String,
    language: String,
    hits: Option<Vec<Hit>>,
    job: Option<Receiver<Outcome>>,
    /// The file that is being fetched.
    fetching: Option<i64>,
    note: Option<(String, bool)>,
}

impl Online {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn show(&mut self, p: &Player) {
        if !self.ready {
            (self.ready, self.folder) = (true, p.history.folder());
            self.account = load(self.folder.as_deref());
            self.language = p.subs.auto().1;
        }
        self.open = true;
        self.form = (!self.account.whole()).then(|| self.account.clone());
        let film = PathBuf::from(p.current().unwrap_or_default());
        if film != self.film || self.hits.is_none() {
            self.film = film;
            self.text = wanted(&self.film).text;
            (self.hits, self.note) = (None, None);
            if self.form.is_none() {
                self.search();
            }
        }
    }

    /// For tests: an account that stands for nothing.
    pub fn pretend(&mut self) {
        if SERVER.get().is_some() {
            self.account = Account { key: "key".into(), name: "name".into(), password: "word".into() };
            self.form = None;
            self.search();
        }
    }

    pub fn take_first(&mut self, p: &Player) {
        if let Some(h) = self.hits.as_ref().and_then(|h| h.first().cloned()) {
            self.fetch(&h, p);
        }
    }

    fn start(&mut self, f: impl FnOnce(Service) -> Outcome + Send + 'static) {
        let (tx, rx) = channel();
        let s = Service { account: self.account.clone(), pass: self.pass.clone() };
        std::thread::spawn(move || drop(tx.send(f(s))));
        (self.job, self.note) = (Some(rx), None);
    }

    fn search(&mut self) {
        let w = Wanted { text: self.text.trim().to_string(), codes: codes(&self.language), ..wanted(&self.film) };
        if !w.text.is_empty() {
            self.hits = None;
            self.start(move |s| Outcome::Found(s.search(&w)));
        }
    }

    fn fetch(&mut self, h: &Hit, p: &Player) {
        let (film, h) = (self.film.clone(), h.clone());
        let to = place(self.folder.as_deref(), &p.subs.title, &film, &h);
        let file = h.file;
        self.start(move |s| Outcome::File(film, s.download(&h, &to).map(|left| (to, left))));
        self.fetching = Some(file);
    }

    /// Takes in what came of the work. Call once per frame, also while the window is closed.
    pub fn step(&mut self, p: &mut Player) {
        let Some(r) = &self.job else { return };
        let o = match r.try_recv() {
            Ok(o) => o,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => Outcome::Found(Err(anyhow!("Something went wrong. Please try again."))),
        };
        (self.job, self.fetching) = (None, None);
        match o {
            Outcome::Found(Ok(h)) => self.hits = Some(h),
            Outcome::Found(Err(e)) => self.note = Some((e.to_string(), false)),
            Outcome::File(film, Ok((f, left))) => {
                if p.media.is_some() && p.current().is_some_and(|c| Path::new(c) == film) {
                    p.subs.add(&f);
                    self.note = Some((left.map_or("It is on now, and kept for this film.".into(), |n| format!("It is on now. Downloads left today: {n}")), true));
                }
            }
            Outcome::File(_, Err(e)) => self.note = Some((e.to_string(), false)),
            Outcome::Checked(a, Ok(())) => {
                let kept = keep(self.folder.as_deref(), &a);
                (self.account, self.form) = (a, None);
                self.search();
                if !kept {
                    self.note = Some(("The account works, but it could not be saved.".into(), false));
                }
            }
            Outcome::Checked(_, Err(e)) => self.note = Some((e.to_string(), false)),
        }
    }
}

pub fn window(ctx: &egui::Context, p: &mut Player, u: &mut UiState, escape: bool) {
    u.online.step(p);
    if !u.online.open {
        return;
    }
    if p.media.is_none() {
        u.online.open &= p.opening.is_some();
        return;
    }
    // Another film has begun while the window was open.
    if p.current().is_some_and(|c| Path::new(c) != u.online.film) && !u.online.busy() {
        u.online.show(p);
    }
    let o = &mut u.online;
    let wide = (ctx.content_rect().width() - 90.0).min(620.0);
    let close = look::window(ctx, "Find subtitles online", wide, |ui| if o.form.is_some() { account(ui, o) } else { results(ui, o, p) });
    if close || escape {
        (o.open, o.form) = (false, None);
    }
}

fn note(ui: &mut Ui, o: &Online) {
    if let Some((t, good)) = &o.note {
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new(t).color(if *good { crate::ui::GOOD } else { Color32::from_rgb(240, 180, 70) })).wrap());
    }
}

/// What the service needs, and where it comes from.
fn account(ui: &mut Ui, o: &mut Online) {
    let mut form = o.form.clone().unwrap_or_default();
    let say = |ui: &mut Ui, t: &str| ui.add(egui::Label::new(RichText::new(t).color(look::DIM)).wrap());
    say(ui, "Subtitles come from OpenSubtitles.com, with your own free account. This is needed once.");
    ui.add_space(6.0);
    for (n, t, button, page) in [
        ("1", "Make a free account, or use the one you have.", "Open the site", "https://www.opensubtitles.com"),
        ("2", "Signed in there, open API consumers in your profile and make a new one. It gives you a key.", "Open the page", "https://www.opensubtitles.com/en/consumers"),
        ("3", "Put the key, your name and your password here.", "", ""),
    ] {
        ui.horizontal(|ui| {
            ui.label(RichText::new(n).font(look::title(16.0)).color(look::accent()));
            let room = ui.available_width() - 130.0;
            ui.vertical(|ui| {
                ui.set_width(room);
                ui.add(egui::Label::new(RichText::new(t).color(look::TEXT)).wrap());
            });
            if !button.is_empty() && ui.button(button).on_hover_text(crate::lang::literal(page)).clicked() {
                crate::assoc::open_page(page);
            }
        });
    }
    ui.add_space(8.0);
    let mut enter = false;
    for (name, v, hidden) in [("Key", &mut form.key, true), ("User name", &mut form.name, false), ("Password", &mut form.password, true)] {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::vec2(120.0, 32.0), egui::Sense::hover());
            ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(14.0), look::TEXT);
            let e = egui::TextEdit::singleline(v).id_salt(name).password(hidden).desired_width(ui.available_width() - 24.0).margin(egui::vec2(10.0, 7.0));
            let r = crate::lang::typing(|| ui.add(e));
            enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
    }
    ui.add_space(4.0);
    say(ui, "They are kept on this computer, locked by Windows, and sent only to OpenSubtitles.com.");
    note(ui, o);
    ui.add_space(10.0);
    let mut gone = false;
    ui.horizontal(|ui| {
        let busy = o.busy();
        ui.add_enabled_ui(form.whole() && !busy, |ui| {
            let go = look::primary(ui, look::icon::CHECK, "Check and save", 38.0).clicked() || (enter && ui.is_enabled());
            if go {
                let a = form.clone();
                o.pass = Pass::default();
                o.start(move |s| {
                    let s = Service { account: a.clone(), ..s };
                    Outcome::Checked(a, s.sign_in().map(|_| ()))
                });
            }
        });
        if busy {
            ui.spinner();
        }
        if o.account.whole() && !busy {
            if look::quiet(ui, "", "Back", 38.0).clicked() {
                gone = true;
            }
            if look::quiet(ui, "", "Forget the account", 38.0).clicked() {
                form = Account::default();
                o.account = Account::default();
                o.pass = Pass::default();
                keep(o.folder.as_deref(), &o.account);
            }
        }
    });
    o.form = (!gone).then_some(form);
    if gone && o.hits.is_none() {
        o.search();
    }
}

fn results(ui: &mut Ui, o: &mut Online, p: &Player) {
    let w = wanted(&o.film);
    if let Some((s, n)) = w.number {
        ui.label(RichText::new(if s > 0 { format!("Season {s}, episode {n}") } else { format!("Episode {n}") }).color(look::DIM));
    }
    let mut go = false;
    ui.horizontal(|ui| {
        let r = crate::arabic::field(ui, &mut o.text, "Name in English", ui.available_width() - 236.0, 14.0);
        go |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let before = o.language.clone();
        egui::ComboBox::from_id_salt("online language").width(110.0).selected_text(&o.language).show_ui(ui, |ui| {
            for l in subtrack::language_names() {
                ui.selectable_value(&mut o.language, l.to_string(), l);
            }
        });
        go |= o.language != before;
        ui.add_enabled_ui(!o.busy(), |ui| go |= look::primary(ui, look::icon::SEARCH, "Search", 34.0).clicked());
    });
    if go && !o.busy() {
        o.search();
    }
    ui.add_space(8.0);
    let mut take = None;
    let high = (ui.ctx().content_rect().height() - 330.0).clamp(120.0, 360.0);
    match &o.hits {
        None if o.busy() => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Searching...");
            });
        }
        None => {}
        Some(h) if h.is_empty() => _ = ui.add(egui::Label::new("Nothing was found in this language. Try another language, or the English name of the series.").wrap()),
        Some(h) => {
            egui::ScrollArea::vertical().max_height(high).auto_shrink([false, true]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for h in h {
                    if row(ui, h, o.fetching, o.job.is_some()) {
                        take = Some(h.clone());
                    }
                }
            });
        }
    }
    if let Some(h) = take {
        o.fetch(&h, p);
    }
    note(ui, o);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new("A search sends the name, the episode and a checksum of the file.").color(look::DIM).size(12.0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add_enabled(o.job.is_none(), egui::Button::new("Account...")).clicked() {
                (o.form, o.note) = (Some(o.account.clone()), None);
            }
        });
    });
}

fn row(ui: &mut Ui, h: &Hit, fetching: Option<i64>, busy: bool) -> bool {
    let mut take = false;
    egui::Frame::new().fill(Color32::from_gray(38)).corner_radius(8.0).inner_margin(egui::Margin::symmetric(12, 8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let room = ui.available_width() - 120.0;
            ui.vertical(|ui| {
                ui.set_width(room);
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.add(egui::Label::new(RichText::new(crate::lang::literal(&h.release)).color(look::TEXT)).truncate()).on_hover_text(crate::lang::literal(&h.release));
                ui.horizontal(|ui| {
                    let small = |t: String, c| RichText::new(t).size(12.0).color(c);
                    if h.exact {
                        ui.label(small("Made for this file".into(), crate::ui::GOOD));
                    }
                    ui.label(small(format!("{} downloads", h.downloads), look::DIM));
                    if let (Some(s), Some(n)) = (h.season, h.number) {
                        ui.label(small(format!("Season {s}, episode {n}"), look::DIM));
                    }
                    if h.deaf {
                        ui.label(small("With [sounds]".into(), look::DIM));
                    }
                    if !h.title.is_empty() {
                        ui.add(egui::Label::new(small(crate::lang::literal(&h.title), look::DIM)).truncate());
                    }
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if fetching == Some(h.file) {
                    ui.spinner();
                } else {
                    take = ui.add_enabled(!busy, egui::Button::new("Download").fill(look::LINE).min_size(egui::vec2(92.0, 30.0))).clicked();
                }
            });
        });
    });
    take
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    #[test]
    fn asks_for_the_name_the_world_knows() {
        let w = |p: &str| {
            let w = wanted(Path::new(p));
            (w.text, w.number, w.year)
        };
        assert_eq!(w(r"E:\x\River.Of.Glass.S01E03.1080p.BluRay.mp4"), ("river of glass".into(), Some((1, 3)), None));
        assert_eq!(w(r"E:\x\[SubsPlease] Frieren - 05 (1080p).mkv"), ("frieren".into(), Some((0, 5)), None));
        assert_eq!(w(r"E:\Dark\Season 2\04.mkv"), ("dark".into(), Some((2, 4)), None));
        assert_eq!(w(r"E:\x\Inception.2010.1080p.BluRay.x264.mkv"), ("inception".into(), None, Some(2010)));
    }

    #[test]
    fn the_account_is_locked_and_goes_to_one_site_only() {
        let secret = b"some words";
        let locked = guard(secret, true).unwrap();
        assert!(!locked.windows(secret.len()).any(|w| w == secret));
        assert_eq!(guard(&locked, false).unwrap(), secret);
        for (url, good) in [("https://api.opensubtitles.com/x", true), ("https://vip-api.opensubtitles.com", true), ("https://opensubtitles.com.example.org/", false), ("https://evilopensubtitles.com/", false), ("http://api.opensubtitles.com/", false), ("https://a@api.opensubtitles.com/", false)] {
            assert_eq!(trusted(url), good, "{url}");
        }
        assert!(fetch("GET", "http://127.0.0.1:9/", &[("Api-Key", "a\r\nX: b")], None).is_err());
    }

    #[test]
    fn reads_answers_and_leaves_out_machines() {
        let one = |id: i64, more: Value| {
            let mut a = json!({ "language": "ar", "release": "R", "download_count": 5, "files": [{ "file_id": id, "file_name": "n" }], "feature_details": { "title": "T", "season_number": 1, "episode_number": 2 } });
            a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            json!({ "id": "1", "attributes": a })
        };
        let v = json!({ "data": [one(1, json!({ "moviehash_match": true })), one(2, json!({ "ai_translated": true })), one(3, json!({ "machine_translated": 1 })), one(4, json!({ "files": [] })), one(5, json!({ "release": null })), {}] });
        let h = hits(&v);
        assert_eq!(h.iter().map(|h| (h.file, h.exact, h.release.as_str())).collect::<Vec<_>>(), [(1, true, "R"), (5, false, "n")]);
        assert_eq!((h[0].season, h[0].number), (Some(1), Some(2)));
    }

    /// The whole way against a small server of our own: the first pass has run out, so it signs in again.
    #[test]
    fn signs_in_again_and_fetches_the_file() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        let (root, log) = (at.clone(), Arc::new(Mutex::new(vec![])));
        let seen = log.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let mut c = c.unwrap();
                let (mut t, mut b) = (vec![], [0u8; 4096]);
                loop {
                    let n = c.read(&mut b).unwrap();
                    t.extend_from_slice(&b[..n]);
                    let s = String::from_utf8_lossy(&t).to_string();
                    let size = s.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").and_then(|n| n.parse::<usize>().ok())).unwrap_or(0);
                    if n == 0 || s.split_once("\r\n\r\n").is_some_and(|x| x.1.len() >= size) {
                        break;
                    }
                }
                let s = String::from_utf8_lossy(&t).to_string();
                let first = s.lines().next().unwrap_or("").to_string();
                let (status, body) = if first.contains("/login") {
                    (200, json!({ "token": "new", "base_url": "api.opensubtitles.com" }).to_string())
                } else if first.contains("/download") {
                    if s.contains("Bearer new") { (200, json!({ "link": format!("{root}/file"), "remaining": 9 }).to_string()) } else { (401, "{}".into()) }
                } else if first.contains("/file") {
                    (200, "1\n00:00:01,000 --> 00:00:02,000\nHello\n".into())
                } else {
                    (406, "{}".into())
                };
                seen.lock().unwrap().push(s);
                let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            }
        });
        let s = Service { account: Account { key: "k1".into(), name: "n".into(), password: "p".into() }, pass: Arc::new(Mutex::new(None)) };
        let direct = |path: &str, token: Option<&str>| s.call("POST", &at, path, token, Some(json!({ "file_id": 1 }))).unwrap();
        assert_eq!(direct("/download", Some("old")).status, 401);
        assert_eq!(direct("/login", None).status, 200);
        let a = direct("/download", Some("new"));
        assert_eq!(a.status, 200);
        let link = serde_json::from_slice::<Value>(&a.body).unwrap()["link"].as_str().unwrap().to_string();
        let f = follow("GET", &link, &[], None, |u| parts(u).is_ok()).unwrap();
        assert!(f.body.starts_with(b"1\n"));
        assert_eq!(complaint(&s.call("GET", &at, "/subtitles?x=1", None, None).unwrap(), false).to_string(), "Your downloads for today are used up. More are possible tomorrow.");
        let log = log.lock().unwrap();
        assert!(log[0].contains("Api-Key: k1") && log[0].contains("SubtitleClient"), "{}", log[0]);
        assert!(!log[3].contains("Api-Key") && !log[3].contains("Bearer"), "nothing secret goes along for the file");
    }

    /// Asks the real service once, with a key that is none. Run by hand with --ignored.
    #[test]
    #[ignore]
    fn reaches_the_service() {
        let s = Service { account: Account { key: "none".into(), ..Default::default() }, pass: Default::default() };
        let a = s.call("GET", HOME, "/subtitles?languages=en&query=sintel", None, None).unwrap();
        println!("{} {:?} {}", a.status, a.location, String::from_utf8_lossy(&a.body[..a.body.len().min(300)]));
        println!("{}", complaint(&a, false));
    }
}
