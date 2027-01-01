//! Asks GitHub how things are: see reconcile.pact.
//!
//! What's to be asked is a queue of [`Ask`]s. Each tick of a timer takes one, so other calls have their turn between two
//! requests. An answer can put more in the queue: the next page, or what the core knows that it doesn't account for.

#![no_std]

extern crate alloc;

use alloc::boxed::Box;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use git_facts::{Did, Fact, Outcome, LAG};
use git_github::PAGE;
use packr_guest::{export, import, pack_types, Value, ValueType};
use theater_guest::StateCell;

packr_guest::setup_guest!();

pack_types!(file = "reconcile.pact");

#[import(module = "theater:simple/self", name = "log")]
fn log(msg: String);
#[import(module = "theater:simple/rpc", name = "call")]
fn rpc_call(actor_id: String, function: String, params: Value, options: Value) -> Value;
#[import(module = "theater:simple/message-server-host", name = "register")]
fn register() -> Result<(), String>;
#[import(module = "theater:simple/filesystem", name = "read-file")]
fn read_file(path: String) -> Value;
#[import(module = "theater:simple/timer", name = "set-interval")]
fn set_interval(name: String, ms: u64) -> Result<String, String>;
#[import(module = "theater:simple/timer", name = "clear-interval")]
fn clear_interval(name: String) -> Result<(), String>;
#[import(module = "theater:simple/timer", name = "now")]
fn clock() -> u64;
#[import(module = "theater:simple/http-client", name = "request")]
fn http_request(req: Value) -> Value;

/// The timers: a look at every repo; and, while there's something to ask, the next request
const ROUND: &str = "round";
const TURN: &str = "turn";
const TURN_MS: u64 = 50;
const WAITING_MS: u64 = 1_000;
/// How many of the pull requests that ended last are asked for: more, if all of those were news
const ENDED: usize = 30;
/// A check that hasn't ended this long after it started is asked about no more, in ms
const DAY: u64 = 24 * 3_600_000;
/// A change updated this lately, in ms, has the checks of its merge commit asked for, wherever the branch is by then. Any
/// found running is asked about until it ends, as others are
const HOUR: u64 = 3_600_000;
/// How long to wait when GitHub says to and not how long, in ms
const WAIT: u64 = 60_000;
/// And the least, when it says until when: its clock may be behind this one, and that time past
const LEAST: u64 = 5_000;

