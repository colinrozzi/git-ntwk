//! git-ntwk, from a host: run the app, and read its git core.
//!
//! [`App::run`] starts a Theater runtime (runtime.rs) and the root actor in it, which spawns the app's node, its git
//! core, and on the node that tells of repos the adapter, as its children. The commands and the tests are this host: they
//! call the core through [`App`].
//!
//! ```ignore
//! let app = git_ntwk::App::run(Options::new(home, ntwk_syncer::free_address()?)).await?;
//! let facts = app.about("", "colinrozzi/ntwk", "#12").await?;
//! ```

pub mod names;
pub mod runtime;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;

use git_facts::Fact;
use ntwk_host::theater::actor::ActorHandle;
use ntwk_host::theater::id::TheaterId;
use ntwk_host::theater::pack_bridge::Value;

/// Where git cores on this machine list themselves, to find each other: `$NTWK_PEERS/git`
pub fn default_peers_dir() -> PathBuf {
    ntwk_syncer::default_peers_dir().join("git")
}

/// A git ntwk
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Git {
    pub id: String,
    /// who writes it: only what they say counts
    pub author: String,
    /// the git host it's about: github.com
    pub host: String,
    /// the repos it follows
    pub repos: Vec<String>,
    /// how many events count so far, and the last that arrived
    pub events: u32,
    pub last: String,
    /// false while it's being followed and hasn't arrived
    pub here: bool,
}

/// An event that counts
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: String,
    /// none: it's the genesis
    pub fact: Option<Fact>,
}

