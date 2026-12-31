//! Public, private and friends' servers over the Switch `ssl` service.
//! Requests run on a worker thread so the screen never blocks.
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use nxrs::alloc::{alloc::{alloc_zeroed, Layout}, boxed::Box, ffi::CString, format, string::String, vec, vec::Vec, collections::BTreeMap};
use nxrs_gui::Image;
use nxrs::ssl::Ssl;
use nxrs::thread::Thread;
use nxrs_sys as sys;

use crate::reply;
use nxrs::alloc::string::ToString;
use serde_json::Value;

const GAMES: &core::ffi::CStr = c"games.roblox.com";
const FRIENDS: &core::ffi::CStr = c"friends.roblox.com";
const PRESENCE: &core::ffi::CStr = c"presence.roblox.com";
const USERS: &core::ffi::CStr = c"users.roblox.com";
const THUMBNAILS: &core::ffi::CStr = c"thumbnails.roblox.com";
const MAX_REPLY: usize = 512 * 1024;

#[derive(Clone)]
pub enum Join {
    Instance(String),
    AccessCode(String),
    Follow(u64),
}

pub struct Server {
    pub title: String,
    pub playing: u32,
    /// 0 when unknown.
    pub capacity: u32,
    /// `None` when the server is full.
    pub join: Option<Join>,
    /// 0 when unknown.
    pub ping: u32,
    /// One token per player, for the avatar pictures.
    pub tokens: Vec<String>,
}

