// ---- windows, drawings and 3D worlds ----
// A window is a small page that only this computer can open, shown without the buttons of a browser.
// The two sides talk over a WebSocket: drawings go there, and keys, clicks and fields come back.
use std::collections::{HashSet, BTreeMap, BTreeSet};
use std::time::{Duration, Instant};
use std::net::{TcpListener, TcpStream};

#[derive(Default)]
struct UiState {
    /// What is being drawn, and the same as plain text.
    page: String,
    words: String,
    /// The last finished page, and everything that has to be told again after a reload.
    shown: String,
    kept: BTreeMap<String, String>,
    out: VecDeque<String>,
    told: VecDeque<Vec<String>>,
    keys: HashSet<String>,
    coming: HashSet<String>,
    hit: HashSet<String>,
    /// x, y, held, clicked, wheel, right button held
    mouse: [f64; 6],
    clicks: (f64, f64),
    /// Numbers of the 3D shapes: where, how turned, how big, half its size.
    shapes: BTreeMap<i64, [Vec<f64>; 4]>,
    moved: BTreeSet<i64>,
    picked: i64,
    count: i64,
    files: Vec<String>,
    line: u64,
    launched: bool,
    gone: Option<Instant>,
    closed: bool,
    listened: bool,
    sent: u64,
    drawn: u64,
    last: Option<Instant>,
    delta: f64,
    frames: u64,
}
struct Ui { key: String, port: u16, start: String, size: (i64, i64), state: Mutex<UiState>, changed: Condvar }
static UI: Mutex<Vec<Arc<Ui>>> = Mutex::new(Vec::new());

