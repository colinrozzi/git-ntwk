//! A git ntwk's rules, as a packr package: see rules.pact for the events, and which of them count.
//!
//! It keeps what's so by every git ntwk this node holds. ntwk-causal hands it each event once its parents have been.
//! It learns of events from the node's watch (the git core passes each notification to `noted`); and of the ones it
//! writes itself at once, so that what's seen next is compared with them, and follows them. What it accepts it has
//! ntwk-accepting write, as a ntwk of this node's own.
//!
//! Ids and keys are bare hex in here, as in all this exports. They're named with their algorithm in bodies, and by the
//! node.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use git_facts::{is_repo, Fact, Known, News};
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "rules.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/keys", name = "sign")]
fn key_sign(name: String, data: Value) -> Result<String, String>;
#[import(module = "theater:simple/random", name = "random-u64")]
fn random_u64() -> u64;
#[import(module = "theater:simple/timer", name = "now")]
fn clock() -> u64;

#[import(module = "ntwk:client/node", name = "use")]
fn node_use(node: String) -> Result<(), String>;
#[import(module = "ntwk:client/node", name = "key")]
fn node_key(name: String) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "publish")]
fn node_publish(key: String, sm: Value, parents: Vec<String>, body: Value) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "admit")]
fn node_admit(file: Value) -> Result<String, String>;
#[import(module = "ntwk:client/node", name = "files")]
fn node_files(ids: Vec<String>) -> Value;
#[import(module = "ntwk:client/node", name = "events")]
fn node_events(ids: Vec<String>) -> Value;
#[import(module = "ntwk:client/node", name = "watch")]
fn node_watch(watcher: String, sms: Value, since: Value) -> Result<String, String>;
#[import(module = "ntwk:client/identity", name = "vouch")]
fn node_vouch(person: String) -> Value;
#[import(module = "ntwk:client/store", name = "list")]
fn node_list(ntwk: String, after: u64) -> Value;
#[import(module = "ntwk:accepting/output", name = "accept")]
fn write_accepts(input: String, rules: String, events: Value) -> Result<String, String>;
#[import(module = "ntwk:accepting/output", name = "id")]
fn output(input: String, rules: String) -> Result<String, String>;
#[import(module = "ntwk:client/events", name = "read")]
fn read_event(text: Value) -> Value;
#[import(module = "ntwk:client/events", name = "notification")]
fn notification(message: Value) -> Value;
#[import(module = "ntwk:causal/delivery", name = "take")]
fn causal_take(ntwk: String, events: Value) -> Value;

/// The key my nodes know each other by
const KEY: &str = "ntwk-me";
/// The key what an adapter saw is written with. It's no person's word
const WRITER: &str = "ntwk-git";
/// These rules, as their output names them. **What counts changed? Then so must this number:** the output of
/// the old rules stays what it was, and the new ones write another
const RULES: &str = "git 1";
/// The most events that are answered at once
const AT_ONCE: usize = 256;
/// What ids, and keys, are named with, outside of here
const ID: &str = "sha256:";
const ED25519: &str = "ed25519:";

// ── state ───────────────────────────────────────────────────────────────────

/// What an event says, if it's one of these
enum Says {
    /// the genesis: which git host it's about
    Git(String),
    Fact(Fact),
    Nothing,
}

/// An event as it came, until its parents have been
struct Ev {
    id: String,
    /// the ntwk it's in
    ntwk: String,
    author: String,
    says: Says,
    parents: Vec<String>,
}

/// Where an event is in the order: by depth, then id
type Place = (u32, String);

/// A git ntwk, and what these rules accept of it
struct Git {
    id: String,
    /// every event of it this node holds, judged or not: what syncs
    ids: BTreeSet<String>,
    waiting: BTreeMap<String, Ev>,
    /// the accepted events, in the order they came to count here, and each one's place in that
    accepted: Vec<String>,
    nth: BTreeMap<String, usize>,
    /// of an event that doesn't count, the accepted ones it follows
    rejected: BTreeMap<String, BTreeSet<String>>,
    /// the accepted events nothing accepted follows
    heads: BTreeSet<String>,
    /// from its genesis, once here: its author, and the git host
    is: Option<(String, String)>,
    known: Known<Place>,
    /// followed, or another node of mine has it: wanted before it's here
    wanted: bool,
}

