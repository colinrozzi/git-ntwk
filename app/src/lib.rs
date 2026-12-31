//! git-ntwk's root actor: see app.pact.
//!
//! Its children are spawned from manifests with the blanks filled in: the core's and the adapter's live beside it, the
//! node's is ntwk-host's, given through setup. Each asks for a share of what this actor was granted, and Theater refuses a
//! child that asks for more. What each runs is a built-in package of its host's, by the manifest's name.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "app.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/self", name = "panic")]
fn die(reason: String) -> Result<(), String>;

#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;

#[import(module = "theater:simple/runtime", name = "spawn")]
fn rt_spawn(manifest: String, init_state: Value, wasm: Value) -> Value;

#[import(module = "theater:simple/runtime", name = "stop-actor")]
fn rt_stop(id: String) -> Value;

#[import(module = "theater:simple/lifecycle", name = "monitor")]
fn monitor(subject: String) -> Result<(), String>;

const CORE_MANIFEST: &str = include_str!("../../core/manifest.toml");
const RECONCILE_MANIFEST: &str = include_str!("../../reconcile/manifest.toml");
const WEBHOOKS_MANIFEST: &str = include_str!("../../webhooks/manifest.toml");

/// The most times a child is started again before this gives up on it
const MAX_RESTARTS: u32 = 5;
const API: &str = "https://api.github.com";
/// From one look at GitHub to the next, in ms
const EVERY: u64 = 5 * 60_000;

#[derive(Default)]
struct State {
    /// what the node runs with: ntwk's node/manifest.toml
    node_manifest: String,
    /// the folder of its node's store
    store: String,
    sync: String,
    /// the git ntwk to follow, or ""
    follow: String,
    /// what the adapter is given: with no repos, there's none
    repos: Vec<String>,
    webhooks: String,
    files: String,
    every: u64,
    api: String,
    /// the children running
    node: String,
    core: String,
    adapter: Vec<String>,
    /// children this actor stopped itself: their end isn't a failure
    stopping: Vec<String>,
    restarts: u32,
}

static STATE: StateCell<State> = StateCell::new();

// ── small things ────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn unit(r: Result<(), String>) -> Value {
    if let Err(ref e) = r {
        log(format!("git-app: {}", e));
    }
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

/// A variant error arrives over rpc as its debug text: this makes it `case: detail` again
fn readable(m: &str) -> String {
    let m = m.replace('\\', "");
    let Some(at) = m.find("case_name: \"") else { return m };
    let rest = &m[at + 12..];
    let case = &rest[..rest.find('"').unwrap_or(rest.len())];
    match rest.find("String(\"") {
        Some(p) => {
            let d = &rest[p + 8..];
            format!("{}: {}", case, &d[..d.find("\")").unwrap_or(d.len())])
        }
        None => case.to_string(),
    }
}

fn call(actor: &str, f: &str, args: Vec<Value>) -> Result<Value, String> {
    let opts = Value::Option { inner_type: ValueType::U64, value: None };
    match rpc_call(actor.to_string(), f.to_string(), Value::Tuple(args), opts) {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(match *e {
            Value::String(m) => readable(&m),
            other => readable(&format!("{:?}", other)),
        }),
        other => Err(format!("{}: {:?}", f, other)),
    }
}

fn get(f: impl FnOnce(&State) -> String) -> String {
    STATE.with(|st| f(st))
}

/// `90s`, `5m`, `1h`, in ms
fn time(x: &str) -> Option<u64> {
    let (n, unit) = x.split_at_checked(x.len().checked_sub(1)?)?;
    let ms = match unit {
        "s" => 1000,
        "m" => 60_000,
        "h" => 3_600_000,
        _ => return None,
    };
    n.parse::<u64>().ok()?.checked_mul(ms).filter(|ms| *ms > 0)
}

/// The host in a URL, without its port
fn host(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    Some(rest.split('/').next()?.split(':').next()?).filter(|h| !h.is_empty() && !h.contains(['"', '\\']))
}

