//! One-shot commands, for people, scripts and agents: `git-ntwk ls`, `show`, `wait`, ...
//!
//! As ntwk-tickets' are. Each starts an app of its own, with a node no other process is using, unlisted and
//! without its actors' logs; catches up with the cores on this machine; and does the one thing. Waiting is on that node:
//! what happens is pushed to it, and no one asks GitHub. stdout is the answer (a table, or JSON), stderr is everything
//! else.

use std::cell::RefCell;
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use git_facts::{checks, is_commit, Change, Check, Checks, Fact, Review};
use git_ntwk::names::{find_ntwk, find_repo, split, whose_key};
use git_ntwk::{when, App, Git, Options, UNLISTED};
use serde_json::{json, Value};
use tokio::time::sleep;

use crate::wait::{is, For, Is};
use crate::{home, USAGE};

pub const COMMANDS: [&str; 5] = ["follow", "ls", "show", "wait", "events"];

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);
/// `wait`'s: CI can take a while
const WAIT_TIMEOUT: Duration = Duration::from_secs(3600);

/// Asked wrongly; no other node is up; it came out otherwise; timed out (as timeout(1) says it)
pub const MISUSED: u8 = 2;
const ALONE: u8 = 3;
const OTHERWISE: u8 = 4;
const TIMED_OUT: u8 = 124;

/// How often the app here is asked again while waiting
const POLL: Duration = Duration::from_millis(100);

#[derive(Debug, PartialEq)]
struct Args {
    json: bool,
    /// none: for as long as it takes
    timeout: Option<Duration>,
    /// the git ntwk: the start of its id
    ntwk: Option<String>,
    /// events'
    repo: Option<String>,
    after: String,
    follow: bool,
    /// wait's: the commit, whatever the change is at
    commit: Option<String>,
    wait_for: For,
    /// show's and wait's: the repo, and `#12`, or a branch or commit
    target: (String, String),
    /// the command's arguments
    words: Vec<String>,
}

fn parse(command: &str, args: &[&str]) -> Result<Args, String> {
    let timeout = Some(if command == "wait" { WAIT_TIMEOUT } else { DEFAULT_TIMEOUT });
    let mut a = Args { json: false, timeout, ntwk: None, repo: None, after: String::new(), follow: false, commit: None, wait_for: For::Checks, target: Default::default(), words: Vec::new() };
    let mut set = None;
    let mut it = args.iter();
    while let Some(&arg) = it.next() {
        if !arg.starts_with('-') {
            a.words.push(arg.to_string());
            continue;
        }
        let mut value = || it.next().map(|v| v.to_string()).ok_or(format!("{arg} wants a value"));
        match arg {
            "--json" => a.json = true,
            "--in" if command != "follow" => a.ntwk = Some(value()?),
            "--repo" if command == "events" => a.repo = Some(value()?),
            "--after" if command == "events" => a.after = value()?.to_ascii_lowercase(),
            "--follow" if command == "events" => a.follow = true,
            "--commit" if command == "wait" => a.commit = Some(Some(value()?.to_ascii_lowercase()).filter(|c| is_commit(c)).ok_or("--commit is a commit's whole id: `git rev-parse HEAD` says it")?),
            "--timeout" => {
                let v = value()?;
                set = Some(v.parse().ok().filter(|n| *n > 0).map(Duration::from_secs).ok_or(format!("--timeout is a number of seconds, not {v}"))?);
            }
            _ => return Err(format!("{command} has no option {arg}")),
        }
    }
    let right = match (command, a.words.len()) {
        ("events", n) => n == 0,
        ("ls", n) => n <= 1,
        ("wait", n) => n == 1 || n == 2,
        (_, n) => n == 1,
    };
    if !right {
        return Err(format!("{command}: wrong arguments"));
    }
    if matches!(command, "show" | "wait") {
        a.target = split(&a.words[0])?;
    }
    if let Some(what) = a.words.get(1) {
        a.wait_for = match what.as_str() {
            "checks" => For::Checks,
            "merged" => For::Merged,
            "review" => For::Review,
            _ => return Err(format!("wait for checks, merged or review, not {what}")),
        };
    }
    if a.wait_for != For::Checks && (a.commit.is_some() || !a.target.1.starts_with('#')) {
        return Err("only a change is merged or reviewed, whatever commit it's at".to_string());
    }
    a.timeout = set.or(a.timeout.filter(|_| !a.follow));
    Ok(a)
}

/// Why a command didn't do it
enum Failed {
    /// no other node is up
    Alone(String),
    /// what was waited for has come, and isn't what was hoped
    Otherwise(String),
    Because(String),
}