/// A time in ms since 1970 as text, if it is one
pub fn when(ms: u64) -> Option<String> {
    let at = i64::try_from(ms).ok().filter(|ms| *ms > 0)?;
    Some(chrono::DateTime::from_timestamp_millis(at)?.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

/// A core this one is connected to
#[derive(Debug, Clone, PartialEq)]
pub struct Peer {
    /// whose it is: empty until it has proved it
    pub key: String,
    /// the ids of the git ntwks synced with it
    pub ntwks: Vec<String>,
}

/// What the one node that tells of repos is given. With no repos, a node only follows
#[derive(Debug, Clone, Default)]
pub struct Tells {
    /// `owner/name`, with spaces between
    pub repos: String,
    /// where GitHub's webhooks come to, or "": none do
    pub webhooks: String,
    /// from one look at GitHub to the next, as in "5m" ("": that)
    pub every: String,
    /// where GitHub's API is ("": https://api.github.com)
    pub api: String,
}

/// What to run
pub struct Options {
    /// the app's files: its node's store in `home/node`, and the adapter's `home/reconcile/token` and
    /// `home/webhooks/secret`
    pub home: PathBuf,
    /// your keys ([`ntwk_host::default_keys`])
    pub keys: PathBuf,
    /// where the core syncs. On port 0 (any free one) no other core can be told where it is, so it
    /// isn't listed: it connects to the ones that are ([`UNLISTED`])
    pub sync: String,
    /// where the cores on this machine list themselves (none: not listed, and finding no one)
    pub peers_dir: Option<PathBuf>,
    /// the id of a git ntwk to follow, or ""
    pub follow: String,
    pub tells: Tells,
}

impl Options {
    /// Your keys, listed in [`default_peers_dir`], and only following
    pub fn new(home: impl Into<PathBuf>, sync: String) -> Self {
        Options { home: home.into(), keys: ntwk_host::default_keys(), sync, peers_dir: Some(default_peers_dir()), follow: String::new(), tells: Tells::default() }
    }
}

/// Where a core syncs that others needn't find: any free port, unlisted. For an app that's gone
/// again soon, as every core keeps trying the addresses it has found
pub const UNLISTED: &str = "127.0.0.1:0";

/// How often an unlisted core looks for others
const LOOK: Duration = Duration::from_secs(1);

/// How long nothing new must arrive for [`App::caught_up`], and the longest it waits for that
const QUIET: Duration = Duration::from_millis(500);
const PATIENCE: Duration = Duration::from_secs(5);

/// How many homes [`App::run_spare`] tries
const SPARES: u32 = 1000;

/// A node's folder is one app's at a time: its node reads its store once, at start, and then only adds to
/// it. None: another app has it. The lock goes with the file, however the process ends
fn lock(home: &Path) -> Result<Option<File>, String> {
    std::fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
    let path = home.join("lock");
    let file = File::options().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

/// The addresses listed in a peers folder
fn listed(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    entries.filter_map(|e| std::fs::read_to_string(e.ok()?.path()).ok()).map(|a| a.trim().to_string()).filter(|a| !a.is_empty()).collect()
}

/// Tell the root of every core listed in `dir`: it connects to the ones new to it
async fn meet(root: &ActorHandle, dir: &Path) {
    for address in listed(dir) {
        let _ = runtime::call(root, "ntwk:git/peers.add-peer", vec![s(&address)]).await;
    }
}

/// A task that ends with its owner
struct Task(tokio::task::JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The app, running. Dropping it takes it out of the peers folder
pub struct App {
    runtime: runtime::Runtime,
    root: ActorHandle,
    key: String,
    sync: String,
    _discovery: ntwk_syncer::Discovery,
    _looking: Option<Task>,
    _lock: File,
}

impl App {
    pub async fn run(opts: Options) -> Result<App, String> {
        match lock(&opts.home)? {
            Some(l) => App::run_locked(&opts, &opts.home, l, true).await,
            None => Err(format!("{} is in use by another git-ntwk", opts.home.display())),
        }
    }

    /// Run beside the app that has this home, if one does: with a node of its own, the first that no other
    /// app is using of `spare/1`, `spare/2`, ... in it. Its store is kept for whoever is next. What its
    /// actors log isn't shown
    pub async fn run_spare(opts: Options) -> Result<App, String> {
        for n in 1..=SPARES {
            let spare = opts.home.join("spare").join(n.to_string());
            if let Some(l) = lock(&spare)? {
                return App::run_locked(&opts, &spare, l, false).await;
            }
        }
        Err(format!("every node in {} is in use", opts.home.join("spare").display()))
    }

    async fn run_locked(opts: &Options, own: &Path, lock: File, logs: bool) -> Result<App, String> {
        let own = std::fs::canonicalize(own).map_err(|e| format!("{}: {e}", own.display()))?;
        let runtime = runtime::start(&own, &opts.keys, &opts.sync, &opts.tells, logs)?;
        let root = runtime.spawn_root(&own, &opts.sync, &opts.tells).await?;
        let t = &opts.tells;
        let folder = |p: &Path| s(&p.to_string_lossy());
        let setup = vec![folder(&own.join("node")), s(&opts.sync), s(ntwk_host::NODE_MANIFEST), s(&opts.follow), s(&t.repos), s(&t.webhooks), folder(&own), s(&t.every), s(&t.api)];
        runtime::call(&root, "ntwk:git/app.setup", setup).await?;
        let unlisted = opts.sync.ends_with(":0");
        let list_in = if unlisted { None } else { opts.peers_dir.clone() };
        let discovery = ntwk_syncer::discover(root.clone(), "ntwk:git/peers", opts.sync.clone(), list_in)?;
        let looking = match opts.peers_dir.clone().filter(|_| unlisted) {
            Some(dir) => {
                // once now, so whoever is up is connected to by the time this answers
                meet(&root, &dir).await;
                let root = root.clone();
                Some(Task(tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(LOOK).await;
                        meet(&root, &dir).await;
                    }
                })))
            }
            None => None,
        };
        let mut app = App { runtime, root, key: String::new(), sync: opts.sync.clone(), _discovery: discovery, _looking: looking, _lock: lock };
        app.key = text(app.call("me", vec![]).await?);
        Ok(app)
    }

    /// The core the root is running now
    pub async fn core(&self) -> Result<(TheaterId, ActorHandle), String> {
        let id = text(runtime::call(&self.root, "ntwk:git/app.core", vec![]).await?);
        let id = TheaterId::parse(&id).map_err(|e| e.to_string())?;
        Ok((id, self.runtime.handle(id).await?))
    }

    async fn call(&self, f: &str, args: Vec<Value>) -> Result<Value, String> {
        let (_, core) = self.core().await?;
        ntwk_host::call(&core, &format!("ntwk:git/core.{f}"), args).await
    }

    /// The runtime, for a test that reaches into it
    pub fn runtime(&self) -> &runtime::Runtime {
        &self.runtime
    }

    /// My key: how my nodes know each other
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Where it syncs
    pub fn listen(&self) -> &str {
        &self.sync
    }

    pub async fn ntwks(&self) -> Result<Vec<Git>, String> {
        let v = self.call("ntwks", vec![]).await?;
        Ok(items(Some(&v))
            .iter()
            .map(|g| Git {
                id: string(field(g, "id")),
                author: string(field(g, "author")),
                host: string(field(g, "host")),
                repos: strings(field(g, "repos")),
                events: if let Some(Value::U32(n)) = field(g, "events") { *n } else { 0 },
                last: string(field(g, "last")),
                here: matches!(field(g, "here"), Some(Value::Bool(true))),
            })
            .collect())
    }

    /// What's going on in a repo: that it's followed, its open changes and their reviews, its branches, and the checks of
    /// the commits those are at. `ntwk` is "" for the one there is, here and below
    pub async fn live(&self, ntwk: &str, repo: &str) -> Result<Vec<Fact>, String> {
        facts(self.call("live", vec![s(ntwk), s(repo)]).await?)
    }

    /// What's so of one thing in a repo: `#12`, a branch, or a commit by its whole id, with the checks of its commit
    pub async fn about(&self, ntwk: &str, repo: &str, what: &str) -> Result<Vec<Fact>, String> {
        facts(self.call("about", vec![s(ntwk), s(repo), s(what)]).await?)
    }

    /// The events that count, in the order they arrived here, after this one ("": from the first): a page of them
    pub async fn events(&self, ntwk: &str, after: &str) -> Result<Vec<Event>, String> {
        let v = self.call("events", vec![s(ntwk), s(after), Value::U32(256)]).await?;
        Ok(items(Some(&v)).iter().map(|e| Event { id: string(field(e, "id")), fact: Fact::read(&string(field(e, "body"))) }).collect())
    }

    /// Sync a git ntwk from whoever has it
    pub async fn follow(&self, ntwk: &str) -> Result<(), String> {
        self.call("follow", vec![s(ntwk)]).await.map(|_| ())
    }

    /// Whether another node holds this event of a git ntwk: one with this key, or any if none. It's
    /// asked each time, and answers in its own: ask again until it's true
    pub async fn reached(&self, ntwk: &str, event: &str, key: Option<&str>) -> Result<bool, String> {
        Ok(matches!(self.call("reached", vec![s(ntwk), s(event), s(key.unwrap_or(""))]).await?, Value::Bool(true)))
    }

    /// The cores this one is connected to
    pub async fn connected(&self) -> Result<Vec<Peer>, String> {
        let v = runtime::call(&self.root, "ntwk:git/peers.connected", vec![]).await?;
        Ok(items(Some(&v)).iter().map(|p| Peer { key: string(field(p, "key")), ntwks: strings(field(p, "ntwks")) }).collect())
    }

    /// Whether this app has caught up with the others it's connected to (none, if it's connected to
    /// none): each has shown its key, every git ntwk synced with it has arrived, and then nothing more
    /// has for a while ([`QUIET`]). The protocol doesn't say when one is in step, so quiet is the
    /// best sign there is. Gives up on that after [`PATIENCE`], but not on a core that has yet to
    /// show its key when there's no other: that may be the only one there is
    pub async fn caught_up(&self) -> Result<Option<bool>, String> {
        let start = tokio::time::Instant::now();
        let (mut last, mut since) = (None, start);
        loop {
            let peers = self.connected().await?;
            if peers.is_empty() {
                return Ok(None);
            }
            let met: Vec<Peer> = peers.iter().filter(|p| !p.key.is_empty()).cloned().collect();
            let ntwks = self.ntwks().await?;
            let here = |id: &String| ntwks.iter().any(|p| p.here && p.id == *id);
            let whole = met.len() == peers.len() && met.iter().all(|p| p.ntwks.iter().all(here));
            let any = !met.is_empty();
            let now = Some((met, ntwks));
            if now != last {
                (last, since) = (now, tokio::time::Instant::now());
            }
            if whole && since.elapsed() >= QUIET {
                return Ok(Some(true));
            }
            if any && start.elapsed() >= PATIENCE {
                return Ok(Some(false));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn add_peer(&self, address: &str) -> Result<(), String> {
        runtime::call(&self.root, "ntwk:git/peers.add-peer", vec![s(address)]).await.map(|_| ())
    }

    pub async fn status(&self) -> Result<String, String> {
        runtime::call(&self.root, "ntwk:git/peers.status", vec![]).await.map(text)
    }
}

/// The facts of what the core said, of which every one reads as one
fn facts(v: Value) -> Result<Vec<Fact>, String> {
    items(Some(&v))
        .iter()
        .map(|e| {
            let body = string(field(e, "body"));
            Fact::read(&body).ok_or(format!("the core said {body:?}"))
        })
        .collect()
}

fn s(x: &str) -> Value {
    Value::String(x.to_string())
}

fn text(v: Value) -> String {
    match v {
        Value::String(x) => x,
        other => format!("{other:?}"),
    }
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

fn string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(x)) => x.clone(),
        _ => String::new(),
    }
}

fn strings(v: Option<&Value>) -> Vec<String> {
    items(v).iter().map(|x| string(Some(x))).collect()
}