impl Git {
    fn new(id: &str) -> Self {
        Git {
            id: id.to_string(),
            ids: BTreeSet::new(),
            waiting: BTreeMap::new(),
            accepted: Vec::new(),
            nth: BTreeMap::new(),
            rejected: BTreeMap::new(),
            heads: BTreeSet::new(),
            is: None,
            known: Known::default(),
            wanted: false,
        }
    }

    fn here(&self) -> bool {
        self.is.is_some()
    }

    /// Take an event whose parents have all been: ntwk-causal's order. Answers what it follows, if it counts
    fn deliver(&mut self, depth: u32, id: &str) -> Option<Vec<String>> {
        let e = self.waiting.remove(id)?;
        let mut follows = BTreeSet::new();
        for p in &e.parents {
            match self.rejected.get(p) {
                Some(those) => follows.extend(those.iter().cloned()),
                None if self.nth.contains_key(p) => {
                    follows.insert(p.clone());
                }
                None => {}
            }
        }
        // the node has checked its signature, so it has an author: but nothing below is to rest on that
        let counts = is_hex(&e.author)
            && match (&self.is, &e.says) {
                (None, Says::Git(_)) => e.id == self.id,
                (Some((writer, _)), Says::Fact(_)) => *writer == e.author,
                _ => false,
            };
        if !counts {
            self.rejected.insert(e.id, follows);
            return None;
        }
        follows.iter().for_each(|f| {
            self.heads.remove(f);
        });
        self.heads.insert(e.id.clone());
        self.nth.insert(e.id.clone(), self.accepted.len());
        self.accepted.push(e.id.clone());
        match e.says {
            Says::Git(host) => self.is = Some((e.author, host)),
            Says::Fact(f) => self.known.learn((depth, e.id), f),
            Says::Nothing => {}
        }
        Some(follows.into_iter().collect())
    }
}

struct State {
    /// my key: my nodes know each other by it, whoever signs
    me: String,
    /// by id. One whose genesis isn't here yet too: its events may be stored before it, and wait
    ntwks: BTreeMap<String, Git>,
    /// the one this node writes, or ""
    mine: String,
    /// this node has its key, to sign what counts with
    produces: bool,
    /// each ntwk the node told of, and the one these rules write of it: what they'd accept, if it's a git ntwk
    outputs: BTreeMap<String, String>,
    /// events asked about, and whether a peer has shown it holds them
    asked: BTreeMap<String, bool>,
}

static STATE: StateCell<State> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn strings(v: &[String]) -> Value {
    Value::List { elem_type: ValueType::String, items: v.iter().map(|x| s(x)).collect() }
}

fn rec(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Record { type_name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() }
}

fn list(t: &str, items: Vec<Value>) -> Value {
    Value::List { elem_type: ValueType::Record(t.to_string()), items }
}

fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    match v {
        Value::Record { fields, .. } => fields.iter().find(|(n, _)| n == name).map(|(_, v)| v),
        _ => None,
    }
}

fn items(v: &Value) -> &[Value] {
    match v {
        Value::List { items, .. } => items,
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
    v.map(|l| items(l).iter().map(|x| text(Some(x))).collect()).unwrap_or_default()
}

fn as_bytes(v: Option<&Value>) -> Vec<u8> {
    v.and_then(Value::as_bytes).unwrap_or_default().into_owned()
}

/// The ok of a result value
fn ok(v: Value) -> Result<Value, String> {
    match v {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        Value::Result { value: Err(e), .. } => Err(text(Some(&e))),
        other => Err(format!("{:?}", other)),
    }
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    match r {
        Ok(v) => Value::Result { ok_type, err_type: ValueType::String, value: Ok(Box::new(v)) },
        Err(e) => Value::Result { ok_type, err_type: ValueType::String, value: Err(Box::new(Value::String(e))) },
    }
}

fn string(r: Result<String, String>) -> Value {
    answer(r.map(Value::String), ValueType::String)
}

fn is_hex(x: &str) -> bool {
    x.len() == 64 && x.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// An id or a key without its algorithm's name, or "" if it isn't one of that
fn bare<'a>(algorithm: &str, x: &'a str) -> &'a str {
    x.strip_prefix(algorithm).filter(|h| is_hex(h)).unwrap_or("")
}

/// Ids as the node has them
fn named(ids: impl IntoIterator<Item = String>) -> Vec<String> {
    ids.into_iter().map(|id| format!("{}{}", ID, id)).collect()
}