impl From<String> for Failed {
    fn from(e: String) -> Self {
        Failed::Because(e)
    }
}

pub async fn main(command: &str, args: &[&str]) -> ExitCode {
    let args = match parse(command, args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("git-ntwk: {e}\n{USAGE}");
            return ExitCode::from(MISUSED);
        }
    };
    let waiting = RefCell::new("starting up".to_string());
    let done = run(command, &args, &waiting);
    let done = match args.timeout {
        Some(t) => tokio::time::timeout(t, done).await.map_err(|_| t),
        None => Ok(done.await),
    };
    match done {
        Ok(Ok(())) => ExitCode::SUCCESS,
        Ok(Err(Failed::Because(e))) => {
            eprintln!("git-ntwk: {e}");
            ExitCode::FAILURE
        }
        Ok(Err(Failed::Otherwise(how))) => {
            eprintln!("git-ntwk: {}", lines(&how));
            ExitCode::from(OTHERWISE)
        }
        Ok(Err(Failed::Alone(what))) => {
            eprintln!("git-ntwk: {what} (a keeper or `git-ntwk keep` runs one)");
            ExitCode::from(ALONE)
        }
        Err(t) => {
            eprintln!("git-ntwk: timed out after {}s: {}", t.as_secs(), lines(&waiting.borrow()));
            ExitCode::from(TIMED_OUT)
        }
    }
}

async fn run(command: &str, args: &Args, waiting: &RefCell<String>) -> Result<(), Failed> {
    let now = |what: String| *waiting.borrow_mut() = what;
    let app = App::run_spare(Options::new(home(), UNLISTED.to_string())).await?;
    now("catching up with the other nodes".to_string());
    let alone = app.caught_up().await?.is_none();
    if command == "follow" {
        return follow(&app, &args.words[0], args.json, now).await;
    }
    if alone {
        // nothing would come
        if command == "wait" || args.follow {
            return Err(Failed::Alone("no other node is up here, so nothing would be heard".to_string()));
        }
        eprintln!("git-ntwk: no other node is up here: this is what was known last");
    }
    let ntwks = app.ntwks().await?;
    let git = find_ntwk(&ntwks, args.ntwk.as_deref())?;
    match command {
        "ls" => ls(&app, git, args).await,
        "show" => {
            let repo = find_repo(git, &args.target.0)?;
            let facts = app.about(&git.id, &repo, &args.target.1).await?;
            if facts.is_empty() {
                return Err(Failed::Because(format!("nothing is known of {}", args.words[0])));
            }
            show(args.json, &facts)
        }
        "wait" => wait(&app, git, args, now).await,
        _ => events(&app, git, args).await,
    }
}

/// An error if this is a key that's known here: it would be waited for in vain
async fn not_a_key(app: &App, id: &str) -> Result<(), String> {
    match whose_key(id, app.key(), &app.connected().await?, &app.ntwks().await?) {
        Some(whose) => Err(format!("{id} is a key ({whose}), not a git ntwk's id: `git-ntwk ls` says that, where there is one")),
        None => Ok(()),
    }
}

/// Have someone else's git ntwk: done once a node of mine that stays up has it
async fn follow(app: &App, id: &str, as_json: bool, now: impl Fn(String)) -> Result<(), Failed> {
    let (id, me) = (id.to_ascii_lowercase(), app.key().to_string());
    // before any node is told to want it
    not_a_key(app, &id).await?;
    // one that's new here is taken up only by nodes of mine
    if !app.connected().await?.iter().any(|p| p.key == me) {
        return Err(Failed::Alone("no other node of yours is up here to have it".to_string()));
    }
    app.follow(&id).await?;
    now(format!("no node that's up has {id}, if it's a git ntwk's id: `git-ntwk ls` says that, where there is one"));
    let git = loop {
        if let Some(g) = app.ntwks().await?.into_iter().find(|g| g.id == id && g.here) {
            break g;
        }
        // a node met since may have shown it's its key
        not_a_key(app, &id).await?;
        sleep(POLL).await;
    };
    now("no other node of yours has said it has it".to_string());
    while !app.reached(&id, &id, Some(&me)).await? {
        sleep(POLL).await;
    }
    print(as_json, &json!(git), || println!("{}  {}  by {}  {} repos", git.id, line(&git.host), git.author, git.repos.len()))
}

