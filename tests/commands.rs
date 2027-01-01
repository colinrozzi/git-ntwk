//! The commands, as a script runs them: the built binary, a process each, against a `keep` that's one too, or a keeper
//! with the app as nix builds it for one (`nix develop .#test` says where both are). GitHub is in the test
//! (tests/github), and everything they'd share with yours (homes, keys, the peers folder) in a folder of the test's.

mod github;

use std::io::BufRead;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::Duration;

use github::{now, pull, review, run, sha, webhook, Github, SECRET, TOKEN};
use serde_json::{json, Value};

struct World {
    dir: tempfile::TempDir,
}

/// A process that's stopped however the test ends
struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl World {
    fn new() -> World {
        let w = World { dir: tempfile::tempdir().unwrap() };
        for (of, says) in [("git/reconcile/token", TOKEN), ("git/webhooks/secret", SECRET)] {
            std::fs::create_dir_all(w.at(of).parent().unwrap()).unwrap();
            std::fs::write(w.at(of), says).unwrap();
        }
        w
    }

    fn at(&self, p: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(p)
    }

    fn env(&self, mut c: Command) -> Command {
        c.env("GIT_NTWK_HOME", self.at("git")).env("NTWK_KEYS", self.at("keys")).env("NTWK_PEERS", self.at("peers")).env("KEEPER_HOME", self.at("keeper"));
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        c
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_git-ntwk"));
        c.args(args);
        self.env(c)
    }

    /// Run what stays up, until it's listed among the git nodes
    async fn up(&self, mut c: Command) -> Kill {
        let log = std::fs::File::create(self.at("log")).unwrap();
        let k = Kill(c.stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap());
        for _ in 0..600 {
            if std::fs::read_dir(self.at("peers/git")).is_ok_and(|d| d.count() > 0) {
                return k;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("it didn't start: {}", std::fs::read_to_string(self.at("log")).unwrap());
    }

    fn start(&self, args: &[&str]) -> impl std::future::Future<Output = Output> + 'static {
        let c = self.command(args).spawn().unwrap();
        async move { tokio::task::spawn_blocking(move || c.wait_with_output().unwrap()).await.unwrap() }
    }

    /// Run a command that should succeed: its stdout
    async fn ok(&self, args: &[&str]) -> String {
        let o = self.start(args).await;
        assert!(o.status.success(), "{args:?}: {o:?}");
        out(&o)
    }
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).trim().to_string()
}

/// One that ended a while ago: nothing more is to start
fn long_ago(mut run: Value) -> Value {
    run["completed_at"] = json!(format!("{}Z", &git_ntwk::when(now() - 60_000).unwrap()[..19]));
    run
}