fn unhex(h: &str) -> Option<Vec<u8>> {
    if !h.len().is_multiple_of(2) {
        return None;
    }
    let n = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    h.as_bytes().chunks(2).map(|p| Some(n(p[0])? << 4 | n(p[1])?)).collect()
}

fn set_up() -> Result<(), String> {
    if STATE.is_set() {
        Ok(())
    } else {
        Err("git rules: not set up".to_string())
    }
}

// ── events ──────────────────────────────────────────────────────────────────

/// An event as ntwk-client read it, as these rules see it
fn read(e: &Value) -> Ev {
    let body = as_bytes(field(e, "body"));
    let body = core::str::from_utf8(&body).unwrap_or("");
    let says = match body.strip_prefix("kind git\n") {
        Some(rest) => rest.lines().find_map(|l| l.strip_prefix("host ")).filter(|h| !h.is_empty()).map(|h| Says::Git(h.to_string())),
        None => Fact::read(body).map(Says::Fact),
    };
    Ev {
        id: bare(ID, &text(field(e, "id"))).to_string(),
        ntwk: bare(ID, &text(field(e, "sm"))).to_string(),
        author: bare(ED25519, &text(field(e, "author"))).to_string(),
        says: says.unwrap_or(Says::Nothing),
        parents: texts(field(e, "parents")).iter().map(|p| bare(ID, p).to_string()).collect(),
    }
}

/// An event as ntwk-causal takes it: it waits for every parent, as all of a git ntwk's are in it
fn given(e: &Ev) -> Value {
    let all = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
    rec("given", vec![("id", s(&e.id)), ("ntwk", s(&e.ntwk)), ("parents", strings(&e.parents)), ("waits-for", all)])
}

/// Take events of a ntwk in, once each however often they come, and write what counts. Answers whether that made the
/// ntwk one that's here
fn take(ntwk: &str, evs: Vec<Ev>) -> bool {
    let new = causal_take(ntwk.to_string(), list("given", evs.iter().map(given).collect()));
    let (accepts, arrived, produces) = STATE.with_mut(|st| {
        let g = st.ntwks.entry(ntwk.to_string()).or_insert_with(|| Git::new(ntwk));
        let before = g.here();
        for ev in evs {
            if g.ids.insert(ev.id.clone()) {
                g.waiting.insert(ev.id.clone(), ev);
            }
        }
        let mut accepts = Vec::new();
        for place in items(&new) {
            let id = text(field(place, "id"));
            let depth = if let Some(Value::U32(d)) = field(place, "depth") { *d } else { 0 };
            if let Some(follows) = g.deliver(depth, &id) {
                accepts.push(rec("accepted", vec![("event", s(&format!("{}{}", ID, id))), ("follows", strings(&named(follows)))]));
            }
        }
        (accepts, before != g.here(), st.produces)
    });
    if !accepts.is_empty() && produces {
        // what the node couldn't take goes with the next ones, or at the next start
        if let Err(e) = write_accepts(format!("{}{}", ID, ntwk), RULES.to_string(), list("accepted", accepts)) {
            log(format!("git-rules: writing what counts of {}: {}", &ntwk[..12], e));
        }
    }
    arrived
}

/// Read events from the node, and take them
fn take_ids(ntwk: &str, ids: Vec<String>) -> Result<(), String> {
    let got = ok(node_events(named(ids)))?;
    take(ntwk, items(&got).iter().map(read).collect());
    Ok(())
}

/// Write an event of a git ntwk, or, with none, the genesis of one, and take it: what's seen next may be about the same
fn write(ntwk: Option<&str>, body: String) -> Result<String, String> {
    let parents = match ntwk {
        Some(n) => of(n, |g| Ok(g.heads.iter().cloned().collect()))?,
        None => Vec::new(),
    };
    let sm = Value::Option { inner_type: ValueType::String, value: ntwk.map(|n| Box::new(Value::String(format!("{}{}", ID, n)))) };
    let id = node_publish(WRITER.to_string(), sm, named(parents), Value::Bytes(body.into_bytes()))?;
    let id = bare(ID, &id).to_string();
    take_ids(ntwk.unwrap_or(&id), vec![id.clone()])?;
    Ok(id)
}