async fn ls(app: &App, git: &Git, args: &Args) -> Result<(), Failed> {
    let repos = match args.words.first() {
        Some(r) => vec![find_repo(git, r)?],
        None => git.repos.clone(),
    };
    let mut all = Vec::new();
    for repo in repos {
        let live = app.live(&git.id, &repo).await?;
        all.push((repo, live));
    }
    let table = || {
        println!("{}  {}  by {}", line(&git.host), git.id, git.author);
        for (repo, live) in &all {
            println!("{}", line(repo));
            for c in live.iter().filter_map(|f| if let Fact::Change(c) = f { Some(c) } else { None }) {
                let reviews: Vec<String> = live.iter().filter_map(|f| if let Fact::Review(r) = f { Some(r) } else { None }).filter(|r| r.number == c.number && r.commit == c.commit).map(|r| format!("{} by {}", r.verdict.word(), line(&r.by))).collect();
                println!("  #{}  {}  by {}  {} -> {}{}", c.number, line(&c.title), line(&c.by), line(&c.branch), line(&c.into), if c.draft { "  draft" } else { "" });
                println!("      {}  checks: {}{}", &c.commit[..12], sum(of(live, &c.commit)), if reviews.is_empty() { String::new() } else { format!("  reviews: {}", reviews.join(", ")) });
            }
        }
    };
    let repos: Vec<Value> = all.iter().map(|(repo, live)| json!({ "repo": repo, "facts": live.iter().map(fact).collect::<Vec<_>>() })).collect();
    print(args.json, &json!({ "id": git.id, "author": git.author, "host": git.host, "repos": repos }), table)
}

fn of<'a>(facts: &'a [Fact], commit: &str) -> Vec<&'a Check> {
    facts.iter().filter_map(|f| if let Fact::Check(c) = f { Some(c) } else { None }).filter(|c| c.commit == commit).collect()
}

/// What checks come to, in a word or two
fn sum(all: Vec<&Check>) -> String {
    match checks(all.iter().copied()) {
        Checks::None => "none".to_string(),
        Checks::Running(n) => format!("{n} of {} still to end", all.len()),
        Checks::Passed => format!("{} passed", all.len()),
        Checks::Failed => "failed".to_string(),
    }
}

fn show(as_json: bool, facts: &[Fact]) -> Result<(), Failed> {
    print(as_json, &json!(facts.iter().map(fact).collect::<Vec<_>>()), || facts.iter().for_each(|f| println!("{}", one_line(f))))
}

async fn wait(app: &App, git: &Git, args: &Args, now: impl Fn(String)) -> Result<(), Failed> {
    let repo = find_repo(git, &args.target.0)?;
    let what = args.commit.as_ref().unwrap_or(&args.target.1);
    loop {
        let facts = app.about(&git.id, &repo, what).await?;
        let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_millis() as u64);
        let is = is(args.wait_for, &facts, time);
        match is {
            Is::Waiting(why) => now(format!("{}: {why}", args.words[0])),
            Is::So => return show(args.json, &facts),
            Is::Otherwise(how) => {
                show(args.json, &facts)?;
                return Err(Failed::Otherwise(how));
            }
        }
        sleep(POLL).await;
    }
}

async fn events(app: &App, git: &Git, args: &Args) -> Result<(), Failed> {
    let repo = args.repo.as_ref().map(|r| find_repo(git, r)).transpose()?;
    let mut after = args.after.strip_prefix("sha256:").unwrap_or(&args.after).to_string();
    if args.follow && after.is_empty() {
        after = git.last.clone();
    }
    loop {
        let page = app.events(&git.id, &after).await?;
        for e in &page {
            let Some(f) = &e.fact else { continue };
            if repo.as_ref().is_some_and(|r| r != f.repo()) {
                continue;
            }
            if args.json {
                let mut v = fact(f);
                v["id"] = json!(e.id);
                println!("{v}");
            } else {
                println!("{}  {}", &e.id[..12], one_line(f));
            }
        }
        match page.last() {
            Some(e) => after = e.id.clone(),
            None if args.follow => sleep(POLL).await,
            None => return Ok(()),
        }
    }
}

// ── answers ─────────────────────────────────────────────────────────────────

fn print(as_json: bool, v: &Value, table: impl FnOnce()) -> Result<(), Failed> {
    if as_json {
        println!("{}", serde_json::to_string_pretty(v).map_err(|e| e.to_string())?);
    } else {
        table();
    }
    Ok(())
}

/// Others' words on one line, as this terminal should have them: nothing that moves its cursor
fn line(x: &str) -> String {
    x.chars().map(|c| if c.is_control() { '\u{fffd}' } else { c }).collect()
}

fn lines(x: &str) -> String {
    x.lines().map(line).collect::<Vec<_>>().join("\n")
}

