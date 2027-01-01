//! The app, with a GitHub that's in the test (tests/github): what its webhooks tell and what its API answers become a
//! ntwk, and another node reads it.

mod github;

use std::path::Path;
use std::time::Duration;

use git_facts::{Change, Did, Fact, Outcome, Verdict};
use git_ntwk::{App, Event, Options, Tells};
use github::{pull, push, review, run, send, sha, sign, webhook, webhook_by, Github, SECRET, TOKEN};
use serde_json::{json, Value};

/// A home of the test's, with keys that are its person's
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Home {
        let h = Home(tempfile::tempdir().unwrap());
        for (of, says) in [("reconcile/token", TOKEN), ("webhooks/secret", SECRET)] {
            std::fs::create_dir_all(h.at(of).parent().unwrap()).unwrap();
            std::fs::write(h.at(of), format!("{says}\n")).unwrap();
        }
        h
    }

    fn at(&self, p: &str) -> std::path::PathBuf {
        self.0.path().join(p)
    }

    fn options(&self, keys: &Path) -> Options {
        Options { keys: keys.into(), peers_dir: None, ..Options::new(self.at(""), ntwk_syncer::free_address().unwrap()) }
    }

    /// The node that tells of Me/It, looking this often, and where its webhooks come
    async fn tells(&self, g: &Github, every: &str) -> (App, String) {
        let webhooks = ntwk_syncer::free_address().unwrap();
        let tells = Tells { repos: "Me/It".into(), webhooks: webhooks.clone(), every: every.into(), api: g.api.clone() };
        (App::run(Options { tells, ..self.options(&self.at("keys")) }).await.unwrap(), webhooks)
    }
}