/// Take in all the node holds of a ntwk, not waiting for its watch to tell of it
fn catch_up(ntwk: &str) -> Result<(), String> {
    let mut after = 0;
    loop {
        let page = ok(node_list(format!("{}{}", ID, ntwk), after))?;
        let ids: Vec<String> = texts(field(&page, "ids")).iter().map(|i| bare(ID, i).to_string()).collect();
        take_ids(ntwk, ids)?;
        match (field(&page, "more"), field(&page, "last")) {
            (Some(Value::Bool(true)), Some(Value::U64(last))) if *last > after => after = *last,
            _ => return Ok(()),
        }
    }
}

/// Of a git ntwk that's here. "" is the one there is
fn of<R>(ntwk: &str, f: impl FnOnce(&Git) -> Result<R, String>) -> Result<R, String> {
    set_up()?;
    STATE.with(|st| {
        let all: Vec<&Git> = st.ntwks.values().filter(|g| g.here() && (ntwk.is_empty() || g.id == ntwk)).collect();
        match all.as_slice() {
            [g] => f(g),
            [] if ntwk.is_empty() => Err("no git ntwk is here".to_string()),
            [] => Err("no such git ntwk, or it hasn't arrived yet".to_string()),
            _ => Err(format!("there's more than one git ntwk: say which, of {}", all.iter().map(|g| g.id.as_str()).collect::<Vec<_>>().join(", "))),
        }
    })
}

/// Of a repo that's followed
fn of_repo(ntwk: &str, repo: &str, f: impl FnOnce(&Git) -> Vec<(Place, Fact)>) -> Value {
    let said = of(ntwk, |g| match g.known.since(repo) {
        Some(_) => Ok(f(g)),
        None => Err(format!("{} isn't followed here", repo)),
    });
    let one = |((_, id), fact): (Place, Fact)| rec("said", vec![("id", s(&id)), ("body", s(&fact.body()))]);
    listed(said.map(|all| all.into_iter().map(one).collect()), "said")
}

fn listed(r: Result<Vec<Value>, String>, of: &str) -> Value {
    answer(r.map(|all| list(of, all)), ValueType::List(Box::new(ValueType::Record(of.to_string()))))
}

/// The git ntwk this node writes
fn mine() -> Result<String, String> {
    set_up()?;
    Some(STATE.with(|st| st.mine.clone())).filter(|m| !m.is_empty()).ok_or_else(|| "this node writes no git ntwk".to_string())
}

/// Write what's news of what was seen. Answers how much, and the repos to ask the host about again
fn tell(ntwk: &str, facts: Vec<Fact>, asked: u64) -> Result<(u32, BTreeSet<String>), String> {
    let (mut wrote, mut doubts) = (0, BTreeSet::new());
    for f in facts {
        let repo = f.repo().to_string();
        match of(ntwk, |g| Ok(g.known.news(f, Some(asked).filter(|a| *a > 0))))? {
            News::Is(f) => {
                write(Some(ntwk), f.body())?;
                wrote += 1;
            }
            News::Doubt => {
                doubts.insert(repo);
            }
            News::Not => {}
        }
    }
    Ok((wrote, doubts))
}

fn seen_answer(r: Result<(u32, BTreeSet<String>), String>) -> Value {
    answer(r.map(|(wrote, doubts)| rec("seen", vec![("wrote", Value::U32(wrote)), ("doubts", strings(&doubts.into_iter().collect::<Vec<_>>()))])), ValueType::Record("seen".to_string()))
}

// ── ntwk:git/rules ──────────────────────────────────────────────────────────

#[export(name = "ntwk:git/rules.setup")]
fn setup(node: String, watcher: String) -> Value {
    string((|| {
        node_use(node)?;
        let me = bare(ED25519, &node_key(KEY.to_string())?).to_string();
        // This node is mine: so what it writes of its own is my node's word. One whose key isn't here is still a
        // store of events, for me to read; what counts is written once the key is back
        let produces = match ok(node_vouch(KEY.to_string())) {
            Ok(_) => true,
            Err(e) => {
                log(format!("git-rules: not writing what counts: {}", e));
                false
            }
        };
        STATE.set(State { me: me.clone(), ntwks: BTreeMap::new(), mine: String::new(), produces, outputs: BTreeMap::new(), asked: BTreeMap::new() });
        // every event from the first, and the ones still to come
        let every = Value::Option { inner_type: ValueType::List(Box::new(ValueType::String)), value: None };
        let since = Value::Option { inner_type: ValueType::U64, value: Some(Box::new(Value::U64(0))) };
        node_watch(watcher, every, since)?;
        Ok(me)
    })())
}