pub struct Listing {
    pub servers: Vec<Server>,
    pub next: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Public,
    Friends,
    Private,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Sort {
    Recommended,
    Ping,
    Most,
    Fewest,
}

#[derive(Clone, Copy)]
pub struct Filter {
    pub source: Source,
    pub sort: Sort,
    pub hide_full: bool,
}

pub struct Job {
    pub generation: u32,
    /// 0 until looked up from `universe`.
    pub place: i64,
    pub universe: i64,
    pub filter: Filter,
    pub cursor: Option<String>,
}

pub struct Reply {
    pub generation: u32,
    pub place: i64,
    pub result: Result<Listing, String>,
}

// One slot each way. A newer value replaces an unread one.
static JOB: AtomicPtr<Job> = AtomicPtr::new(core::ptr::null_mut());
static REPLY: AtomicPtr<Reply> = AtomicPtr::new(core::ptr::null_mut());
static AVATAR: AtomicPtr<(String, Image)> = AtomicPtr::new(core::ptr::null_mut());
static WANT: AtomicPtr<Vec<String>> = AtomicPtr::new(core::ptr::null_mut());
static STARTED: AtomicBool = AtomicBool::new(false);
const STACK: usize = 256 * 1024;

fn put<T>(slot: &AtomicPtr<T>, value: T) {
    let old = slot.swap(Box::into_raw(Box::new(value)), Ordering::AcqRel);
    if !old.is_null() {
        // SAFETY: every non-null pointer in a slot came from `Box::into_raw`.
        drop(unsafe { Box::from_raw(old) });
    }
}

fn take<T>(slot: &AtomicPtr<T>) -> Option<T> {
    let value = slot.swap(core::ptr::null_mut(), Ordering::AcqRel);
    // SAFETY: as in `put`; the swap gave this caller sole ownership.
    (!value.is_null()).then(|| *unsafe { Box::from_raw(value) })
}

fn start_worker() -> bool {
    if STARTED.load(Ordering::Acquire) {
        return true;
    }
    let Ok(layout) = Layout::from_size_align(STACK, 0x1000) else { return false; };
    // SAFETY: non-zero size; the stack is never freed.
    let memory = unsafe { alloc_zeroed(layout) };
    if memory.is_null() {
        return false;
    }
    // SAFETY: freshly allocated, `STACK` bytes, used by this thread only.
    let stack = unsafe { core::slice::from_raw_parts_mut(memory, STACK) };
    // Away from the UI thread's core, at the lowest time-sliced priority.
    match Thread::spawn_with(stack, worker, 0x3B, 2) {
        Ok(thread) => {
            // Dropping it would wait for a loop that never ends.
            core::mem::forget(thread);
            STARTED.store(true, Ordering::Release);
            true
        }
        Err(_) => false,
    }
}

fn worker() {
    let mut api = Api { csrf: None };
    let mut cache = BTreeMap::new();
    loop {
        match take(&JOB) {
            Some(mut job) => {
                let result = api.load(&mut job);
                put(&REPLY, Reply { generation: job.generation, place: job.place, result });
            }
            None => match take(&WANT) {
                Some(tokens) => {
                    if let Err(why) = api.avatars(&tokens, &mut cache) {
                        crate::log::line(&format!("avatars: {why}"));
                    }
                }
                // SAFETY: sleeps the calling thread.
                None => unsafe { sys::svcSleepThread(16_000_000) },
            },
        }
    }
}

pub fn request(job: Job) -> bool {
    let started = start_worker();
    if started {
        put(&JOB, job);
    }
    started
}

/// Asks for pictures. A newer request replaces the one in progress.
pub fn want(tokens: Vec<String>) {
    put(&WANT, tokens);
}

pub fn poll_avatar() -> Option<(String, Image)> {
    take(&AVATAR)
}

fn job_waiting() -> bool {
    !JOB.load(Ordering::Acquire).is_null() || !WANT.load(Ordering::Acquire).is_null()
}

/// Waits for the screen to take the last picture. A new job cancels the wait.
fn send_avatar(token: &str, image: &Image) {
    while !job_waiting() {
        if AVATAR.load(Ordering::Acquire).is_null() {
            put(&AVATAR, (String::from(token), image.clone()));
            break;
        }
        // SAFETY: sleeps the calling thread.
        unsafe { sys::svcSleepThread(4_000_000) };
    }
}

/// Downloads one thumbnail and decodes it.
fn picture(url: &str) -> Option<Image> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_at(rest.find('/')?);
    if !host.ends_with(".rbxcdn.com") {
        return None;
    }
    let raw = get_public(&CString::new(host).ok()?, path, 64 * 1024).ok()?;
    let (status, png) = reply::parse(&raw).ok()?;
    if status != 200 {
        return None;
    }
    let header = minipng::decode_png_header(&png).ok()?;
    // Bounds the buffer in case the server sends something else.
    if header.width() > 150 || header.height() > 150 {
        return None;
    }
    let size = header.required_bytes_rgba8bpc();
    let mut buffer = vec![0; size];
    let mut data = minipng::decode_png(&png, &mut buffer).ok()?;
    data.convert_to_rgba8bpc().ok()?;
    let (width, height) = (header.width(), header.height());
    let pixels = data.pixels().get(..width as usize * height as usize * 4)?.to_vec();
    Image::new(width, height, pixels)
}

pub fn poll() -> Option<Reply> {
    take(&REPLY)
}

/// Same layout as libnx's, as `network.rs` relies on.
#[repr(C)]
struct AddrInfo {
    flags: i32,
    family: i32,
    socktype: i32,
    protocol: i32,
    addrlen: u32,
    canonname: *mut u8,
    addr: *const sys::sockaddr,
    next: *mut AddrInfo,
}

unsafe extern "C" {
    fn getaddrinfo(node: *const u8, service: *const u8, hints: *const AddrInfo, out: *mut *mut AddrInfo) -> i32;
    fn freeaddrinfo(list: *mut AddrInfo);
}

struct Fd(i32);

impl Drop for Fd {
    fn drop(&mut self) {
        // SAFETY: a descriptor this value owns.
        unsafe { sys::bsdClose(self.0) };
    }
}