// ── children ────────────────────────────────────────────────────────────────

/// Spawn a child from its manifest, and watch it
fn spawn(manifest: String) -> Result<String, String> {
    let init_state = Value::Option { inner_type: ValueType::U64, value: None };
    let wasm = Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None };
    let id = match rt_spawn(format!("inline:{}", manifest), init_state, wasm) {
        Value::Result { value: Ok(v), .. } => match *v {
            Value::String(id) => id,
            other => return Err(format!("spawn: {:?}", other)),
        },
        Value::Result { value: Err(e), .. } => return Err(format!("spawn: {}", readable(&format!("{:?}", e)))),
        other => return Err(format!("spawn: {:?}", other)),
    };
    monitor(id.clone())?;
    Ok(id)
}

fn start_node() -> Result<(), String> {
    let (manifest, store) = STATE.with(|st| (st.node_manifest.clone(), st.store.clone()));
    let id = spawn(manifest.replace("{store}", &store))?;
    STATE.with_mut(|st| st.node = id);
    Ok(())
}

fn start_core() -> Result<(), String> {
    let (node, sync, follow, writes) = STATE.with(|st| (st.node.clone(), st.sync.clone(), st.follow.clone(), !st.repos.is_empty()));
    // its node's has a name only once the node has made it
    let keys = format!("\"ntwk-me\", \"ntwk-node-*\"{}", if writes { ", \"ntwk-git\"" } else { "" });
    let id = spawn(CORE_MANIFEST.replace("{listen}", &sync).replace("{keys}", &keys))?;
    STATE.with_mut(|st| st.core = id.clone());
    call(&id, "ntwk:git/peers.setup", vec![s(&node), s(&sync)])?;
    if !follow.is_empty() {
        call(&id, "ntwk:git/core.follow", vec![s(&follow)])?;
    }
    Ok(())
}

/// What sees what happens on GitHub, if there are repos to tell of
fn start_adapter() -> Result<(), String> {
    let (core, repos, webhooks, files, every, api) = STATE.with(|st| (st.core.clone(), st.repos.clone(), st.webhooks.clone(), st.files.clone(), st.every, st.api.clone()));
    if repos.is_empty() {
        return Ok(());
    }
    let at = host(&api).ok_or_else(|| format!("GitHub's API is at a URL, not {:?}", api))?;
    let repos = Value::List { elem_type: ValueType::String, items: repos.into_iter().map(Value::String).collect() };
    let ntwk = call(&core, "ntwk:git/core.keep", vec![s(at.strip_prefix("api.").unwrap_or(at)), repos.clone()])?;
    let started = |manifest: String| {
        let id = spawn(manifest)?;
        STATE.with_mut(|st| st.adapter.push(id.clone()));
        Ok::<_, String>(id)
    };
    let reconcile = started(RECONCILE_MANIFEST.replace("{host}", at).replace("{files}", &format!("{}/reconcile", files)))?;
    call(&reconcile, "ntwk:git/reconcile.setup", vec![s(&core), ntwk, s(&api), repos, Value::U64(every)])?;
    if !webhooks.is_empty() {
        let id = started(WEBHOOKS_MANIFEST.replace("{listen}", &webhooks).replace("{files}", &format!("{}/webhooks", files)))?;
        call(&id, "ntwk:git/webhooks.setup", vec![s(&core), s(&reconcile), s(&webhooks)])?;
    }
    Ok(())
}

/// Stop a child this actor is about to replace
fn stop(id: &str) {
    if id.is_empty() {
        return;
    }
    STATE.with_mut(|st| st.stopping.push(id.to_string()));
    let _ = rt_stop(id.to_string());
}