fn my_key() -> String {
    if STATE.is_set() {
        STATE.with(|st| st.me.clone())
    } else {
        String::new()
    }
}

#[export(name = "ntwk:git/rules.me")]
fn me() -> String {
    my_key()
}

#[export(name = "ntwk:git/rules.ntwks")]
fn ntwks() -> Value {
    let one = |g: &Git| {
        let (author, host) = g.is.clone().unwrap_or_default();
        let repos: Vec<String> = g.known.repos().iter().map(|r| r.to_string()).collect();
        rec(
            "git",
            vec![
                ("id", s(&g.id)),
                ("author", s(&author)),
                ("host", s(&host)),
                ("repos", strings(&repos)),
                ("events", Value::U32(g.accepted.len() as u32)),
                ("last", s(g.accepted.last().map_or("", |l| l.as_str()))),
                ("here", Value::Bool(g.here())),
            ],
        )
    };
    list("git", if STATE.is_set() { STATE.with(|st| st.ntwks.values().filter(|g| g.here() || g.wanted).map(one).collect()) } else { Vec::new() })
}

#[export(name = "ntwk:git/rules.live")]
fn live(ntwk: String, repo: String) -> Value {
    of_repo(&ntwk, &repo, |g| g.known.live(&repo))
}

#[export(name = "ntwk:git/rules.about")]
fn about(ntwk: String, repo: String, what: String) -> Value {
    of_repo(&ntwk, &repo, |g| g.known.about(&repo, &what))
}

#[export(name = "ntwk:git/rules.events")]
fn events(ntwk: String, after: String, most: u32) -> Value {
    let ids = of(&ntwk, |g| {
        let from = match g.nth.get(&after) {
            Some(n) => n + 1,
            None if after.is_empty() => 0,
            None => return Err(format!("no event {} counts here", after)),
        };
        Ok(g.accepted[from..].iter().take(AT_ONCE.min(most as usize)).cloned().collect::<Vec<_>>())
    });
    let said = ids.and_then(|ids| {
        // the node answers in its own order
        let got = if ids.is_empty() { list("event", Vec::new()) } else { ok(node_events(named(ids.clone())))? };
        let bodies: BTreeMap<String, String> = items(&got).iter().map(|e| (bare(ID, &text(field(e, "id"))).to_string(), String::from_utf8_lossy(&as_bytes(field(e, "body"))).into_owned())).collect();
        let one = |id: &String| Ok(rec("said", vec![("id", s(id)), ("body", s(bodies.get(id).ok_or_else(|| format!("the node hasn't got {}", id))?))]));
        ids.iter().map(one).collect()
    });
    listed(said, "said")
}

#[export(name = "ntwk:git/rules.keep")]
fn keep(host: String, repos: Vec<String>) -> Value {
    string((|| {
        set_up()?;
        if let Some(bad) = repos.iter().find(|r| !is_repo(r)) {
            return Err(format!("a repo is owner/name, in lower case, not {}", bad));
        }
        if host.is_empty() || host.contains(char::is_whitespace) {
            return Err(format!("a git host is a name, as github.com, not {:?}", host));
        }
        // The same each time: the node has it already, if this isn't the first. What else the node holds of it has to be
        // here before anything is compared with it
        let ntwk = write(None, format!("kind git\nhost {}\n", host))?;
        catch_up(&ntwk)?;
        STATE.with_mut(|st| st.mine = ntwk.clone());
        let time = clock();
        let left: Vec<String> = of(&ntwk, |g| Ok(g.known.repos().iter().filter(|r| !repos.iter().any(|x| x == *r)).map(|r| r.to_string()).collect()))?;
        let all = left.into_iter().map(|repo| Fact::Repo { repo, followed: false, time }).chain(repos.into_iter().map(|repo| Fact::Repo { repo, followed: true, time }));
        tell(&ntwk, all.collect(), 0)?;
        Ok(ntwk)
    })())
}

#[export(name = "ntwk:git/rules.seen")]
fn seen(facts: Vec<String>, asked: u64) -> Value {
    seen_answer(mine().and_then(|ntwk| {
        let read = |body: &String| Fact::read(body).filter(|f| !matches!(f, Fact::Repo { .. })).ok_or_else(|| format!("that's nothing an adapter sees: {:?}", body));
        tell(&ntwk, facts.iter().map(read).collect::<Result<_, _>>()?, asked)
    }))
}