fn connect(host: &core::ffi::CStr) -> Result<Fd, &'static str> {
    // SAFETY: zero is a valid "no preference" hints value.
    let mut hints: AddrInfo = unsafe { core::mem::zeroed() };
    hints.family = 2; // AF_INET
    hints.socktype = 1; // SOCK_STREAM
    let mut list = core::ptr::null_mut();
    // SAFETY: NUL-terminated strings; `list` is freed below.
    if unsafe { getaddrinfo(host.as_ptr().cast(), c"443".as_ptr().cast(), &hints, &mut list) } != 0 || list.is_null() {
        return Err("Could not resolve Roblox");
    }
    // SAFETY: `list` is a valid result until freed.
    let result = unsafe {
        let raw = sys::bsdSocket(2, 1, 0);
        if raw < 0 {
            Err("Could not open a socket")
        } else {
            let fd = Fd(raw);
            if sys::bsdConnect(fd.0, (*list).addr, (*list).addrlen) < 0 {
                Err("Could not connect")
            } else {
                Ok(fd)
            }
        }
    };
    // SAFETY: returned by getaddrinfo above.
    unsafe { freeaddrinfo(list) };
    result
}

/// One HTTPS request, a POST when `body` is set. HTTP/1.0 keeps the reply unchunked.
fn send(host: &core::ffi::CStr, path: &str, body: Option<&str>, csrf: Option<&str>) -> Result<Vec<u8>, String> {
    exchange(host, path, body, csrf, true, MAX_REPLY)
}

/// A GET without the login cookie, for public files that may be large.
pub fn get_public(host: &core::ffi::CStr, path: &str, limit: usize) -> Result<Vec<u8>, String> {
    exchange(host, path, None, None, false, limit)
}

fn secure<T>(
    host: &core::ffi::CStr,
    run: impl FnOnce(&mut nxrs::ssl::Connection<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let ssl_error = |step: &str, error: nxrs::Error| format!("TLS {step} failed: {error:?}");
    let ssl = Ssl::open(1)
        .map_err(|e| ssl_error("service", e))?
        .ok_or("TLS service is busy")?;
    let mut context = ssl
        .create_context(sys::SslVersion_SslVersion_Auto as u32)
        .map_err(|e| ssl_error("context", e))?;
    let socket = connect(host)?;
    let mut connection = context.create_connection().map_err(|e| ssl_error("connection", e))?;
    // Raw bsd descriptor: the app does not use libnx's socket devoptab.
    let duplicate = connection.set_socket_descriptor(socket.0).map_err(|e| ssl_error("socket", e))?;
    let _duplicate = (duplicate >= 0).then(|| Fd(duplicate));
    connection.set_host_name(host).map_err(|e| ssl_error("host name", e))?;
    let verify = sys::SslVerifyOption_SslVerifyOption_PeerCa
        | sys::SslVerifyOption_SslVerifyOption_HostName
        | sys::SslVerifyOption_SslVerifyOption_DateCheck;
    connection.set_verify_option(verify as u32).map_err(|e| ssl_error("verify", e))?;
    connection.do_handshake(&mut []).map_err(|e| ssl_error("handshake", e))?;
    run(&mut connection)
}

fn exchange(host: &core::ffi::CStr, path: &str, body: Option<&str>, csrf: Option<&str>, signed_in: bool, limit: usize) -> Result<Vec<u8>, String> {
    secure(host, |connection| {
        let ssl_error = |step: &str, error: nxrs::Error| format!("TLS {step} failed: {error:?}");
        let method = if body.is_some() { "POST" } else { "GET" };
        let name = host.to_str().unwrap_or("");
        let mut request = format!(
        "{method} {path} HTTP/1.0\r\nHost: {name}\r\nAccept: application/json\r\nAccept-Encoding: identity\r\nUser-Agent: spiked/0.1\r\nConnection: close\r\n"
        );
        let mut cookie = [0u8; 16 * 1024];
        let length = if signed_in { jni::auth_cookie(&mut cookie) } else { 0 };
        if let Ok(value) = core::str::from_utf8(&cookie[..length])
            && !value.is_empty()
        {
            request.push_str("Cookie: .ROBLOSECURITY=");
            request.push_str(value);
            request.push_str("\r\n");
        }
        if let Some(token) = csrf {
            request.push_str(&format!("x-csrf-token: {token}\r\n"));
        }
        if let Some(body) = body {
            request.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len()));
        }
        request.push_str("\r\n");
        request.push_str(body.unwrap_or(""));
        let mut sent = 0;
        while sent < request.len() {
            let n = connection.write(&request.as_bytes()[sent..]).map_err(|e| ssl_error("write", e))?;
            if n == 0 {
                return Err("Connection closed while sending".into());
            }
            sent += n as usize;
        }

        let mut reply = Vec::new();
        let mut chunk = [0u8; 16384];
        loop {
            match connection.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => reply.extend_from_slice(&chunk[..n as usize]),
                // Some servers drop the connection without a TLS close; the JSON parse catches truncation.
                Err(e) if !reply.is_empty() => {
                    crate::log::line(&format!("servers: read stopped after {} bytes: {e:?}", reply.len()));
                    break;
                }
                Err(e) => return Err(ssl_error("read", e)),
            }
            if reply.len() > limit {
                return Err("Reply too large".into());
            }
            if reply::complete(&reply) {
                break;
            }
        }
        Ok(reply)
    })
}

