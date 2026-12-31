//! Where GitHub's webhooks come: see webhooks.pact.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::VecDeque;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "webhooks.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;
#[import(module = "theater:simple/message-server-host", name = "send")]
fn send_message(actor_id: String, msg: Value) -> Result<(), String>;
#[import(module = "theater:simple/filesystem", name = "read-file")]
fn read_file(path: String) -> Value;
#[import(module = "theater:simple/timer", name = "now")]
fn clock() -> u64;

#[import(module = "theater:simple/tcp", name = "listen")]
fn tcp_listen(address: String) -> Result<String, String>;
#[import(module = "theater:simple/tcp", name = "activate")]
fn tcp_activate(conn: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "set-active")]
fn tcp_set_active(conn: String, mode: String) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "set-write-timeout")]
fn tcp_set_write_timeout(ms: u64) -> Result<(), String>;
#[import(module = "theater:simple/tcp", name = "send")]
fn tcp_send(conn: String, data: Value) -> Result<u64, String>;
#[import(module = "theater:simple/tcp", name = "close")]
fn tcp_close(conn: String) -> Result<(), String>;

/// The most of a request before its body
const MAX_HEAD: usize = 16 * 1024;
/// The longest body. GitHub's go up to 25 MB, for a push of very many commits
const MAX_BODY: usize = 4 * 1024 * 1024;
/// The most requests being read at once: over that, the one that began first is dropped
const MAX_CONNS: usize = 32;
/// How long an answer may take to send. Meanwhile every other connection waits
const SEND_MS: u64 = 5_000;

struct State {
    core: String,
    reconcile: String,
    secret: Vec<u8>,
    /// what's come so far on each connection, the oldest first
    conns: VecDeque<(String, Vec<u8>)>,
}

static STATE: StateCell<State> = StateCell::new();

fn unit(r: Result<(), String>) -> Value {
    if let Err(ref e) = r {
        log(format!("git-webhooks: {}", e));
    }
    let value = r.map(|_| Box::new(Value::Tuple(vec![]))).map_err(|e| Box::new(Value::String(e)));
    Value::Result { ok_type: ValueType::Tuple(vec![]), err_type: ValueType::String, value }
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

// ── requests ────────────────────────────────────────────────────────────────

/// A request, once all of it has come
struct Request<'a> {
    method: &'a str,
    headers: &'a str,
    body: &'a [u8],
}

impl Request<'_> {
    fn header(&self, name: &str) -> &str {
        header(self.headers, name)
    }
}

fn header<'a>(headers: &'a str, name: &str) -> &'a str {
    headers.split("\r\n").filter_map(|l| l.split_once(':')).find(|(n, _)| n.eq_ignore_ascii_case(name)).map_or("", |(_, v)| v.trim())
}

type Answer = (&'static str, String);

fn no(status: &'static str, why: &str) -> Answer {
    (status, why.to_string())
}

/// What's come so far as a request. None: there's more to come
fn request(data: &[u8]) -> Result<Option<Request<'_>>, Answer> {
    let Some(end) = data.windows(4).take(MAX_HEAD).position(|w| w == b"\r\n\r\n") else {
        return if data.len() > MAX_HEAD { Err(no("413 Content Too Large", "too many headers")) } else { Ok(None) };
    };
    let bad = || no("400 Bad Request", "not a request of HTTP/1.1");
    let (line, headers) = core::str::from_utf8(&data[..end]).ok().map(|h| h.split_once("\r\n").unwrap_or((h, ""))).ok_or_else(bad)?;
    let method = match line.split(' ').collect::<Vec<_>>()[..] {
        [method, _, "HTTP/1.1" | "HTTP/1.0"] => method,
        _ => return Err(bad()),
    };
    if method != "POST" {
        return Err(no("405 Method Not Allowed", "this takes GitHub's webhooks, and nothing else"));
    }
    let length: usize = header(headers, "content-length").parse().map_err(|_| no("411 Length Required", "say how long it is"))?;
    if length > MAX_BODY {
        log(format!("git-webhooks: a {} of {} bytes is refused: the next look finds what it said", header(headers, "x-github-event").escape_debug(), length));
        return Err(no("413 Content Too Large", "at most 4 MiB"));
    }
    let body = &data[end + 4..];
    Ok((body.len() >= length).then(|| Request { method, headers, body: &body[..length] }))
}