#[export(name = "ntwk:git/rules.seen-branches")]
fn seen_branches(repo: String, branches: Vec<String>, asked: u64) -> Value {
    seen_answer(mine().and_then(|ntwk| {
        let read = |x: &String| x.split_once(' ').map(|(name, commit)| (name.to_string(), commit.to_string())).ok_or_else(|| format!("a branch is \"<name> <commit>\", not {:?}", x));
        let all = branches.iter().map(read).collect::<Result<Vec<_>, _>>()?;
        let facts = of(&ntwk, |g| Ok(g.known.branches(&repo, &all, clock())))?;
        tell(&ntwk, facts, asked)
    }))
}

#[export(name = "ntwk:git/rules.follow")]
fn follow(ntwk: String) -> Value {
    let r = set_up().and_then(|_| {
        if !is_hex(&ntwk) {
            return Err(format!("a git ntwk's id is 64 hex, not {}", ntwk));
        }
        want(&ntwk);
        Ok(Value::Tuple(vec![]))
    });
    answer(r, ValueType::Tuple(vec![]))
}

fn want(ntwk: &str) {
    STATE.with_mut(|st| st.ntwks.entry(ntwk.to_string()).or_insert_with(|| Git::new(ntwk)).wanted = true);
}

#[export(name = "ntwk:git/rules.held")]
fn held(id: String) -> bool {
    STATE.is_set() && STATE.with_mut(|st| *st.asked.entry(id).or_insert(false))
}

/// Of the events the node told of, the ids of the ones to read: not the accepts these rules wrote, of which there may be
/// as many. The node tells of what an output is of first, as it was there first
fn to_read(stored: &[Value]) -> Vec<String> {
    let id = |e: &Value| text(field(e, "id"));
    if !STATE.with(|st| st.produces) {
        return stored.iter().map(id).collect();
    }
    let mut ids = Vec::new();
    for e in stored {
        let ntwk = text(field(e, "sm"));
        let (known, own) = STATE.with(|st| (st.outputs.contains_key(&ntwk), st.outputs.values().any(|o| *o == ntwk)));
        if own {
            continue;
        }
        if !known {
            match output(ntwk.clone(), RULES.to_string()) {
                Ok(o) => {
                    STATE.with_mut(|st| st.outputs.insert(ntwk, o));
                }
                Err(e) => log(format!("git-rules: {}", e)),
            }
        }
        ids.push(id(e));
    }
    ids
}

#[export(name = "ntwk:git/rules.noted")]
fn noted(msg: Value) -> Value {
    let answer = |events: Vec<Value>, policy: bool| rec("noted", vec![("events", list("stored-event", events)), ("policy", Value::Bool(policy))]);
    let none = || answer(Vec::new(), false);
    if !STATE.is_set() {
        return none();
    }
    let Value::Option { value: Some(n), .. } = notification(msg) else { return none() };
    let ids = to_read(items(field(&n, "stored").unwrap_or(&Value::Bool(false))));
    if ids.is_empty() {
        return none();
    }
    let got = match ok(node_events(ids)) {
        Ok(got) => got,
        Err(e) => {
            log(format!("git-rules: reading what the node stored: {}", e));
            return none();
        }
    };
    let (mut stored, mut policy) = (Vec::new(), false);
    let mut of: BTreeMap<String, Vec<Ev>> = BTreeMap::new();
    for ev in items(&got).iter().map(read) {
        // a genesis this wrote itself was here before now, and is news to the protocol
        policy |= ev.id == ev.ntwk && matches!(ev.says, Says::Git(_));
        stored.push(rec("stored-event", vec![("id", s(&ev.id)), ("scopes", strings(core::slice::from_ref(&ev.ntwk)))]));
        of.entry(ev.ntwk.clone()).or_default().push(ev);
    }
    for (ntwk, evs) in of {
        policy |= take(&ntwk, evs);
    }
    answer(stored, policy)
}

// ── ntwk:sync/app: a git ntwk syncs with whoever has it ───────────────────

#[export(name = "ntwk:sync/app.key")]
fn app_key() -> String {
    my_key()
}