/// A cookie-less GET that follows redirects between GitHub hosts and streams the body.
pub fn download(url: &str, sink: &mut dyn FnMut(&[u8]) -> Result<(), String>) -> Result<(), String> {
    let mut url = String::from(url);
    for _ in 0..5 {
        let rest = url.strip_prefix("https://").ok_or("not an HTTPS address")?;
        let (host, path) = rest.split_at(rest.find('/').ok_or("address has no path")?);
        if host != "github.com" && !host.ends_with(".githubusercontent.com") {
            return Err(format!("refusing to download from {host}"));
        }
        let request = format!(
            "GET {path} HTTP/1.0\r\nHost: {host}\r\nAccept-Encoding: identity\r\nUser-Agent: spiked/0.1\r\nConnection: close\r\n\r\n"
        );
        let host = CString::new(host).map_err(|_| "bad host")?;
        let next = secure(&host, |connection| stream(connection, request.as_bytes(), sink))?;
        match next {
            Some(location) => url = location,
            None => return Ok(()),
        }
    }
    Err("too many redirects".into())
}

fn stream(
    connection: &mut nxrs::ssl::Connection<'_>,
    request: &[u8],
    sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
) -> Result<Option<String>, String> {
    let mut sent = 0;
    while sent < request.len() {
        let n = connection.write(&request[sent..]).map_err(|e| format!("TLS write failed: {e:?}"))?;
        if n == 0 {
            return Err("Connection closed while sending".into());
        }
        sent += n as usize;
    }
    let mut chunk = vec![0u8; 64 * 1024];
    let mut head = Vec::new();
    let end = loop {
        let n = connection.read(&mut chunk).map_err(|e| format!("TLS read failed: {e:?}"))?;
        if n == 0 || head.len() > 64 * 1024 {
            return Err("bad reply headers".into());
        }
        head.extend_from_slice(&chunk[..n as usize]);
        if let Some(at) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break at + 4;
        }
    };
    let status = head.split(|b| *b == b' ').nth(1).unwrap_or_default();
    if matches!(status, b"301" | b"302" | b"303" | b"307" | b"308") {
        return reply::head_value(&head, "location")
            .map(|location| Some(location.into()))
            .ok_or_else(|| "redirect without a location".into());
    }
    if status != b"200" {
        return Err(format!("HTTP {}", String::from_utf8_lossy(status)));
    }
    let length: usize = reply::head_value(&head, "content-length")
        .and_then(|n| n.parse().ok())
        .ok_or("reply has no length")?;
    let mut received = head.len() - end;
    sink(&head[end..])?;
    while received < length {
        let n = connection.read(&mut chunk).map_err(|e| format!("TLS read failed: {e:?}"))? as usize;
        if n == 0 {
            return Err("download cut off".into());
        }
        received += n;
        sink(&chunk[..n])?;
    }
    if received != length {
        return Err("reply longer than announced".into());
    }
    Ok(None)
}

fn encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

struct Api {
    csrf: Option<String>,
}