/// One request, and what its answer is for. A page is counted from 1
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum What {
    Repo,
    Open(usize),
    Ended(usize),
    Pull(u64),
    Branches(usize),
    Checks(String, usize),
    Reviews(u64, usize),
    /// no request: ask for what the ones before it have shown there to be
    Rest,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Ask {
    repo: String,
    what: What,
}

/// A look at a repo, while it lasts
#[derive(Default)]
struct Look {
    default: String,
    /// the changes that are open there, and whether that's all of them
    open: BTreeSet<u64>,
    all_open: bool,
    /// the merge commits of the changes that were merged lately
    merged: Vec<String>,
    /// its branches so far, and when the first page was asked for
    branches: Vec<String>,
    asked: u64,
}

/// An answer that's kept for the next time
#[derive(Clone)]
struct Kept {
    etag: String,
    body: Vec<u8>,
}

struct State {
    core: String,
    ntwk: String,
    api: String,
    token: String,
    repos: Vec<String>,
    queue: VecDeque<Ask>,
    looks: BTreeMap<String, Look>,
    /// by the request
    kept: BTreeMap<Ask, Kept>,
    /// the repos to look at again, and from when
    soon: BTreeMap<String, u64>,
    /// GitHub said to wait until then
    until: u64,
    /// how long from one turn to the next now, in ms, or 0: there are none
    turning: u64,
}

static STATE: StateCell<State> = StateCell::new();

// ── values ──────────────────────────────────────────────────────────────────

fn unit(r: Result<(), String>) -> Value {
    if let Err(ref e) = r {
        log(format!("git-reconcile: {}", e));
    }
    answer(r.map(|_| Value::Tuple(vec![])), ValueType::Tuple(vec![]))
}

fn answer(r: Result<Value, String>, ok_type: ValueType) -> Value {
    let value = r.map(Box::new).map_err(|e| Box::new(Value::String(e)));
    Value::Result { ok_type, err_type: ValueType::String, value }
}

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

fn text(v: Option<&Value>) -> &str {
    match v {
        Some(Value::String(x)) => x,
        _ => "",
    }
}

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn strings(v: Vec<String>) -> Value {
    Value::List { elem_type: ValueType::String, items: v.into_iter().map(Value::String).collect() }
}

fn rec(name: &str, fields: Vec<(&str, Value)>) -> Value {
    Value::Record { type_name: name.to_string(), fields: fields.into_iter().map(|(n, v)| (n.to_string(), v)).collect() }
}

// ── the core ────────────────────────────────────────────────────────────────

fn core(f: &str, args: Vec<Value>) -> Result<Value, String> {
    let options = Value::Option { inner_type: ValueType::U64, value: None };
    match rpc_call(STATE.with(|st| st.core.clone()), format!("ntwk:git/core.{}", f), Value::Tuple(args), options) {
        Value::Result { value: Ok(v), .. } => Ok(*v),
        other => Err(format!("the core's {}: {:?}", f, other)),
    }
}

/// How many events that came to
fn wrote(seen: Value) -> u32 {
    if let Some(Value::U32(n)) = field(&seen, "wrote") {
        *n
    } else {
        0
    }
}

fn tell(facts: impl Iterator<Item = Fact>, asked: u64) -> Result<u32, String> {
    let bodies: Vec<String> = facts.map(|f| f.body()).collect();
    if bodies.is_empty() {
        return Ok(0);
    }
    core("seen", vec![strings(bodies), Value::U64(asked)]).map(wrote)
}

/// What's going on in a repo, as the core has it
fn live(repo: &str) -> Result<Vec<Fact>, String> {
    let said = core("live", vec![s(&STATE.with(|st| st.ntwk.clone())), s(repo)])?;
    Ok(items(Some(&said)).iter().filter_map(|x| Fact::read(text(field(x, "body")))).collect())
}

// ── asking ──────────────────────────────────────────────────────────────────

fn path(a: &Ask) -> String {
    let at = |rest: String| format!("/repos/{}{}", a.repo, rest);
    match &a.what {
        What::Repo | What::Rest => at(String::new()),
        What::Open(page) => at(format!("/pulls?state=open&per_page={}&page={}", PAGE, page)),
        What::Ended(page) => at(format!("/pulls?state=closed&sort=updated&direction=desc&per_page={}&page={}", ENDED, page)),
        What::Pull(n) => at(format!("/pulls/{}", n)),
        What::Branches(page) => at(format!("/branches?per_page={}&page={}", PAGE, page)),
        What::Checks(commit, page) => at(format!("/commits/{}/check-runs?per_page={}&page={}", commit, PAGE, page)),
        What::Reviews(n, page) => at(format!("/pulls/{}/reviews?per_page={}&page={}", n, PAGE, page)),
    }
}

/// What a request came to
enum Got {
    Body(Vec<u8>),
    /// GitHub says to wait this long, in ms: then ask it again
    Wait(u64),
    /// it isn't to be had now: the next look asks again
    Nothing(String),
}

fn request(a: &Ask) -> Got {
    let (url, token, kept) = STATE.with(|st| (format!("{}{}", st.api, path(a)), st.token.clone(), st.kept.get(a).cloned()));
    let mut headers = vec![
        ("accept", "application/vnd.github+json".to_string()),
        ("x-github-api-version", "2022-11-28".to_string()),
        // GitHub refuses a request that has none
        ("user-agent", "git-ntwk".to_string()),
        ("authorization", format!("Bearer {}", token)),
    ];
    if let Some(k) = &kept {
        headers.push(("if-none-match", k.etag.clone()));
    }
    let headers = headers.into_iter().map(|(n, v)| rec("http-header", vec![("name", s(n)), ("value", Value::String(v))])).collect();
    let req = rec(
        "http-request",
        vec![
            ("method", s("GET")),
            ("url", Value::String(url)),
            ("headers", Value::List { elem_type: ValueType::Record("http-header".to_string()), items: headers }),
            ("body", Value::Option { inner_type: ValueType::List(Box::new(ValueType::U8)), value: None }),
        ],
    );
    let res = match http_request(req) {
        Value::Result { value: Ok(r), .. } => *r,
        Value::Result { value: Err(e), .. } => return Got::Nothing(text(Some(&e)).to_string()),
        other => return Got::Nothing(format!("{:?}", other)),
    };
    let header = |name: &str| items(field(&res, "headers")).iter().find(|h| text(field(h, "name")).eq_ignore_ascii_case(name)).map_or("", |h| text(field(h, "value")));
    let status = if let Some(Value::U16(n)) = field(&res, "status") { *n } else { 0 };
    match status {
        200 => {
            let body = match field(&res, "body") {
                Some(Value::Option { value: Some(b), .. }) => b.as_bytes().unwrap_or_default().into_owned(),
                _ => Vec::new(),
            };
            let etag = header("etag").to_string();
            STATE.with_mut(|st| if etag.is_empty() { st.kept.remove(a) } else { st.kept.insert(a.clone(), Kept { etag, body: body.clone() }) });
            Got::Body(body)
        }
        304 => kept.map_or_else(|| Got::Nothing("304, with nothing kept".to_string()), |k| Got::Body(k.body)),
        403 | 429 => {
            // too fast says how long, in seconds; too many, when there are more, in seconds since 1970
            if let Ok(seconds) = header("retry-after").parse::<u64>() {
                Got::Wait(seconds.saturating_mul(1000).max(1000))
            } else if header("x-ratelimit-remaining") == "0" {
                Got::Wait(header("x-ratelimit-reset").parse::<u64>().map_or(WAIT, |at| at.saturating_mul(1000).saturating_add(1000).saturating_sub(clock()).max(LEAST)))
            } else if status == 429 {
                Got::Wait(WAIT)
            } else {
                Got::Nothing("403: the token may not read this".to_string())
            }
        }
        401 => Got::Nothing("401: GitHub doesn't take the token".to_string()),
        404 => Got::Nothing("404: it isn't there, or the token may not see it".to_string()),
        other => Got::Nothing(other.to_string()),
    }
}

/// Take an answer. What it leads to being asked goes first in the queue, before the look's `Rest`
fn answered(a: &Ask, body: &[u8], asked: u64) -> Result<(), String> {
    let repo = a.repo.as_str();
    let next = |what: What| STATE.with_mut(|st| st.queue.push_front(Ask { repo: repo.to_string(), what }));
    let look = |f: &mut dyn FnMut(&mut Look)| STATE.with_mut(|st| f(st.looks.entry(repo.to_string()).or_default()));
    match &a.what {
        What::Repo => {
            let default = git_github::default_branch(body)?;
            look(&mut |l| l.default = default.clone());
        }
        What::Open(page) => {
            let all = git_github::pulls(repo, body)?;
            let full = all.len() >= PAGE;
            look(&mut |l| {
                l.open.extend(all.iter().map(|c| c.number));
                l.all_open = !full;
            });
            tell(all.into_iter().map(Fact::Change), asked)?;
            if full {
                next(What::Open(page + 1));
            }
        }
        What::Ended(page) => {
            let all = git_github::pulls(repo, body)?;
            let n = all.len();
            let lately = all.iter().filter(|c| !c.merged.is_empty() && asked.saturating_sub(c.time) < HOUR);
            let merged: Vec<String> = lately.map(|c| c.merged.clone()).collect();
            look(&mut |l| l.merged.extend(merged.iter().cloned()));
            // all of them news: there may be more
            if tell(all.into_iter().map(Fact::Change), asked)? as usize >= n && n >= ENDED {
                next(What::Ended(page + 1));
            }
        }
        What::Pull(_) => {
            tell([Fact::Change(git_github::pull(repo, body)?)].into_iter(), asked)?;
        }
        What::Branches(page) => {
            let some = git_github::branches(body)?;
            let full = some.len() >= PAGE;
            let mut all = Vec::new();
            let mut from = asked;
            look(&mut |l| {
                if *page == 1 {
                    l.branches.clear();
                    l.asked = asked;
                }
                l.branches.extend(some.iter().map(|(name, commit)| format!("{} {}", name, commit)));
                if !full {
                    all = core::mem::take(&mut l.branches);
                    from = l.asked;
                }
            });
            if full {
                next(What::Branches(page + 1));
            } else {
                let seen = core("seen-branches", vec![s(repo), strings(all), Value::U64(from)])?;
                // one has only just moved: this answer may be from before
                if !items(field(&seen, "doubts")).is_empty() {
                    soon(repo);
                }
            }
        }
        What::Checks(commit, page) => {
            let all = git_github::check_runs(repo, body)?;
            let full = all.len() >= PAGE;
            tell(all.into_iter().map(Fact::Check), asked)?;
            if full {
                next(What::Checks(commit.clone(), page + 1));
            }
        }
        What::Reviews(n, page) => {
            let (count, all) = git_github::reviews(repo, *n, body)?;
            tell(all.into_iter().map(Fact::Review), asked)?;
            if count >= PAGE {
                next(What::Reviews(*n, page + 1));
            }
        }
        What::Rest => {}
    }
    Ok(())
}

/// With the repo's changes and branches known, what else to ask of it: the end of its look
fn rest(repo: &str) -> Result<(), String> {
    let look = STATE.with_mut(|st| st.looks.remove(repo)).unwrap_or_default();
    let facts = live(repo)?;
    let now = clock();
    let (mut asks, mut commits, mut into) = (Vec::new(), BTreeSet::new(), BTreeSet::from([look.default.as_str()]));
    for f in &facts {
        match f {
            Fact::Change(c) => {
                asks.push(What::Reviews(c.number, 1));
                commits.insert(c.commit.as_str());
                into.insert(c.into.as_str());
                // open here, and not there
                if look.all_open && !look.open.contains(&c.number) && c.did != Did::Merged {
                    asks.push(What::Pull(c.number));
                }
            }
            Fact::Check(c) if c.outcome == Outcome::Started && now.saturating_sub(c.time) < DAY => {
                commits.insert(c.commit.as_str());
            }
            _ => {}
        }
    }
    commits.extend(facts.iter().filter_map(|f| match f {
        Fact::Branch(b) if into.contains(b.branch.as_str()) => Some(b.to.as_str()),
        _ => None,
    }));
    commits.extend(look.merged.iter().map(String::as_str));
    asks.extend(commits.into_iter().map(|c| What::Checks(c.to_string(), 1)));
    STATE.with_mut(|st| {
        let asks: BTreeSet<Ask> = asks.into_iter().map(|what| Ask { repo: repo.to_string(), what }).collect();
        // what's asked no more needn't be kept
        st.kept.retain(|a, _| {
            let first = match &a.what {
                What::Checks(commit, _) => What::Checks(commit.clone(), 1),
                What::Reviews(n, _) => What::Reviews(*n, 1),
                What::Pull(n) => What::Pull(*n),
                _ => return true,
            };
            a.repo != repo || asks.contains(&Ask { repo: repo.to_string(), what: first })
        });
        asks.into_iter().rev().for_each(|a| st.queue.push_front(a));
    });
    Ok(())
}

/// Have a repo looked at, after what's to be asked already, unless a look at it hasn't begun or ended yet
fn look_at(repo: &str) {
    STATE.with_mut(|st| {
        if st.queue.iter().any(|a| a.repo == repo) {
            return;
        }
        for what in [What::Repo, What::Open(1), What::Ended(1), What::Branches(1), What::Rest] {
            st.queue.push_back(Ask { repo: repo.to_string(), what });
        }
    });
}

/// Have a repo looked at again, once the API shows what's just happened there
fn soon(repo: &str) {
    let at = clock() + LAG + 1000;
    STATE.with_mut(|st| {
        if st.repos.iter().any(|r| r == repo) {
            st.soon.entry(repo.to_string()).or_insert(at);
        }
    });
}

/// Have the turns go on while there's something to ask or to wait for, as fast as that wants
fn keep_turning() -> Result<(), String> {
    let now = clock();
    let (turning, wanted) = STATE.with(|st| {
        let asks = !st.queue.is_empty() && now >= st.until;
        let waits = !st.queue.is_empty() || !st.soon.is_empty();
        (st.turning, if asks { TURN_MS } else if waits { WAITING_MS } else { 0 })
    });
    if wanted == turning {
        return Ok(());
    }
    if turning > 0 {
        clear_interval(TURN.to_string())?;
    }
    STATE.with_mut(|st| st.turning = 0);
    if wanted > 0 {
        set_interval(TURN.to_string(), wanted)?;
    }
    STATE.with_mut(|st| st.turning = wanted);
    Ok(())
}

fn turn() {
    let now = clock();
    if STATE.with(|st| now < st.until) {
        return;
    }
    let due: Vec<String> = STATE.with(|st| st.soon.iter().filter(|(_, at)| **at <= now).map(|(r, _)| r.clone()).collect());
    for repo in due {
        // a look that has begun may have passed what was missed
        if !STATE.with(|st| st.queue.iter().any(|a| a.repo == repo)) {
            STATE.with_mut(|st| st.soon.remove(&repo));
            look_at(&repo);
        }
    }
    let Some(ask) = STATE.with_mut(|st| st.queue.pop_front()) else { return };
    let did = if ask.what == What::Rest {
        rest(&ask.repo)
    } else {
        match request(&ask) {
            Got::Body(body) => answered(&ask, &body, now),
            Got::Wait(ms) => {
                log(format!("git-reconcile: GitHub says to wait {} s", ms / 1000));
                let until = clock().saturating_add(ms);
                STATE.with_mut(|st| {
                    st.until = until;
                    st.queue.push_front(ask);
                });
                return;
            }
            Got::Nothing(why) => Err(why),
        }
    };
    if let Err(why) = did {
        log(format!("git-reconcile: {}: {}", path(&ask), why));
    }
}

// ── exports ─────────────────────────────────────────────────────────────────

#[export(name = "theater:simple/actor.init")]
fn init(_config: Value) -> Value {
    unit(Ok(()))
}

#[export(name = "ntwk:git/reconcile.setup")]
fn setup(core: String, ntwk: String, api: String, repos: Vec<String>, every: u64) -> Value {
    unit((|| {
        let token = match read_file("token".to_string()) {
            Value::Result { value: Ok(v), .. } => String::from_utf8_lossy(&v.as_bytes().unwrap_or_default()).trim().to_string(),
            Value::Result { value: Err(e), .. } => return Err(format!("its token: {:?}", e)),
            other => return Err(format!("its token: {:?}", other)),
        };
        if token.is_empty() || token.contains(char::is_whitespace) {
            return Err("its token is one word, and that isn't".to_string());
        }
        register()?;
        log(format!("git-reconcile: asking {} about {} repos every {} s", api, repos.len(), every / 1000));
        STATE.set(State { core, ntwk, api, token, repos, queue: VecDeque::new(), looks: BTreeMap::new(), kept: BTreeMap::new(), soon: BTreeMap::new(), until: 0, turning: 0 });
        // its first tick is at once
        set_interval(ROUND.to_string(), every).map(|_| ())
    })())
}

#[export(name = "theater:simple/timer.handle-tick")]
fn handle_tick(name: String) -> Value {
    if name == ROUND {
        STATE.with(|st| st.repos.clone()).iter().for_each(|r| look_at(r));
    } else {
        turn();
    }
    unit(keep_turning())
}

#[export(name = "theater:simple/message-server-client.handle-send")]
fn handle_send(message: Value) -> Value {
    let message = message.as_bytes().unwrap_or_default().into_owned();
    let Some(repo) = core::str::from_utf8(&message).ok().and_then(|m| m.strip_prefix("soon ")) else { return unit(Ok(())) };
    soon(repo);
    unit(keep_turning())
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