/// Ask until it's so
async fn until<T>(what: &str, mut f: impl AsyncFnMut() -> Option<T>) -> T {
    for _ in 0..600 {
        if let Some(t) = f().await {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("not in 30 s: {what}");
}

async fn about(app: &App, what: &str) -> Vec<Fact> {
    app.about("", "me/it", what).await.unwrap()
}

async fn change(app: &App, n: u64) -> Option<Change> {
    about(app, &format!("#{n}")).await.into_iter().find_map(|f| if let Fact::Change(c) = f { Some(c) } else { None })
}

/// Until a change is as it should be
async fn until_change(app: &App, n: u64, is: impl Fn(&Change) -> bool) -> Change {
    until(&format!("#{n}"), async || change(app, n).await.filter(|c| is(c))).await
}

async fn head(app: &App, branch: &str) -> Option<String> {
    about(app, branch).await.into_iter().find_map(|f| if let Fact::Branch(b) = f { Some(b.to) } else { None }).filter(|to| !to.is_empty())
}

async fn events(app: &App) -> Vec<Event> {
    let mut all: Vec<Event> = Vec::new();
    loop {
        let page = app.events("", all.last().map_or("", |e| e.id.as_str())).await.unwrap();
        if page.is_empty() {
            return all;
        }
        all.extend(page);
    }
}

/// Until the first look is over: main is known, and nothing more is asked
async fn looked(g: &Github, app: &App) {
    until("main", async || head(app, "main").await).await;
    quiet(g).await;
}

async fn quiet(g: &Github) {
    let mut n = usize::MAX;
    until("no more requests", async || {
        let m = g.world().asked.len();
        let same = n == m;
        n = m;
        tokio::time::sleep(Duration::from_millis(400)).await;
        same.then_some(())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_webhooks_tell_is_on_another_node_at_once_and_only_what_is_signed() {
    let (g, h, other) = (Github::start().await, Home::new(), Home::new());
    // one look, and then none for the rest of the test
    let (app, to) = h.tells(&g, "1h").await;
    looked(&g, &app).await;
    // someone else's node, which has only been told the ntwk's id
    let reader = App::run(other.options(&other.at("keys"))).await.unwrap();
    assert_ne!(reader.key(), app.key());
    let id = app.ntwks().await.unwrap()[0].id.clone();
    reader.follow(&id).await.unwrap();
    reader.add_peer(app.listen()).await.unwrap();
    until("the ntwk", async || reader.ntwks().await.unwrap().iter().any(|n| n.here && n.repos == ["me/it"]).then_some(())).await;

    let asked = g.world().asked.len();
    webhook(&to, "ping", json!({ "zen": "x" })).await;
    webhook(&to, "pull_request", json!({ "action": "opened", "pull_request": pull(1, 1) })).await;
    let c = until_change(&reader, 1, |_| true).await;
    assert_eq!((c.did, c.commit, c.branch.as_str(), c.by.as_str()), (Did::Proposed, sha(1), "work-1", "someone"));
    webhook(&to, "check_run", json!({ "action": "created", "check_run": run(9, "test", 1, "") })).await;
    webhook(&to, "check_run", json!({ "action": "completed", "check_run": run(9, "test", 1, "failure") })).await;
    webhook(&to, "pull_request_review", json!({ "action": "submitted", "review": review(3, "changes_requested", 1), "pull_request": pull(1, 1) })).await;
    webhook(&to, "push", push("main", 0xee, 2)).await;
    until("main moved", async || head(&reader, "main").await.filter(|h| *h == sha(2))).await;
    let facts = about(&reader, "#1").await;
    assert!(facts.iter().any(|f| matches!(f, Fact::Check(c) if c.outcome == Outcome::Failed && c.name == "test")), "{facts:?}");
    assert!(facts.iter().any(|f| matches!(f, Fact::Review(r) if r.verdict == Verdict::Change && r.by == "other")), "{facts:?}");
    assert_eq!(g.world().asked.len(), asked, "no one asked GitHub");

    // the same again writes nothing
    let n = events(&app).await.len();
    webhook(&to, "check_run", json!({ "action": "completed", "check_run": run(9, "test", 1, "failure") })).await;
    webhook(&to, "push", push("main", 0xee, 2)).await;

    // nor does what isn't GitHub's word
    let opened = || json!({ "action": "opened", "pull_request": pull(66, 6) });
    assert_eq!(webhook_by("a guess", &to, "pull_request", opened()).await, 401);
    let body = json!({ "repository": { "full_name": "me/it" }, "pull_request": pull(66, 6) }).to_string();
    let head = |more: &str, length: usize| format!("POST / HTTP/1.1\r\nX-GitHub-Event: pull_request\r\n{more}Content-Length: {length}\r\n\r\n");
    assert_eq!(send(&to, format!("{}{body}", head("", body.len())).as_bytes()).await, 401, "not signed");
    let signed = format!("X-Hub-Signature-256: {}\r\n", sign(SECRET, body.as_bytes()));
    assert_eq!(send(&to, format!("{}{}", head(&signed, body.len()), body.replace("66", "67")).as_bytes()).await, 401, "changed on the way");
    assert_eq!(send(&to, format!("{}{body}", head(&signed, 5_000_000)).as_bytes()).await, 413);
    assert_eq!(send(&to, b"GET / HTTP/1.1\r\n\r\n").await, 405);
    assert_eq!(send(&to, b"POST / HTTP/1.1\r\n\r\n").await, 411);
    assert_eq!(send(&to, b"hello\r\n\r\n").await, 400);
    assert_eq!(send(&to, &[b'x'; 20_000]).await, 413);
    let garbled = format!("{}[]", head(&format!("X-Hub-Signature-256: {}\r\n", sign(SECRET, b"[]")), 2));
    assert_eq!(send(&to, garbled.as_bytes()).await, 400, "signed, and no webhook");
    assert_eq!(events(&app).await.len(), n);
    // and it goes on
    webhook(&to, "pull_request", json!({ "action": "opened", "pull_request": pull(2, 7) })).await;
    until_change(&reader, 2, |c| c.commit == sha(7)).await;
    // both have the same, in the same order
    assert_eq!(events(&app).await, events(&reader).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_no_webhook_told_is_found_by_asking_and_costs_little_while_nothing_changes() {
    let (g, h) = (Github::start().await, Home::new());
    let mut old = pull(1, 1);
    (old["state"], old["merged_at"], old["updated_at"]) = (json!("closed"), json!("2020-01-01T00:00:00Z"), json!("2020-01-01T00:00:00Z"));
    old["merge_commit_sha"] = json!(sha(8));
    g.it(|r| r.pulls.insert(1, old));
    g.set(&pull(2, 2));
    g.it(|r| {
        r.runs = vec![run(9, "test", 2, ""), run(10, "main's", 0xee, "success")];
        r.reviews.insert(2, vec![review(3, "COMMENTED", 2)]);
    });
    let (app, _) = h.tells(&g, "2s").await;
    // what's so when it starts
    until("a check, and a review", async || (about(&app, "#2").await.len() == 3).then_some(())).await;
    until("main's check", async || (about(&app, "main").await.len() == 2).then_some(())).await;
    assert_eq!(change(&app, 1).await, None, "what ended before isn't told");

    // nothing changes: every answer is a 304, which doesn't count towards the limit
    quiet_rounds(&g, 2).await;
    let n = events(&app).await.len();
    let asked = g.take_asked();
    assert!(!asked.iter().any(|(p, _)| p.contains(&sha(8))), "what was merged long ago isn't asked about: {asked:?}");
    quiet_rounds(&g, 2).await;
    let asked = g.take_asked();
    assert!(asked.len() > 8 && asked.iter().all(|(_, status)| *status == 304), "{asked:?}");
    assert_eq!(events(&app).await.len(), n);

    // no webhook tells of any of this
    let mut merged = pull(2, 4);
    (merged["state"], merged["merged_at"], merged["merge_commit_sha"]) = (json!("closed"), merged["updated_at"].clone(), json!(sha(5)));
    g.it(|r| {
        r.pulls.insert(2, merged);
        r.branches = [("main".to_string(), sha(5)), ("other".to_string(), sha(6))].into();
        r.runs[0] = run(9, "test", 2, "cancelled");
    });
    g.set(&pull(3, 3));
    let c = until_change(&app, 2, |c| c.did == Did::Merged).await;
    assert_eq!((c.merged, c.commit), (sha(5), sha(4)));
    until_change(&app, 3, |c| c.did == Did::Proposed).await;
    until("a check of a commit nothing is at now", async || about(&app, &sha(2)).await.iter().any(|f| matches!(f, Fact::Check(c) if c.outcome == Outcome::Failed && c.detail == "cancelled")).then_some(())).await;
    until("branches", async || (head(&app, "main").await == Some(sha(5)) && head(&app, "other").await == Some(sha(6)) && head(&app, "work-2").await.is_none()).then_some(())).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_merge_commits_checks_are_found_when_main_has_moved_on_before_the_next_look() {
    let (g, h) = (Github::start().await, Home::new());
    g.set(&pull(1, 1));
    let (app, _) = h.tells(&g, "2s").await;
    until_change(&app, 1, |_| true).await;
    until("main", async || head(&app, "main").await).await;
    // all at once: no look sees main at 5, or its check running
    let mut merged = pull(1, 1);
    (merged["state"], merged["merged_at"], merged["merge_commit_sha"]) = (json!("closed"), merged["updated_at"].clone(), json!(sha(5)));
    g.it(|r| {
        r.pulls.insert(1, merged);
        r.branches = [("main".to_string(), sha(6))].into();
        r.runs = vec![run(9, "test", 5, "success")];
    });
    until("the merge commit's check", async || about(&app, &sha(5)).await.iter().any(|f| matches!(f, Fact::Check(c) if c.outcome == Outcome::Passed)).then_some(())).await;
    let moves: Vec<_> = events(&app).await.into_iter().filter_map(|e| if let Some(Fact::Branch(b)) = e.fact { Some(b.to) } else { None }).collect();
    assert!(!moves.contains(&sha(5)), "main was never seen there: {moves:?}");
}

/// Wait for this many whole looks at the repo
async fn quiet_rounds(g: &Github, n: usize) {
    let looks = || g.world().asked.iter().filter(|(p, _)| p == "/repos/me/it").count();
    let from = looks();
    until("looks", async || (looks() > from + n).then_some(())).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn github_is_right_about_github() {
    let (g, h) = (Github::start().await, Home::new());
    let (app, to) = h.tells(&g, "1h").await;
    looked(&g, &app).await;
    // main moved twice, and the webhook of the first time was lost: it's asked about soon, not in an hour
    g.it(|r| r.branches.insert("main".into(), sha(3)));
    webhook(&to, "push", push("main", 2, 3)).await;
    assert_eq!(head(&app, "main").await, Some(sha(0xee)), "how it got to 2 isn't known, so it isn't said to have been there");
    until("main as GitHub has it", async || head(&app, "main").await.filter(|h| *h == sha(3))).await;
    let moves: Vec<_> = events(&app).await.into_iter().filter_map(|e| if let Some(Fact::Branch(b)) = e.fact { Some((b.from, b.to)) } else { None }).collect();
    assert_eq!(moves, [(String::new(), sha(0xee)), (sha(0xee), sha(3))]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_waits_when_github_says_to_and_goes_on_where_it_was() {
    let (g, h) = (Github::start().await, Home::new());
    g.set(&pull(1, 1));
    g.world().refuses = Some((403, format!("X-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: {}\r\n", github::now() / 1000 - 9)));
    let (app, to) = h.tells(&g, "1h").await;
    until("a request", async || (!g.world().asked.is_empty()).then_some(())).await;
    // webhooks are taken meanwhile
    webhook(&to, "pull_request", json!({ "action": "opened", "pull_request": pull(2, 2) })).await;
    assert!(change(&app, 2).await.is_some());
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(g.world().asked.len(), 1, "asked once, and told to wait, if until a time that has passed by this clock");
    g.world().refuses = Some((429, "Retry-After: 1\r\n".into()));
    until("asked again", async || (g.world().asked.len() == 2).then_some(())).await;
    g.world().refuses = None;
    until_change(&app, 1, |c| c.commit == sha(1)).await;
    assert_eq!(g.world().asked[2].0, "/repos/me/it", "the one it was refused");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn more_than_a_page() {
    let (g, h) = (Github::start().await, Home::new());
    g.it(|r| r.branches.extend((0..230).map(|n| (format!("b{n:03}"), sha(7)))));
    (1..=120).for_each(|n| g.set(&pull(n, 1)));
    let (app, _) = h.tells(&g, "1h").await;
    until("the last branch", async || head(&app, "work-99").await).await;
    let live = app.live("", "me/it").await.unwrap();
    let n = |is: fn(&Fact) -> bool| live.iter().filter(|f| is(f)).count();
    assert_eq!((n(|f| matches!(f, Fact::Change(_))), n(|f| matches!(f, Fact::Branch(_)))), (120, 351));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_goes_on_with_the_same_ntwk_when_its_started_again_or_a_part_of_it_ends() {
    let (g, h) = (Github::start().await, Home::new());
    g.set(&pull(1, 1));
    let (app, _) = h.tells(&g, "1h").await;
    until_change(&app, 1, |_| true).await;
    looked(&g, &app).await;
    let (id, before) = (app.ntwks().await.unwrap()[0].id.clone(), events(&app).await);
    drop(app);
    // while it was down
    g.set(&pull(1, 2));
    let (app, to) = until("its home is free", async || {
        let webhooks = ntwk_syncer::free_address().unwrap();
        let tells = Tells { repos: "me/it".into(), webhooks: webhooks.clone(), every: "1h".into(), api: g.api.clone() };
        Some((App::run(Options { tells, ..h.options(&h.at("keys")) }).await.ok()?, webhooks))
    })
    .await;
    let c = until_change(&app, 1, |c| c.commit == sha(2)).await;
    assert_eq!(c.did, Did::Revised);
    // its branch had only just moved when that was asked, so GitHub is asked again
    until("its branch", async || head(&app, "work-1").await.filter(|h| *h == sha(2))).await;
    quiet(&g).await;
    let after = events(&app).await;
    assert_eq!(after[..before.len()], before);
    assert_eq!(after.len(), before.len() + 2, "the change, and its branch: {:?}", &after[before.len()..]);
    assert!(app.ntwks().await.unwrap().len() == 1 && app.ntwks().await.unwrap()[0].id == id);

    // its core ends: there's another, and webhooks reach that
    let (core, _) = app.core().await.unwrap();
    app.runtime().stop(core).await.unwrap();
    until("another core", async || app.core().await.ok().filter(|(id, _)| *id != core)).await;
    until("webhooks", async || {
        let body = json!({ "action": "synchronize", "pull_request": pull(1, 3), "repository": { "full_name": "Me/It" } }).to_string();
        let head = format!("POST / HTTP/1.1\r\nX-GitHub-Event: pull_request\r\nX-Hub-Signature-256: {}\r\nContent-Length: {}\r\n\r\n", sign(SECRET, body.as_bytes()), body.len());
        tokio::net::TcpStream::connect(&to).await.ok()?;
        (send(&to, format!("{head}{body}").as_bytes()).await == 200).then_some(())
    })
    .await;
    until_change(&app, 1, |c| c.commit == sha(3)).await;
    assert_eq!(app.ntwks().await.unwrap()[0].id, id);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_says_what_it_lacks_and_leaves_a_repo_its_told_to() {
    let (g, h) = (Github::start().await, Home::new());
    g.world().repos.insert("me/other".into(), Default::default());
    let run = async |repos: &str, every: &str| {
        let tells = Tells { repos: repos.into(), webhooks: String::new(), every: every.into(), api: g.api.clone() };
        App::run(Options { tells, ..h.options(&h.at("keys")) }).await
    };
    let fails = async |repos: &str, every: &str| run(repos, every).await.err().unwrap();
    assert!(fails("it", "").await.contains("owner/name"));
    assert!(fails("me/it", "soon").await.contains("as in 5m"));
    std::fs::write(h.at("reconcile/token"), " \n").unwrap();
    assert!(fails("me/it", "").await.contains("token"));
    std::fs::write(h.at("reconcile/token"), TOKEN).unwrap();
    let repos = async |app: &App| app.ntwks().await.unwrap()[0].repos.clone();
    let app = until("its home is free", async || run("me/it Me/Other", "1h").await.ok()).await;
    assert_eq!(repos(&app).await, ["me/it", "me/other"]);
    drop(app);
    let app = until("its home is free", async || run("me/it", "1h").await.ok()).await;
    assert_eq!(repos(&app).await, ["me/it"]);
    assert!(app.live("", "me/other").await.unwrap_err().contains("isn't followed"));
    let _: Value = json!(app.status().await.unwrap());
}
