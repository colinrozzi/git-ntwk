//! The git core's entry: see core.pact. It holds no state of a git ntwk (git-rules does), only the order things happen in:
//!
//! - a watch notification goes to the rules; if the sync policy changed (a git ntwk arrived) the protocol refreshes; the
//!   new events are pushed.
//! - Theater's calls about connections go to ntwk-peers, which has the protocol answer.
//!
//! The protocol calls into the rules (ntwk:sync/app) while it runs: nothing here holds state across a call into another
//! package.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "core.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/self", name = "self")]
fn self_id() -> String;
#[import(module = "theater:simple/message-server-host", name = "register")]
fn register() -> Result<(), String>;

#[import(module = "ntwk:git/rules", name = "setup")]
fn rules_setup(node: String, watcher: String) -> Result<String, String>;
#[import(module = "ntwk:git/rules", name = "me")]
fn rules_me() -> String;
#[import(module = "ntwk:git/rules", name = "ntwks")]
fn rules_ntwks() -> Value;
#[import(module = "ntwk:git/rules", name = "live")]
fn rules_live(ntwk: String, repo: String) -> Value;
#[import(module = "ntwk:git/rules", name = "about")]
fn rules_about(ntwk: String, repo: String, what: String) -> Value;
#[import(module = "ntwk:git/rules", name = "events")]
fn rules_events(ntwk: String, after: String, most: u32) -> Value;
#[import(module = "ntwk:git/rules", name = "keep")]
fn rules_keep(host: String, repos: Value) -> Value;
#[import(module = "ntwk:git/rules", name = "seen")]
fn rules_seen(facts: Value, asked: u64) -> Value;
#[import(module = "ntwk:git/rules", name = "seen-branches")]
fn rules_seen_branches(repo: String, branches: Value, asked: u64) -> Value;
#[import(module = "ntwk:git/rules", name = "follow")]
fn rules_follow(ntwk: String) -> Result<(), String>;
#[import(module = "ntwk:git/rules", name = "held")]
fn rules_held(id: String) -> bool;
#[import(module = "ntwk:git/rules", name = "noted")]
fn rules_noted(message: Value) -> Value;

#[import(module = "ntwk:peers/connections", name = "setup")]
fn peers_setup(listen: String) -> Result<(), String>;
#[import(module = "ntwk:peers/connections", name = "add-peer")]
fn peers_add(address: String) -> bool;
#[import(module = "ntwk:peers/connections", name = "tick")]
fn peers_tick() -> bool;
#[import(module = "ntwk:peers/connections", name = "peers")]
fn peers_all() -> Value;
#[import(module = "ntwk:peers/connections", name = "accepted")]
fn peers_accepted(conn: String) -> Value;
#[import(module = "ntwk:peers/connections", name = "connected")]
fn peers_connected(conn: String, outcome: Value) -> Value;
#[import(module = "ntwk:peers/connections", name = "received")]
fn peers_received(conn: String, data: Value) -> Value;
#[import(module = "ntwk:peers/connections", name = "closed")]
fn peers_closed(conn: String) -> bool;
#[import(module = "ntwk:peers/connections", name = "stored")]
fn peers_stored(events: Value) -> Value;
#[import(module = "ntwk:peers/connections", name = "refresh")]
fn peers_refresh() -> Value;
#[import(module = "ntwk:peers/connections", name = "send")]
fn peers_send(conn: String, data: Value) -> Value;
#[import(module = "ntwk:peers/connections", name = "drop")]
fn peers_drop(conn: String, why: String) -> Value;

/// Set once it's set up
static READY: StateCell<()> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn items(v: Option<&Value>) -> &[Value] {
    match v {
        Some(Value::List { items, .. }) => items,
        _ => &[],
    }
}

fn text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn texts(v: Option<&Value>) -> Vec<String> {
    items(v).iter().map(|x| text(Some(x))).collect()
}