impl Api {
    fn avatars(&mut self, tokens: &[String], cache: &mut BTreeMap<String, Image>) -> Result<(), String> {
        if cache.len() > 256 {
            cache.clear();
        }
        let mut missing = Vec::new();
        for token in tokens {
            match cache.get(token) {
                Some(image) => send_avatar(token, image),
                None => missing.push(token),
            }
        }
        for chunk in missing.chunks(40) {
            if job_waiting() {
                break;
            }
            let body: Vec<Value> = chunk
                .iter()
                .map(|token| serde_json::json!({
                    "requestId": token, "token": token, "type": "AvatarHeadShot",
                    "size": "48x48", "format": "Png", "isCircular": true,
                }))
                .collect();
            let json = self.json(THUMBNAILS, "/v1/batch", Some(Value::Array(body)))?;
            for item in list(&json["data"])? {
                if job_waiting() {
                    break;
                }
                // Pictures still being rendered are skipped; Refresh asks again.
                if let (Some(token), Some(url)) = (item["requestId"].as_str(), item["imageUrl"].as_str())
                    && let Some(image) = picture(url)
                {
                    cache.insert(token.into(), image.clone());
                    send_avatar(token, &image);
                }
            }
        }
        Ok(())
    }

    /// Sends a request and parses the JSON of a 200 reply.
    fn json(&mut self, host: &core::ffi::CStr, path: &str, body: Option<Value>) -> Result<Value, String> {
        let body = body.map(|body| body.to_string());
        let mut raw = send(host, path, body.as_deref(), self.csrf.as_deref())?;
        let (mut status, mut content) = reply::parse(&raw).map_err(|why| format!("Bad reply: {why}"))?;
        // Roblox rejects the first POST and hands out the token to repeat it with.
        if status == 403
            && body.is_some()
            && let Some(token) = reply::head_value(&raw, "x-csrf-token")
        {
            self.csrf = Some(token.into());
            raw = send(host, path, body.as_deref(), self.csrf.as_deref())?;
            (status, content) = reply::parse(&raw).map_err(|why| format!("Bad reply: {why}"))?;
        }
        let json: Result<Value, _> = serde_json::from_slice(&content);
        match status {
            200 => json.map_err(|_| "Unreadable reply".into()),
            429 => Err("Too many requests. Wait a little, then refresh.".into()),
            _ => {
                // Roblox explains errors as {"errors":[{"message":...}]}.
                let json = json.unwrap_or_default();
                let reason = json["errors"][0]["message"].as_str().unwrap_or("no reason given");
                Err(format!("Roblox answered HTTP {status}: {reason}"))
            }
        }
    }

    fn load(&mut self, job: &mut Job) -> Result<Listing, String> {
        if job.place == 0 {
            let json = self.json(GAMES, &format!("/v1/games?universeIds={}", job.universe), None)?;
            job.place = json["data"][0]["rootPlaceId"].as_i64().filter(|id| *id > 0).ok_or("Could not find this experience")?;
        }
        let order = match job.filter.sort {
            Sort::Recommended => "Desc&orderBy=Recommended",
            Sort::Ping => "Desc&orderBy=BestLatency",
            Sort::Most => "Desc",
            Sort::Fewest => "Asc",
        };
        let mut path = match job.filter.source {
            Source::Friends => return self.friends(job),
            Source::Public => format!(
                "/v2/games/{}/servers/Public?sortOrder={order}&excludeFullGames={}",
                job.place, job.filter.hide_full
            ),
            Source::Private => format!("/v1/games/{}/private-servers?sortOrder=Desc&limit=25", job.place),
        };
        if let Some(cursor) = &job.cursor {
            path.push_str("&cursor=");
            path.push_str(&encode(cursor));
        }
        let json = self.json(GAMES, &path, None)?;
        let servers = list(&json["data"])?.iter().filter_map(|server| server_row(server, job.filter)).collect();
        let next = json["nextPageCursor"].as_str().filter(|c| CString::new(*c).is_ok()).map(String::from);
        Ok(Listing { servers, next })
    }