/// A child ended: start it again, and what depends on it
fn restart(ended: &str) -> Result<(), String> {
    let (n, node, core) = STATE.with_mut(|st| {
        st.restarts += 1;
        (st.restarts, st.node == ended, st.core == ended)
    });
    let name = if node { "node" } else if core { "core" } else { "adapter" };
    if n > MAX_RESTARTS {
        return Err(format!("the {} ended, and there have been {} restarts: not again", name, MAX_RESTARTS));
    }
    log(format!("git-app: the {} ended; starting it again", name));
    for id in STATE.with_mut(|st| core::mem::take(&mut st.adapter)) {
        if id != ended {
            stop(&id);
        }
    }
    if node {
        stop(&get(|st| st.core.clone()));
        start_node()?;
    }
    if node || core {
        STATE.with_mut(|st| st.core.clear());
        start_core()?;
    }
    start_adapter()
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "ntwk:git/app.setup")]
#[allow(clippy::too_many_arguments)]
fn setup(node: String, sync: String, node_manifest: String, follow: String, repos: String, webhooks: String, files: String, every: String, api: String) -> Value {
    let r = (|| {
        let every = if every.is_empty() { EVERY } else { time(&every).ok_or_else(|| format!("how long from one look to the next is a number of s, m or h, as in 5m, not {}", every))? };
        // GitHub takes either case, and each repo is told of once
        let repos: BTreeSet<String> = repos.split_whitespace().map(|r| r.to_ascii_lowercase()).collect();
        let api = if api.is_empty() { API } else { api.trim_end_matches('/') }.to_string();
        STATE.set(State { node_manifest, store: node, sync, follow, repos: repos.into_iter().collect(), webhooks, files, every, api, ..State::default() });
        start_node()?;
        start_core()?;
        start_adapter()?;
        Ok(Value::String(get(|st| st.core.clone())))
    })();
    answer(r, ValueType::String)
}

#[export(name = "ntwk:git/app.core")]
fn core() -> Value {
    let r = if STATE.is_set() { Ok(get(|st| st.core.clone())).and_then(|c| if c.is_empty() { Err("no core running".to_string()) } else { Ok(Value::String(c)) }) } else { Err("not set up".to_string()) };
    answer(r, ValueType::String)
}

fn to_core(f: &str, args: Vec<Value>) -> Result<Value, String> {
    if !STATE.is_set() {
        return Err("not set up".to_string());
    }
    call(&get(|st| st.core.clone()), &format!("ntwk:git/peers.{}", f), args)
}

#[export(name = "ntwk:git/peers.add-peer")]
fn add_peer(address: String) -> Value {
    unit(to_core("add-peer", vec![s(&address)]).map(|_| ()))
}

#[export(name = "ntwk:git/peers.tick")]
fn tick() -> Value {
    unit(to_core("tick", vec![]).map(|_| ()))
}

#[export(name = "ntwk:git/peers.connected")]
fn connected() -> Value {
    let r = to_core("connected", vec![]);
    answer(r, ValueType::List(Box::new(ValueType::Record("connected".to_string()))))
}

#[export(name = "ntwk:git/peers.status")]
fn status() -> Value {
    let r = to_core("status", vec![]);
    answer(r, ValueType::String)
}

#[export(name = "theater:simple/lifecycle-handlers.handle-actor-event")]
fn handle_actor_event(subject: String, event_type: String, _data: Value) -> Value {
    if !STATE.is_set() {
        return unit(Ok(()));
    }
    let failed = STATE.with_mut(|st| match st.stopping.iter().position(|x| *x == subject) {
        Some(i) => {
            st.stopping.remove(i);
            false
        }
        None => st.node == subject || st.core == subject || st.adapter.contains(&subject),
    });
    if !failed {
        return unit(Ok(()));
    }
    log(format!("git-app: {}: {}", &subject[..8.min(subject.len())], event_type));
    let r = restart(&subject);
    if let Err(e) = &r {
        // an app without one of its actors isn't up, so it shouldn't look like it
        let _ = die(e.clone());
    }
    unit(r)
}