fn ui(id: i64) -> Arc<Ui> { UI.lock().unwrap_or_else(|e| e.into_inner())[id as usize].clone() }
fn ui_quiet() -> bool {
    static Q: LazyLock<bool> = LazyLock::new(|| std::env::var_os("XOCO_REPORT").is_some() || std::env::var("XOCO_WINDOW").is_ok_and(|v| v == "off"));
    *Q || TESTING.load(At::Relaxed) > 0
}
impl Ui {
    fn hold(&self) -> MutexGuard<'_, UiState> { self.state.lock().unwrap_or_else(|e| e.into_inner()) }
    fn nap<'a>(&self, s: MutexGuard<'a, UiState>, ms: u64) -> MutexGuard<'a, UiState> {
        self.changed.wait_timeout(s, Duration::from_millis(ms)).unwrap_or_else(|e| e.into_inner()).0
    }
    fn url(&self) -> String { format!("http://127.0.0.1:{}/{}/", self.port, self.key) }
    /// Open the window the first time, and wait until it is there.
    fn open(&self) {
        if ui_quiet() { return }
        let mut s = self.hold();
        if s.launched { return }
        s.launched = true;
        let _ = std::io::stdout().flush();
        ui_launch(&self.url(), self.size);
        let from = Instant::now();
        let mut said = false;
        while s.line == 0 && !s.closed {
            s = self.nap(s, 200);
            if !said && std::env::var_os("XOCO_WINDOW").is_none() && from.elapsed().as_secs() > 15 { said = true; eprintln!("Open this in a browser: {}", self.url()) }
        }
    }
}
impl UiState {
    fn over(&mut self) -> bool {
        if self.gone.is_some_and(|g| g.elapsed().as_millis() > 1200) { self.closed = true }
        self.closed
    }
    /// Everything that moved in a 3D world since the last time.
    fn news(&mut self) -> String {
        let mut o = String::from("T");
        for i in std::mem::take(&mut self.moved) {
            let Some(s) = self.shapes.get(&i) else { continue };
            o += &format!("{i}");
            for v in s[..3].iter().flatten() { o += &format!(" {:.5}", v); }
            o.push('\n');
        }
        o
    }
}
/// A program that showed a window but never listened to it stays until the window is closed.
fn ui_end() {
    let all = UI.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for w in all {
        let mut s = w.hold();
        while s.launched && !s.listened && !s.over() { s = w.nap(s, 200) }
        // Let the last page arrive.
        let from = Instant::now();
        while s.launched && !s.closed && !s.out.is_empty() && from.elapsed().as_millis() < 500 { s = w.nap(s, 20) }
    }
}
pub fn fn_x_uiOpen(kind: i64, title: &XStr, width: i64, height: i64) -> i64 {
    let _ = AT_END.set(ui_end);
    let line = if ui_quiet() { None } else { Some(TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| fail(&format!("cannot make a window: {e}"), 0))) };
    let port = line.as_ref().and_then(|l| l.local_addr().ok()).map_or(0, |a| a.port());
    let size = (width.clamp(120, 8000), height.clamp(80, 8000));
    let start = format!("S{kind}\t{}\t{}\t{}", size.0, size.1, title.as_str().replace(['\t', '\n'], " "));
    let w = Arc::new(Ui { key: format!("{:016x}{:016x}", bits(), bits()), port, start, size, state: Default::default(), changed: Condvar::new() });
    if let Some(l) = line {
        let w = w.clone();
        std::thread::spawn(move || for c in l.incoming().flatten() { let w = w.clone(); std::thread::spawn(move || ui_answer(&w, c)); });
    }
    let mut all = UI.lock().unwrap_or_else(|e| e.into_inner());
    all.push(w);
    all.len() as i64 - 1
}
fn ui_launch(url: &str, size: (i64, i64)) {
    // Somebody who wants to open it elsewhere asks for the address.
    if std::env::var("XOCO_WINDOW").is_ok_and(|v| v == "address") { return eprintln!("{url}") }
    let run = |c: &str, a: &[&str]| std::process::Command::new(c).args(a).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().is_ok();
    // The frame of a window takes some room too.
    let (app, big) = (format!("--app={url}"), format!("--window-size={},{}", size.0 + 16, size.1 + 39));
    let own: Vec<String> = if cfg!(windows) {
        let at = |v: &str, p: &str| std::env::var(v).map(|d| format!("{d}\\{p}")).unwrap_or_default();
        let (edge, chrome) = ("Microsoft\\Edge\\Application\\msedge.exe", "Google\\Chrome\\Application\\chrome.exe");
        vec![at("ProgramFiles(x86)", edge), at("ProgramFiles", edge), at("ProgramFiles", chrome), at("ProgramFiles(x86)", chrome), at("LOCALAPPDATA", chrome)]
    } else if cfg!(target_os = "macos") {
        ["Google Chrome", "Microsoft Edge", "Chromium", "Brave Browser"].iter().map(|n| format!("/Applications/{n}.app/Contents/MacOS/{n}")).collect()
    } else {
        ["google-chrome", "chromium", "chromium-browser", "microsoft-edge"].iter().map(|n| format!("/usr/bin/{n}")).collect()
    };
    let own = own.into_iter().find(|p| !p.is_empty() && std::path::Path::new(p).exists());
    if own.is_some_and(|p| run(&p, &[&app, &big])) { return }
    let done = if cfg!(windows) { run("rundll32", &["url.dll,FileProtocolHandler", url]) } else if cfg!(target_os = "macos") { run("open", &[url]) } else { run("xdg-open", &[url]) };
    if !done { eprintln!("Open this in a browser: {url}") }
}