    /// One row per friend who is in this experience and lets you join.
    fn friends(&mut self, job: &Job) -> Result<Listing, String> {
        let me = self.json(USERS, "/v1/users/authenticated", None)?["id"].as_u64().ok_or("Not signed in")?;
        let friends = self.json(FRIENDS, &format!("/v1/users/{me}/friends"), None)?;
        let ids: Vec<u64> = list(&friends["data"])?.iter().filter_map(|f| f["id"].as_u64()).collect();
        let mut here = Vec::new();
        for chunk in ids.chunks(50) {
            let json = self.json(PRESENCE, "/v1/presence/users", Some(serde_json::json!({ "userIds": chunk })))?;
            for user in list(&json["userPresences"])? {
                let same = user["rootPlaceId"].as_i64() == Some(job.place)
                    || (job.universe > 0 && user["universeId"].as_i64() == Some(job.universe));
                if same && let Some(id) = user["userId"].as_u64() {
                    here.push(id);
                }
            }
        }
        if here.is_empty() {
            return Ok(Listing { servers: Vec::new(), next: None });
        }
        let names = self.json(USERS, "/v1/users", Some(serde_json::json!({ "userIds": here })))?;
        let servers = list(&names["data"])?
            .iter()
            .filter_map(|user| {
                let id = user["id"].as_u64()?;
                Some(Server {
                    title: user["displayName"].as_str().unwrap_or("Friend").into(),
                    playing: 1,
                    capacity: 0,
                    ping: 0,
                    tokens: Vec::new(),
                    join: Some(Join::Follow(id)),
                })
            })
            .collect();
        Ok(Listing { servers, next: None })
    }
}

/// Startup sign-in: asks Roblox who the stored cookie belongs to.
/// Only the HTTP status and returned userId are logged, never the cookie.
pub fn fetch_user_id() {
    match send(USERS, "/v1/users/authenticated", None, None) {
        Ok(raw) => match reply::parse(&raw) {
            Ok((status, content)) => {
                                    let user_id = serde_json::from_slice::<serde_json::Value>(&content)
                        .ok()
                        .and_then(|v| v["id"].as_i64())
                        .unwrap_or(0);
                jni::set_user_id(user_id);
                if status != 200 {
                    crate::log::line(&format!("sign-in check: HTTP {status}"));
                }
            }
            Err(why) => crate::log::line(&format!("sign-in check: bad reply: {why}")),
        },
        Err(e) => crate::log::line(&format!("sign-in check: {e}")),
    }
}

fn list(value: &Value) -> Result<&Vec<Value>, String> {
    value.as_array().ok_or_else(|| "Unreadable list".into())
}

/// The id or code goes into the launch JSON, so only accept safe characters.
fn safe(value: &Value) -> Option<String> {
    let text = value.as_str()?;
    let ok = !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    ok.then(|| text.into())
}

fn server_row(server: &Value, filter: Filter) -> Option<Server> {
    let private = filter.source == Source::Private;
    let join = if private { Join::AccessCode(safe(&server["accessCode"])?) } else { Join::Instance(safe(&server["id"])?) };
    let playing = server["playing"]
        .as_u64()
        .unwrap_or_else(|| server["players"].as_array().map_or(0, |players| players.len() as u64));
    let capacity = server["maxPlayers"].as_u64().unwrap_or(0);
    let full = capacity > 0 && playing >= capacity;
    if full && filter.hide_full {
        return None;
    }
    let title = if private {
        server["name"].as_str().unwrap_or("Private server").into()
    } else {
        // Like the site: "ID: 1c6a-49d8".
        let id = server["id"].as_str().unwrap_or("");
        format!("ID: {}-{}", id.get(..4).unwrap_or(""), id.get(9..13).unwrap_or(""))
    };
    let ping = server["ping"].as_u64().unwrap_or(0) as u32;
    let tokens = server["playerTokens"].as_array().map_or_else(Vec::new, |all| {
        all.iter().take(8).filter_map(safe).collect()
    });
    Some(Server { title, playing: playing as u32, capacity: capacity as u32, join: (!full).then_some(join), ping, tokens })
}