fn take(r: Request) -> Answer {
    let (core, reconcile, secret) = STATE.with(|st| (st.core.clone(), st.reconcile.clone(), st.secret.clone()));
    if !git_github::signed(&secret, r.body, r.header("x-hub-signature-256")) {
        log(format!("git-webhooks: a {} that isn't signed with the secret is refused", r.method));
        return no("401 Unauthorized", "not signed with the secret");
    }
    let event = r.header("x-github-event");
    let facts = match git_github::webhook(event, r.body, clock()) {
        Ok(facts) => facts,
        Err(e) => {
            log(format!("git-webhooks: {}", e));
            return no("400 Bad Request", "not a webhook of GitHub's, as this knows them");
        }
    };
    if facts.is_empty() {
        return no("200 OK", "nothing that's followed");
    }
    let bodies = Value::List { elem_type: ValueType::String, items: facts.iter().map(|f| Value::String(f.body())).collect() };
    let options = Value::Option { inner_type: ValueType::U64, value: None };
    let seen = match rpc_call(core, "ntwk:git/core.seen".to_string(), Value::Tuple(vec![bodies, Value::U64(0)]), options) {
        Value::Result { value: Ok(seen), .. } => *seen,
        other => {
            log(format!("git-webhooks: a {} isn't written: the next look finds what it said: {:?}", event, other));
            return no("503 Service Unavailable", "it can't be written now");
        }
    };
    if let Some(Value::List { items, .. }) = field(&seen, "doubts") {
        for repo in items {
            let Value::String(repo) = repo else { continue };
            if let Err(e) = send_message(reconcile.clone(), Value::Bytes(format!("soon {}", repo).into_bytes())) {
                log(format!("git-webhooks: something about {} was missed, and the next look finds it: {}", repo, e));
            }
        }
    }
    let wrote = if let Some(Value::U32(n)) = field(&seen, "wrote") { *n } else { 0 };
    ("200 OK", format!("{} events", wrote))
}

fn reply(conn: &str, (status, why): Answer) {
    let text = format!("HTTP/1.1 {}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}\n", status, why.len() + 1, why);
    if let Err(e) = tcp_send(conn.to_string(), Value::Bytes(text.into_bytes())) {
        log(format!("git-webhooks: answering: {}", e));
    }
    let _ = tcp_close(conn.to_string());
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "ntwk:git/webhooks.setup")]
fn setup(core: String, reconcile: String, listen: String) -> Value {
    unit((|| {
        let secret = match read_file("secret".to_string()) {
            Value::Result { value: Ok(v), .. } => v.as_bytes().unwrap_or_default().trim_ascii().to_vec(),
            Value::Result { value: Err(e), .. } => return Err(format!("its secret: {:?}", e)),
            other => return Err(format!("its secret: {:?}", other)),
        };
        if secret.is_empty() {
            return Err("its secret is empty: anyone could sign with that".to_string());
        }
        STATE.set(State { core, reconcile, secret, conns: VecDeque::new() });
        tcp_set_write_timeout(SEND_MS)?;
        tcp_listen(listen.clone()).map_err(|e| format!("listening on {}: {}", listen, e))?;
        log(format!("git-webhooks: serving on {}", listen));
        Ok(())
    })())
}

#[export(name = "theater:simple/tcp-client.handle-connection")]
fn handle_connection(conn: String) -> Value {
    if let Err(e) = tcp_activate(conn.clone()) {
        return unit(Err(e));
    }
    let over = STATE.with_mut(|st| {
        st.conns.push_back((conn.clone(), Vec::new()));
        if st.conns.len() > MAX_CONNS { st.conns.pop_front() } else { None }
    });
    if let Some((oldest, _)) = over {
        let _ = tcp_close(oldest);
    }
    unit(tcp_set_active(conn, "active".to_string()))
}

#[export(name = "theater:simple/tcp-client.handle-connection-transfer")]
fn handle_connection_transfer(conn: String) -> Value {
    let _ = tcp_close(conn);
    unit(Ok(()))
}

#[export(name = "theater:simple/tcp-client.on-data")]
fn on_data(conn: String, data: Value) -> Value {
    // taken out while it's looked at: what comes on a connection that isn't here has been answered
    let Some(mut so_far) = STATE.with_mut(|st| st.conns.iter_mut().find(|(c, _)| *c == conn).map(|(_, d)| core::mem::take(d))) else { return unit(Ok(())) };
    so_far.extend_from_slice(&data.as_bytes().unwrap_or_default());
    let answer = match request(&so_far) {
        Ok(None) => {
            STATE.with_mut(|st| {
                if let Some((_, d)) = st.conns.iter_mut().find(|(c, _)| *c == conn) {
                    *d = so_far;
                }
            });
            return unit(Ok(()));
        }
        Ok(Some(r)) => take(r),
        Err(no) => no,
    };
    STATE.with_mut(|st| st.conns.retain(|(c, _)| *c != conn));
    reply(&conn, answer);
    unit(Ok(()))
}

#[export(name = "theater:simple/tcp-client.on-close")]
fn on_close(conn: String, _reason: String) -> Value {
    STATE.with_mut(|st| st.conns.retain(|(c, _)| *c != conn));
    unit(Ok(()))
}