fn strings(v: Vec<String>) -> Value {
    Value::List { elem_type: ValueType::String, items: v.into_iter().map(Value::String).collect() }
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn unit(r: Result<(), String>) -> Value {
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

fn string(r: Result<String, String>) -> Value {
    answer(r.map(Value::String), ValueType::String)
}

fn listed(r: Result<Value, String>, of: &str) -> Value {
    answer(r, ValueType::List(Box::new(ValueType::Record(of.to_string()))))
}

fn ready() -> Result<(), String> {
    if READY.is_set() {
        Ok(())
    } else {
        Err("git-core: not set up".to_string())
    }
}

fn short(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

/// Whose a peer is, once it has proved it
fn whose(p: &Value) -> Option<String> {
    match field(p, "key") {
        Some(Value::Option { value: Some(k), .. }) => Some(text(Some(k))),
        _ => None,
    }
}

// ── ntwk:git/core ───────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "ntwk:git/core.me")]
fn me() -> Value {
    string(ready().map(|_| rules_me()))
}

#[export(name = "ntwk:git/core.ntwks")]
fn ntwks() -> Value {
    listed(ready().map(|_| rules_ntwks()), "git")
}

#[export(name = "ntwk:git/core.live")]
fn live(ntwk: String, repo: String) -> Value {
    rules_live(ntwk, repo)
}

#[export(name = "ntwk:git/core.about")]
fn about(ntwk: String, repo: String, what: String) -> Value {
    rules_about(ntwk, repo, what)
}

#[export(name = "ntwk:git/core.events")]
fn events(ntwk: String, after: String, most: u32) -> Value {
    rules_events(ntwk, after, most)
}

#[export(name = "ntwk:git/core.follow")]
fn follow(ntwk: String) -> Value {
    unit(ready().and_then(|_| rules_follow(ntwk)).map(|_| {
        peers_refresh();
    }))
}

/// Ask the peers for it, as the protocol asks for any range of ids: one says what it has there if that isn't what it's
/// told is here, with the ids. So each is told that under the event's whole id there's nothing. One that hasn't got it
/// agrees, and says nothing; one that has it says so, for the rules to note. Ask again until it's true
#[export(name = "ntwk:git/core.reached")]
fn reached(ntwk: String, id: String, key: String) -> Value {
    let r = ready().map(|_| {
        if rules_held(id.clone()) {
            return true;
        }
        let ask = format!("range {} {} {} 0", ntwk, id, "0".repeat(64));
        for p in items(Some(&peers_all())) {
            let Some(theirs) = whose(p) else { continue };
            if texts(field(p, "scopes")).contains(&ntwk) && (key.is_empty() || key == theirs) {
                peers_send(text(field(p, "conn")), Value::Bytes(format!("{}\n{}", ask.len(), ask).into_bytes()));
            }
        }
        false
    });
    answer(r.map(Value::Bool), ValueType::Bool)
}

#[export(name = "ntwk:git/core.keep")]
fn keep(host: String, repos: Value) -> Value {
    let kept = rules_keep(host.clone(), repos);
    if let Value::Result { value: Ok(ntwk), .. } = &kept {
        // whole, as `follow` takes it
        log(format!("git-core: writing the git ntwk {} of {}", text(Some(ntwk)), host));
    }
    kept
}

#[export(name = "ntwk:git/core.seen")]
fn seen(facts: Value, asked: u64) -> Value {
    rules_seen(facts, asked)
}

#[export(name = "ntwk:git/core.seen-branches")]
fn seen_branches(repo: String, branches: Value, asked: u64) -> Value {
    rules_seen_branches(repo, branches, asked)
}

// ── ntwk:git/peers ──────────────────────────────────────────────────────────

#[export(name = "ntwk:git/peers.setup")]
fn setup(node: String, listen: String) -> Value {
    string((|| {
        register()?;
        let me = rules_setup(node, self_id())?;
        peers_setup(listen.clone())?;
        READY.set(());
        log(format!("git-core: syncing on {} with the key {}", listen, short(&me)));
        Ok(me)
    })())
}

#[export(name = "ntwk:git/peers.add-peer")]
fn add_peer(address: String) -> Value {
    if ready().is_ok() {
        peers_add(address);
    }
    unit(Ok(()))
}

#[export(name = "ntwk:git/peers.tick")]
fn tick() -> Value {
    if ready().is_ok() {
        peers_tick();
    }
    unit(Ok(()))
}

#[export(name = "ntwk:git/peers.connected")]
fn connected() -> Value {
    let r = ready().map(|_| {
        let one = |p: &Value| Value::Record {
            type_name: "connected".to_string(),
            fields: vec![("key".to_string(), Value::String(whose(p).unwrap_or_default())), ("ntwks".to_string(), strings(texts(field(p, "scopes"))))],
        };
        Value::List { elem_type: ValueType::Record("connected".to_string()), items: items(Some(&peers_all())).iter().map(one).collect() }
    });
    listed(r, "connected")
}

#[export(name = "ntwk:git/peers.status")]
fn status() -> Value {
    string(ready().map(|_| {
        let mut out = format!("key {}\n", rules_me());
        for g in items(Some(&rules_ntwks())) {
            let here = matches!(field(g, "here"), Some(Value::Bool(true)));
            let n = if let Some(Value::U32(n)) = field(g, "events") { *n } else { 0 };
            out.push_str(&format!("git {} {} ({} events, {} repos{})\n", short(&text(field(g, "id"))), text(field(g, "host")), n, items(field(g, "repos")).len(), if here { "" } else { ", not here yet" }));
        }
        for p in items(Some(&peers_all())) {
            let dir = if matches!(field(p, "initiator"), Some(Value::Bool(true))) { "to" } else { "from" };
            let who = whose(p).map_or("connecting".to_string(), |k| short(&k).to_string());
            out.push_str(&format!("peer {} {} syncing {} git ntwks\n", dir, who, items(field(p, "scopes")).len()));
        }
        out
    }))
}

// ── Theater's callbacks ─────────────────────────────────────────────────────

/// An error is for Theater, which then closes the connection
fn done(r: Value) -> Value {
    unit(match r {
        Value::Result { value: Err(e), .. } => Err(text(Some(&e))),
        _ => Ok(()),
    })
}

#[export(name = "theater:simple/tcp-client.handle-connection")]
fn handle_connection(conn: String) -> Value {
    done(peers_accepted(conn))
}

#[export(name = "theater:simple/tcp-client.handle-connection-transfer")]
fn handle_connection_transfer(conn: String) -> Value {
    peers_drop(conn, "handed over, and this actor takes none".to_string());
    unit(Ok(()))
}

#[export(name = "theater:simple/tcp-client.on-connect")]
fn on_connect(conn: String, outcome: Value) -> Value {
    let connected = matches!(outcome, Value::Result { value: Ok(_), .. });
    let r = peers_connected(conn, outcome);
    // with no connection there's none to close
    if connected {
        done(r)
    } else {
        unit(Ok(()))
    }
}

#[export(name = "theater:simple/tcp-client.on-data")]
fn on_data(conn: String, data: Value) -> Value {
    peers_received(conn, data);
    unit(Ok(()))
}

#[export(name = "theater:simple/tcp-client.on-close")]
fn on_close(conn: String, _reason: String) -> Value {
    peers_closed(conn);
    unit(Ok(()))
}

/// The node's watch: the rules place what arrived, then it's synced
#[export(name = "theater:simple/message-server-client.handle-send")]
fn handle_send(message: Value) -> Value {
    if ready().is_err() {
        return unit(Ok(()));
    }
    let noted = rules_noted(message);
    if matches!(field(&noted, "policy"), Some(Value::Bool(true))) {
        peers_refresh();
    }
    if let Some(events) = field(&noted, "events") {
        if !items(Some(events)).is_empty() {
            peers_stored(events.clone());
        }
    }
    unit(Ok(()))
}

#[export(name = "theater:simple/message-server-client.handle-request")]
fn handle_request(_id: String, _message: Value) -> Value {
    answer(Ok(Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None }), ValueType::Option(Box::new(ValueType::List(Box::new(ValueType::U8)))))
}

#[export(name = "theater:simple/message-server-client.handle-channel-open")]
fn handle_channel_open(_id: String, _message: Value) -> Value {
    let refuse = Value::Record {
        type_name: "channel-accept".to_string(),
        fields: vec![
            ("accepted".to_string(), Value::Bool(false)),
            ("message".to_string(), Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None }),
        ],
    };
    answer(Ok(refuse), ValueType::Record("channel-accept".to_string()))
}

#[export(name = "theater:simple/message-server-client.handle-channel-message")]
fn handle_channel_message(_id: String, _message: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "theater:simple/message-server-client.handle-channel-close")]
fn handle_channel_close(_id: String) -> Value {
    unit(Ok(()))
}