// ---- the line to the window ----
fn ui_sha1(data: &[u8]) -> [u8; 20] {
    let mut h = [0x67452301u32, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let mut m = data.to_vec();
    m.push(0x80);
    while m.len() % 64 != 56 { m.push(0) }
    m.extend(((data.len() * 8) as u64).to_be_bytes());
    for c in m.chunks(64) {
        let mut w = [0u32; 80];
        for i in 0..16 { w[i] = u32::from_be_bytes(c[i * 4..i * 4 + 4].try_into().unwrap()) }
        for i in 16..80 { w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1) }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, x) in w.iter().enumerate() {
            let (f, k) = match i / 20 { 0 => (b & c | !b & d, 0x5A827999), 1 => (b ^ c ^ d, 0x6ED9EBA1), 2 => (b & c | b & d | c & d, 0x8F1BBCDC), _ => (b ^ c ^ d, 0xCA62C1D6u32) };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*x);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, t);
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) { *x = x.wrapping_add(y) }
    }
    let mut out = [0; 20];
    for (i, x) in h.iter().enumerate() { out[i * 4..i * 4 + 4].copy_from_slice(&x.to_be_bytes()) }
    out
}
fn ui_base64(d: &[u8]) -> String {
    let set = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    d.chunks(3).flat_map(|c| {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        (0..4).map(move |i| if i > c.len() { '=' } else { set[(n >> (18 - 6 * i) & 63) as usize] as char })
    }).collect()
}
/// One question from the page. Other pages do not know the key, and other names of this computer are refused.
fn ui_answer(w: &Arc<Ui>, mut c: TcpStream) -> Option<()> {
    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = c.set_nodelay(true);
    let mut got = vec![];
    while !got.ends_with(b"\r\n\r\n") {
        let mut one = [0u8];
        if c.read(&mut one).ok()? == 0 || got.len() > 32768 { return None }
        got.push(one[0]);
    }
    let head = String::from_utf8_lossy(&got).into_owned();
    let mut first = head.lines().next()?.split(' ');
    let (how, path) = (first.next()?, first.next()?.to_string());
    let field = |n: &str| head.lines().find_map(|l| l.split_once(':').filter(|x| x.0.eq_ignore_ascii_case(n)).map(|x| x.1.trim().to_string()));
    let mut say = |code: &str, kind: &str, body: &[u8]| {
        let _ = c.write_all(format!("HTTP/1.1 {code}\r\nContent-Type: {kind}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nX-Frame-Options: DENY\r\nContent-Security-Policy: default-src 'self' data: blob:; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self' ws://127.0.0.1:{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", w.port, body.len()).as_bytes());
        let _ = c.write_all(body);
    };
    let here = format!("127.0.0.1:{}", w.port);
    let ours = how == "GET" && field("host").as_ref() == Some(&here) && field("origin").is_none_or(|o| o == format!("http://{here}"));
    let Some(what) = path.strip_prefix(&format!("/{}/", w.key)).filter(|_| ours) else { say("404 Not Found", "text/plain", b""); return None };
    if what.is_empty() {
        say("200 OK", "text/html; charset=utf-8", UI_PAGE.as_bytes());
        return Some(());
    }
    // Only files that the program itself named.
    if let Some(n) = what.strip_prefix("file/") {
        let name = w.hold().files.get(n.parse::<usize>().ok()?)?.clone();
        let kind = match name.rsplit('.').next().unwrap_or("").to_lowercase().as_str() { "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "svg" => "image/svg+xml", "webp" => "image/webp", "wav" => "audio/wav", "mp3" => "audio/mpeg", "ogg" => "audio/ogg", _ => "application/octet-stream" };
        match std::fs::read(&name) { Ok(d) => say("200 OK", kind, &d), Err(_) => say("404 Not Found", "text/plain", b"") }
        return Some(());
    }
    let key = field("sec-websocket-key").filter(|_| what == "line")?;
    let answer = ui_base64(&ui_sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes()));
    c.write_all(format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {answer}\r\n\r\n").as_bytes()).ok()?;
    let _ = c.set_read_timeout(None);
    let me = {
        let mut s = w.hold();
        s.line += 1;
        s.gone = None;
        s.keys.clear();
        s.drawn = s.sent;
        s.out = std::iter::once(w.start.clone()).chain(s.kept.values().cloned()).collect();
        if !s.shown.is_empty() { let p = s.shown.clone(); s.out.push_back(p) }
        s.moved = s.shapes.keys().copied().collect();
        s.line
    };
    w.changed.notify_all();
    let (w2, mut to) = (w.clone(), c.try_clone().ok()?);
    std::thread::spawn(move || loop {
        let mut s = w2.hold();
        while s.out.is_empty() && s.line == me && s.gone.is_none() && !s.closed { s = w2.nap(s, 1000) }
        if s.line != me || s.gone.is_some() { return }
        let Some(m) = s.out.pop_front() else { let _ = to.shutdown(std::net::Shutdown::Both); return };
        drop(s);
        let mut b = vec![0x81u8];
        match m.len() { n @ 0..=125 => b.push(n as u8), n @ 126..=65535 => { b.push(126); b.extend((n as u16).to_be_bytes()) } n => { b.push(127); b.extend((n as u64).to_be_bytes()) } }
        b.extend(m.as_bytes());
        if to.write_all(&b).is_err() { return }
        w2.changed.notify_all();
    });
    let _ = ui_listen(w, &mut std::io::BufReader::new(c));
    let mut s = w.hold();
    if s.line == me { s.gone = Some(Instant::now()) }
    drop(s);
    w.changed.notify_all();
    Some(())
}
fn ui_listen(w: &Ui, c: &mut impl Read) -> Option<()> {
    let mut all = vec![];
    loop {
        let mut h = [0u8; 2];
        c.read_exact(&mut h).ok()?;
        let mut n = (h[1] & 127) as usize;
        if n == 126 { let mut b = [0; 2]; c.read_exact(&mut b).ok()?; n = u16::from_be_bytes(b) as usize }
        else if n == 127 { let mut b = [0; 8]; c.read_exact(&mut b).ok()?; n = u64::from_be_bytes(b) as usize }
        if n + all.len() > 64 << 20 || h[1] & 128 == 0 { return None }
        let mut mask = [0; 4];
        c.read_exact(&mut mask).ok()?;
        let mut b = vec![0; n];
        c.read_exact(&mut b).ok()?;
        b.iter_mut().enumerate().for_each(|(i, x)| *x ^= mask[i % 4]);
        match h[0] & 15 { 8 => return None, 0..=2 => all.extend(b), _ => continue }
        if h[0] & 128 == 0 { continue }
        let m = String::from_utf8(std::mem::take(&mut all)).ok()?;
        let parts: Vec<&str> = m[1.min(m.len())..].split('\u{1}').collect();
        let num = |i: usize| parts.get(i).and_then(|p| p.parse::<f64>().ok()).unwrap_or(0.0);
        let mut s = w.hold();
        match m.chars().next() {
            Some('e') => s.told.push_back(parts.iter().map(|p| p.to_string()).collect()),
            Some('a') => s.drawn = num(0) as u64,
            Some('k') => { let k = parts[0].to_string(); s.coming.insert(k.clone()); s.keys.insert(k); }
            Some('u') => { s.keys.remove(parts[0]); }
            Some('b') => s.keys.clear(),
            Some('m') => { (s.mouse[0], s.mouse[1]) = (num(0), num(1)) }
            Some('d') => { (s.mouse[0], s.mouse[1]) = (num(0), num(1)); if num(2) == 0.0 { s.mouse[2] = 1.0; s.clicks.0 = 1.0; s.picked = num(3) as i64 } else { s.mouse[5] = 1.0 } }
            Some('r') => if num(0) == 0.0 { s.mouse[2] = 0.0 } else { s.mouse[5] = 0.0 },
            Some('w') => s.clicks.1 += num(0),
            _ => {}
        }
        drop(s);
        w.changed.notify_all();
    }
}

// ---- what the module `ui` uses ----
pub fn fn_x_uiAdd(id: i64, html: &XStr, said: &XStr) {
    let w = ui(id);
    let mut s = w.hold();
    s.page.push_str(html.as_str());
    if !said.as_str().is_empty() { s.words.push_str(said.as_str()); s.words.push('\n') }
}
pub fn fn_x_uiClear(id: i64) { let w = ui(id); let mut s = w.hold(); s.page.clear(); s.words.clear() }
pub fn fn_x_uiWords(id: i64) -> XStr { owned(ui(id).hold().words.trim_end().to_string()) }
/// The drawing so far, one line for everything that was drawn, for tests.
pub fn fn_x_uiDrawn(id: i64) -> XStr {
    let w = ui(id);
    let s = w.hold();
    let all: Vec<String> = s.page.lines().map(|l| {
        let mut p = l.split('\t');
        let name = match p.next().unwrap_or("") { "C" => "clear", "c" => "setColor", "a" => "setAlpha", "w" => "setWidth", "f" => "setFont", "R" => "fillRect", "r" => "drawRect", "O" => "fillOval", "o" => "drawOval", "l" => "drawLine", "P" => "fillPolygon", "p" => "drawPolygon", "t" => "drawText", "i" => "drawImage", "(" => "save", ")" => "restore", ">" => "translate", "@" => "rotate", _ => "scale" };
        std::iter::once(name).chain(p.map(|v| v.strip_suffix(".0").unwrap_or(v))).collect::<Vec<_>>().join(" ")
    }).collect();
    owned(all.join("\n"))
}
/// Send something at once; `keep` says it again after a reload.
pub fn fn_x_uiSend(id: i64, text: &XStr, keep: bool) {
    let w = ui(id);
    let mut s = w.hold();
    if ui_quiet() { return }
    if keep {
        // The newest color of a shape replaces the one before.
        let t = text.as_str();
        let end = t.match_indices('\t').nth(if t.starts_with('=') { 1 } else { 0 }).map_or(t.len(), |i| i.0 + 1);
        s.kept.insert(t[..end].to_string(), t.to_string());
    }
    if s.line > 0 { s.out.push_back(text.as_str().to_string()) }
    drop(s);
    w.changed.notify_all();
}
pub fn fn_x_uiShow(id: i64) {
    let w = ui(id);
    {
        let mut s = w.hold();
        let page = format!("P{}", s.page);
        if s.line > 0 { s.out.push_back(page.clone()) }
        s.shown = page;
    }
    w.changed.notify_all();
    w.open();
}
/// Names and values of what was done; nothing after `wait` milliseconds (0 waits for ever), or `-` when the window is closed.
pub fn fn_x_uiNext(id: i64, wait: i64) -> Vec<XStr> {
    let w = ui(id);
    w.hold().listened = true;
    let from = Instant::now();
    let mut s = w.hold();
    loop {
        if let Some(t) = s.told.pop_front() { return t.into_iter().map(owned).collect() }
        if ui_quiet() || s.over() { s.closed = true; return vec![owned("-".into())] }
        let left = if wait > 0 { (wait as u128).saturating_sub(from.elapsed().as_millis()) } else { 1000 };
        if left == 0 { return vec![] }
        s = w.nap(s, left.min(300) as u64);
    }
}
pub fn fn_x_uiPress(id: i64, parts: &Vec<XStr>) {
    let w = ui(id);
    let mut s = w.hold();
    match parts[0].as_str() {
        "$key" => { let k = parts[1].as_str().to_string(); s.coming.insert(k.clone()); s.keys.insert(k); }
        "$up" => { s.keys.remove(parts[1].as_str()); }
        "$mouse" => { let n = |i: usize| parts[i].as_str().parse().unwrap_or(0.0); (s.mouse[0], s.mouse[1], s.clicks.0) = (n(1), n(2), 1.0) }
        _ => s.told.push_back(parts.iter().map(|p| p.as_str().to_string()).collect()),
    }
}
/// Show the drawing and wait for the next one. False when the window is closed.
pub fn fn_x_uiFrame(id: i64, fps: i64, world: bool) -> bool {
    let w = ui(id);
    let quiet = ui_quiet();
    w.open();
    let mut s = w.hold();
    s.listened = true;
    s.frames += 1;
    if !quiet {
        let n = s.sent + 1;
        let news = if world { s.news() } else { String::new() };
        let m = format!("D{n}\n{news}{}{}", if world { "\u{1}" } else { "" }, s.page);
        s.sent = n;
        s.out.push_back(m);
        w.changed.notify_all();
        // A window that nobody can see draws nothing: go on slowly then.
        let from = Instant::now();
        while s.drawn < n && !s.over() && from.elapsed().as_millis() < 250 { s = w.nap(s, 50) }
    }
    s.page.clear();
    s.words.clear();
    let each = Duration::from_secs_f64(1.0 / fps.clamp(1, 1000) as f64);
    if let Some(l) = s.last.filter(|_| !quiet) {
        let past = l.elapsed();
        if past < each { drop(s); std::thread::sleep(each - past); s = w.hold() }
    }
    s.delta = if quiet { each.as_secs_f64() } else { s.last.map_or(each.as_secs_f64(), |l| l.elapsed().as_secs_f64()).min(0.25) };
    s.last = Some(Instant::now());
    s.hit = std::mem::take(&mut s.coming);
    (s.mouse[3], s.mouse[4]) = std::mem::take(&mut s.clicks);
    // Without a window (in tests), a drawing goes on for 120 pictures.
    if quiet && s.frames > 120 { s.closed = true }
    !s.over()
}
pub fn fn_x_uiIsOpen(id: i64) -> bool { !ui(id).hold().over() }
pub fn fn_x_uiClose(id: i64) { let w = ui(id); w.hold().closed = true; w.changed.notify_all() }
/// 0: held down, 1: pressed since the last picture.
pub fn fn_x_uiKey(id: i64, name: &XStr, how: i64) -> bool {
    let w = ui(id);
    let s = w.hold();
    let n = name.as_str().to_lowercase();
    if how == 0 { s.keys.contains(&n) } else { s.hit.contains(&n) }
}
pub fn fn_x_uiKeys(id: i64) -> Vec<XStr> { let mut k: Vec<String> = ui(id).hold().hit.iter().cloned().collect(); k.sort(); k.into_iter().map(owned).collect() }
pub fn fn_x_uiMouse(id: i64, what: i64) -> f64 { let w = ui(id); let s = w.hold(); if what == 6 { s.delta } else if what == 7 { s.picked as f64 } else { s.mouse[what as usize] } }
/// Where the page finds this file.
pub fn fn_x_uiFile(id: i64, path: &XStr) -> XStr {
    let w = ui(id);
    let mut s = w.hold();
    let n = s.files.iter().position(|f| f == path.as_str()).unwrap_or_else(|| { s.files.push(path.as_str().to_string()); s.files.len() - 1 });
    owned(format!("file/{n}"))
}
pub fn fn_x_uiShape(id: i64, half: &Vec<f64>) -> i64 {
    let w = ui(id);
    let mut s = w.hold();
    s.count += 1;
    let n = s.count;
    s.shapes.insert(n, [vec![0.0; 3], vec![0.0; 3], vec![1.0; 3], half.clone()]);
    s.moved.insert(n);
    n
}
/// 0: where, 1: how turned, 2: how big, 3: half its size.
pub fn fn_x_uiGet(id: i64, shape: i64, what: i64, part: i64) -> f64 { ui(id).hold().shapes.get(&shape).map_or(0.0, |s| s[what as usize][part as usize]) }
pub fn fn_x_uiSet(id: i64, shape: i64, what: i64, x: f64, y: f64, z: f64, add: bool) {
    let w = ui(id);
    let mut s = w.hold();
    let Some(v) = s.shapes.get_mut(&shape).map(|v| &mut v[what as usize]) else { return };
    let new = if add { [v[0] + x, v[1] + y, v[2] + z] } else { [x, y, z] };
    if v[..] != new { *v = new.to_vec(); s.moved.insert(shape); }
}
pub fn fn_x_uiDrop(id: i64, shape: i64) {
    let w = ui(id);
    let mut s = w.hold();
    s.shapes.remove(&shape);
    s.kept.remove(&format!("+{shape}\t"));
    let also = format!("={shape}\t");
    let old: Vec<String> = s.kept.range(also.clone()..).map(|k| k.0).take_while(|k| k.starts_with(&also)).cloned().collect();
    old.iter().for_each(|k| { s.kept.remove(k); });
    if s.line > 0 { s.out.push_back(format!("-{shape}")) }
}