#[export(name = "ntwk:sync/app.sign")]
fn app_sign(data: Value) -> Result<Vec<u8>, String> {
    let sig = key_sign(KEY.to_string(), data)?;
    unhex(&sig).filter(|b| b.len() == 64).ok_or_else(|| "sign: not 64 bytes".to_string())
}

#[export(name = "ntwk:sync/app.nonce")]
fn app_nonce() -> String {
    format!("{:016x}{:016x}", random_u64(), random_u64())
}

#[export(name = "ntwk:sync/app.knows")]
fn app_knows(_key: String) -> bool {
    STATE.is_set()
}

#[export(name = "ntwk:sync/app.offer")]
fn app_offer(_key: String) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with(|st| st.ntwks.values().filter(|c| c.here() || c.wanted).map(|c| c.id.clone()).collect())
}

#[export(name = "ntwk:sync/app.take-up")]
fn app_take_up(key: String, scope: String) -> bool {
    // another node of mine has a git ntwk: so do I
    let mine = is_hex(&scope) && !key.is_empty() && key == my_key();
    if mine {
        want(&scope);
    }
    mine
}

fn under<'a>(ids: &'a BTreeSet<String>, prefix: &str) -> Vec<&'a String> {
    ids.range(prefix.to_string()..).take_while(|i| i.starts_with(prefix)).collect()
}

#[export(name = "ntwk:sync/app.ids")]
fn app_ids(scope: String, prefix: String) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with_mut(|st| {
        // listing one event by its whole id: what a peer that holds it said so for (see held)
        if let Some(held) = st.asked.get_mut(&prefix) {
            *held = true;
        }
    });
    STATE.with(|st| st.ntwks.get(&scope).map(|c| under(&c.ids, &prefix).into_iter().cloned().collect()).unwrap_or_default())
}

/// The sum mod 2^256 of ids, as 64 hex
fn sum(ids: &[&String]) -> String {
    let mut acc = [0u64; 4];
    for id in ids {
        let mut carry = 0u128;
        for limb in (0..4).rev() {
            let part = id.get(limb * 16..limb * 16 + 16).and_then(|p| u64::from_str_radix(p, 16).ok()).unwrap_or(0);
            let t = acc[limb] as u128 + part as u128 + carry;
            acc[limb] = t as u64;
            carry = t >> 64;
        }
    }
    acc.iter().map(|l| format!("{:016x}", l)).collect()
}

#[export(name = "ntwk:sync/app.fingerprints")]
fn app_fingerprints(scope: String, prefixes: Vec<String>) -> Value {
    let empty = BTreeSet::new();
    let items = if !STATE.is_set() {
        Vec::new()
    } else {
        STATE.with(|st| {
            let ids = st.ntwks.get(&scope).map(|c| &c.ids).unwrap_or(&empty);
            prefixes
                .iter()
                .map(|p| {
                    let these = under(ids, p);
                    rec("fingerprint", vec![("sum", s(&sum(&these))), ("count", Value::U64(these.len() as u64))])
                })
                .collect()
        })
    };
    list("fingerprint", items)
}

#[export(name = "ntwk:sync/app.in-scopes")]
fn app_in_scopes(scopes: Vec<String>, ids: Vec<String>) -> Vec<String> {
    if !STATE.is_set() {
        return Vec::new();
    }
    STATE.with(|st| ids.into_iter().filter(|i| scopes.iter().any(|sc| st.ntwks.get(sc).is_some_and(|c| c.ids.contains(i)))).collect())
}

#[export(name = "ntwk:sync/app.scopes-of")]
fn app_scopes_of(t: Value) -> Vec<String> {
    match ok(read_event(t)) {
        Ok(e) => vec![read(&e).ntwk],
        Err(_) => Vec::new(),
    }
}

#[export(name = "ntwk:sync/app.get")]
fn app_get(ids: Vec<String>) -> Value {
    let mut files = ok(node_files(named(ids))).unwrap_or_else(|_| list("event-file", Vec::new()));
    // named as the protocol asked for them
    if let Value::List { items, .. } = &mut files {
        for (n, v) in items.iter_mut().filter_map(|f| if let Value::Record { fields, .. } = f { Some(fields) } else { None }).flatten() {
            if n == "id" {
                *v = s(bare(ID, &text(Some(v))));
            }
        }
    }
    files
}

#[export(name = "ntwk:sync/app.admit")]
fn app_admit(file: Value) -> Result<String, String> {
    node_admit(file).map(|id| bare(ID, &id).to_string())
}