/// What an agent does with a pull request of its own, with no request to GitHub
async fn an_agents_day(w: &World, g: &Github, to: &str) {
    let ls = loop {
        let o = w.start(&["ls"]).await;
        // the first look isn't over at once
        if out(&o).contains("#1") {
            break out(&o);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert!(ls.contains("me/it") && ls.contains("Change 1") && ls.contains("checks: none"), "{ls}");
    // until what it asks by itself is over
    let mut n = usize::MAX;
    while n != g.world().asked.len() {
        n = g.world().asked.len();
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    // it waits from before there's anything to see, and for the commit it has just pushed
    let two = sha(2);
    let (passes, fails, merged, reviewed) = (w.start(&["wait", "it#1", "--commit", &two]), w.start(&["wait", "it#2"]), w.start(&["wait", "Me/It#1", "merged", "--json"]), w.start(&["wait", "it#1", "review"]));
    // one that listens, from here on
    let last = w.ok(&["events", "--json"]).await.lines().last().map(|l| serde_json::from_str::<Value>(l).unwrap()["id"].as_str().unwrap().to_string()).unwrap();
    let mut hears = Kill(w.command(&["events", "--follow", "--repo", "it", "--after", &last]).spawn().unwrap());
    let send = async |event: &str, body: Value| webhook(to, event, body).await;
    send("pull_request", json!({ "action": "synchronize", "pull_request": pull(1, 2) })).await;
    send("check_run", json!({ "check_run": run(8, "test", 2, "") })).await;
    send("check_run", json!({ "check_run": long_ago(run(8, "test", 2, "success")) })).await;
    send("pull_request", json!({ "action": "opened", "pull_request": pull(2, 3) })).await;
    send("check_run", json!({ "check_run": run(9, "slow", 3, "") })).await;
    send("check_run", json!({ "check_run": run(10, "lint", 3, "failure") })).await;
    send("pull_request_review", json!({ "review": review(4, "commented", 2), "pull_request": pull(1, 2) })).await;
    let mut done = pull(1, 2);
    (done["state"], done["merged_at"], done["merge_commit_sha"]) = (json!("closed"), done["updated_at"].clone(), json!(sha(5)));
    send("pull_request", json!({ "action": "closed", "pull_request": done })).await;

    let (passes, fails, merged, reviewed) = tokio::join!(passes, fails, merged, reviewed);
    assert!(passes.status.success() && out(&passes).contains("test passed"), "{passes:?}");
    assert_eq!(fails.status.code(), Some(4), "one failed, and the other hasn't ended: {fails:?}");
    assert!(err(&fails).contains("lint failed: https://"), "{fails:?}");
    let merged: Value = serde_json::from_str(&out(&merged)).unwrap();
    assert!(merged[0]["did"] == "merged" && merged[0]["merged"] == json!(sha(5)), "{merged}");
    assert!(reviewed.status.success() && out(&reviewed).contains("review: comment"), "{reviewed:?}");
    let lines = std::io::BufReader::new(hears.0.stdout.take().unwrap()).lines();
    let heard = tokio::task::spawn_blocking(move || lines.take(8).map(Result::unwrap).collect::<Vec<_>>().join("\n")).await.unwrap();
    assert!(heard.contains("me/it#1  revised") && heard.contains("me/it#1  merged"), "{heard}");
    assert_eq!(g.world().asked.len(), n, "none of it asked GitHub");

    let (show, all, not, unknown) = tokio::join!(w.ok(&["show", "it#2"]), w.ok(&["events", "--json"]), w.start(&["show", "other#1"]), w.start(&["show", "it#99"]));
    assert!(show.contains("lint failed") && show.contains("slow started") && show.contains("Change 2"), "{show}");
    assert!(all.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()).any(|e| e["kind"] == "review" && e["verdict"] == "comment" && e["id"].as_str().unwrap().len() == 64), "{all}");
    assert!(not.status.code() == Some(1) && err(&not).contains("isn't followed: there's me/it"), "{not:?}");
    assert!(unknown.status.code() == Some(1) && err(&unknown).contains("nothing is known"), "{unknown:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_waits_without_asking_github() {
    let (w, g) = (World::new(), Github::start().await);
    g.set(&pull(1, 1));
    let (alone, asked_wrongly) = tokio::join!(w.start(&["wait", "me/it#1"]), w.start(&["keep", "--webhooks", "127.0.0.1:1"]));
    assert_eq!((alone.status.code(), asked_wrongly.status.code()), (Some(3), Some(2)), "{alone:?}");
    let to = ntwk_syncer::free_address().unwrap();
    let _k = w.up(w.command(&["keep", "--repos", "Me/It", "--webhooks", &to, "--every", "1h", "--api", &g.api])).await;
    an_agents_day(&w, &g, &to).await;
}

/// With no webhooks, and main somewhere else by the next look
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_waits_for_mains_checks_after_a_merge() {
    let (w, g) = (World::new(), Github::start().await);
    (1..=2).for_each(|n| g.set(&pull(n, n as u8)));
    let _k = w.up(w.command(&["keep", "--repos", "Me/It", "--every", "2s", "--api", &g.api])).await;
    while !out(&w.start(&["ls"]).await).contains("#2") {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let wait = |commit: u8| tokio::spawn(w.start(&["wait", "it@main", "--commit", &sha(commit), "--timeout", "30"]));
    let (passes, fails) = (wait(5), wait(6));
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!passes.is_finished() && !fails.is_finished(), "nothing is known of either yet");
    g.it(|r| {
        for (n, commit) in [(1, 5), (2, 6)] {
            let mut p = pull(n, n as u8);
            (p["state"], p["merged_at"], p["merge_commit_sha"]) = (json!("closed"), p["updated_at"].clone(), json!(sha(commit)));
            r.pulls.insert(n, p);
        }
        r.branches = [("main".to_string(), sha(7))].into();
        r.runs = vec![long_ago(run(8, "test", 5, "success")), long_ago(run(9, "test", 6, "failure"))];
    });
    let (passes, fails) = (passes.await.unwrap(), fails.await.unwrap());
    assert!(passes.status.success() && out(&passes).contains("test passed"), "{passes:?}");
    assert_eq!(fails.status.code(), Some(4), "{fails:?}");
    assert!(err(&fails).contains("test failed: https://"), "{fails:?}");
}

/// examples/keep.toml, but for where things are: what deploying it is, but for GitHub
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_under_a_keeper() {
    let (w, g) = (World::new(), Github::start().await);
    g.set(&pull(1, 1));
    let env = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("no ${name}: run the tests in nix develop .#test"));
    let [sync, to] = [(); 2].map(|_| ntwk_syncer::free_address().unwrap());
    let mut list = include_str!("../examples/keep.toml").to_string();
    for (from, with) in [
        ("~/.local/share/keeper/packages/git/git-app.wasm\"", format!("{}/git-app.wasm\"", env("GIT_APP"))),
        ("~/.local/share/git-ntwk\"", format!("{}\"", w.at("git").display())),
        ("127.0.0.1:7806", sync),
        ("\"colinrozzi/ntwk colinrozzi/git-ntwk\"", "\"me/it\"".into()),
        ("\"5m\", \"\"]", format!("\"1h\", \"{}\"]", g.api)),
        ("\"api.github.com\"", "\"127.0.0.1\"".into()),
    ] {
        assert_eq!(list.matches(from).count(), 1, "{from}");
        list = list.replace(from, &with);
    }
    // where webhooks come: in setup's arguments, and what it may listen on
    assert_eq!(list.matches("\"127.0.0.1:7807\"").count(), 2);
    list = list.replace("127.0.0.1:7807", &to);
    assert!(!list.lines().any(|l| !l.starts_with('#') && l.contains('~')), "nothing of yours: {list}");
    std::fs::write(w.at("keep.toml"), list).unwrap();
    let mut c = Command::new(env("KEEPER"));
    c.arg("run").arg("--list").arg(w.at("keep.toml"));
    let _k = w.up(w.env(c)).await;
    an_agents_day(&w, &g, &to).await;
}

/// A machine of someone else's, that has the ntwk by its id and nothing of GitHub's
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn someone_else_follows_it_by_its_id() {
    let (mine, theirs, g) = (World::new(), World::new(), Github::start().await);
    g.set(&pull(1, 1));
    let _mine = mine.up(mine.command(&["keep", "--repos", "me/it", "--every", "1h", "--api", &g.api])).await;
    let address = std::fs::read_dir(mine.at("peers/git")).unwrap().next().unwrap().unwrap();
    let ntwk = loop {
        let o = mine.start(&["ls", "--json"]).await;
        if out(&o).contains("\"change\"") {
            let ls: Value = serde_json::from_str(&out(&o)).unwrap();
            assert_eq!((&ls["repos"][0]["repo"], &ls["repos"][0]["facts"][0]["kind"]), (&json!("me/it"), &json!("repo")));
            break ls["id"].as_str().unwrap().to_string();
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    // the log says which is the key and which is the ntwk
    let log = std::fs::read_to_string(mine.at("log")).unwrap();
    assert!(log.contains(&format!("git-core: writing the git ntwk {ntwk} of ")), "{log}");
    let key = log.lines().filter(|l| l.contains("git-core: syncing on ")).find_map(|l| l.split(" with the key ").nth(1)).unwrap_or_else(|| panic!("{log}"));
    let key = key.split_whitespace().next().unwrap();
    let _theirs = theirs.up(theirs.command(&["keep"])).await;
    // as through a tunnel
    std::fs::copy(address.path(), theirs.at("peers/git/mine")).unwrap();
    let ls: Value = serde_json::from_str(&mine.ok(&["ls", "--json"]).await).unwrap();
    let writer = ls["author"].as_str().unwrap();
    for (w, key, whose) in [(&mine, key, "your nodes'"), (&theirs, key, "another node's"), (&mine, writer, ntwk.as_str())] {
        let o = w.start(&["follow", key]).await;
        assert!(o.status.code() == Some(1) && err(&o).contains("is a key") && err(&o).contains(whose), "{o:?}");
    }
    theirs.ok(&["follow", &ntwk]).await;
    assert!(theirs.ok(&["ls"]).await.contains("Change 1"));
}