/// A fact in JSON: its event's words, with its time as text and what isn't there as null
fn fact(f: &Fact) -> Value {
    let some = |x: &str| if x.is_empty() { Value::Null } else { json!(x) };
    let mut v = match f {
        Fact::Repo { repo, followed, .. } => json!({ "kind": "repo", "repo": repo, "followed": followed }),
        Fact::Change(c) => json!({ "kind": "change", "repo": c.repo, "number": c.number, "did": c.did.word(), "commit": c.commit, "branch": c.branch, "into": c.into, "draft": c.draft,
            "by": some(&c.by), "title": c.title, "url": c.url, "merged": some(&c.merged) }),
        Fact::Check(c) => json!({ "kind": "check", "repo": c.repo, "commit": c.commit, "name": c.name, "suite": c.suite, "run": c.run, "outcome": c.outcome.word(), "detail": some(&c.detail), "url": c.url }),
        Fact::Review(r) => json!({ "kind": "review", "repo": r.repo, "number": r.number, "review": r.id, "verdict": r.verdict.word(), "commit": some(&r.commit), "by": some(&r.by), "url": r.url }),
        Fact::Branch(b) => json!({ "kind": "branch", "repo": b.repo, "branch": b.branch, "from": some(&b.from), "to": some(&b.to), "by": some(&b.by) }),
    };
    v["time"] = json!(when(f.time()));
    v
}

fn one_line(f: &Fact) -> String {
    let short = |c: &str| c.get(..12).unwrap_or("nothing").to_string();
    let by = |who: &str| if who.is_empty() { String::new() } else { format!("  by {who}") };
    let said = match f {
        Fact::Repo { repo, followed, .. } => format!("{repo}  {}", if *followed { "is followed" } else { "is no longer followed" }),
        Fact::Change(Change { repo, number, did, commit, branch, into, draft, by: who, title, url, .. }) => {
            format!("{repo}#{number}  {}{}  {}  {branch} -> {into}{}  {title}  {url}", did.word(), if *draft { ", a draft" } else { "" }, short(commit), by(who))
        }
        Fact::Check(c) => format!("{}@{}  {} {}{}  {}", c.repo, short(&c.commit), c.name, c.outcome.word(), if c.detail.is_empty() { String::new() } else { format!(" ({})", c.detail) }, c.url),
        Fact::Review(Review { repo, number, verdict, commit, by: who, url, .. }) => format!("{repo}#{number}  review: {}  {}{}  {url}", verdict.word(), short(commit), by(who)),
        Fact::Branch(b) => format!("{}@{}  {} -> {}{}", b.repo, b.branch, short(&b.from), short(&b.to), by(&b.by)),
    };
    line(&format!("{}  {said}", when(f.time()).map_or("-".to_string(), |t| t[..19].replace('T', " "))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_command_means_and_what_it_cannot() {
        let sha = "ab".repeat(20);
        let a = parse("wait", &["me/it#12"]).unwrap();
        assert_eq!((a.wait_for, a.timeout, a.target), (For::Checks, Some(WAIT_TIMEOUT), ("me/it".into(), "#12".into())));
        let a = parse("wait", &["it@main", "checks", "--timeout", "5", "--commit", &sha.to_uppercase()]).unwrap();
        assert_eq!((a.timeout, a.target.1.as_str(), a.commit), (Some(Duration::from_secs(5)), "main", Some(sha.clone())));
        assert_eq!(parse("wait", &["it#1", "merged"]).unwrap().wait_for, For::Merged);
        assert_eq!(parse("events", &["--follow"]).unwrap().timeout, None);
        assert_eq!(parse("events", &["--follow", "--timeout", "9"]).unwrap().timeout, Some(Duration::from_secs(9)));
        assert!(parse("ls", &[]).is_ok() && parse("ls", &["it", "--json"]).is_ok() && parse("show", &["it@main"]).is_ok());
        for (command, args) in [
            ("ls", vec!["a", "b"]),
            ("ls", vec!["--follow"]),
            ("show", vec!["it"]),
            ("show", vec![]),
            ("wait", vec!["it#1", "closed"]),
            ("wait", vec!["it@main", "merged"]),
            ("wait", vec!["it#1", "review", "--commit", &sha]),
            ("wait", vec!["it#1", "--commit", "abc"]),
            ("events", vec!["x"]),
            ("events", vec!["--after"]),
            ("follow", vec![]),
            ("ls", vec!["--timeout", "0"]),
        ] {
            assert!(parse(command, &args).is_err(), "{command} {args:?}");
        }
    }
}
