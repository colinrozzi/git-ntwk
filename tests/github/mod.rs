//! A GitHub that's in the test: the API's answers, with their ETags, pages and limits, and webhooks, signed. What's in it
//! the test says. Nothing here reaches the real one.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const TOKEN: &str = "a-token-of-the-tests";
pub const SECRET: &str = "a secret of the tests";

/// A commit's id
pub fn sha(n: u8) -> String {
    format!("{n:02x}").repeat(20)
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64
}

fn iso(ms: u64) -> String {
    format!("{}Z", &git_ntwk::when(ms).unwrap()[..19])
}

#[derive(Default)]
pub struct Repo {
    pub pulls: BTreeMap<u64, Value>,
    pub branches: BTreeMap<String, String>,
    pub runs: Vec<Value>,
    pub reviews: BTreeMap<u64, Vec<Value>>,
}

#[derive(Default)]
pub struct World {
    pub repos: BTreeMap<String, Repo>,
    /// each request: its path, and the status it was answered with
    pub asked: Vec<(String, u16)>,
    /// answered instead of anything else, with these headers
    pub refuses: Option<(u16, String)>,
}

pub struct Github {
    pub api: String,
    world: Arc<Mutex<World>>,
}

/// What the API says of a pull request: open, at a commit
pub fn pull(number: u64, commit: u8) -> Value {
    json!({
        "number": number, "state": "open", "title": format!("Change {number}"), "draft": false, "html_url": format!("https://github.com/Me/It/pull/{number}"),
        "updated_at": iso(now()), "merged_at": null, "merge_commit_sha": null, "user": { "login": "someone" },
        "head": { "sha": sha(commit), "ref": format!("work-{number}") }, "base": { "sha": sha(0xee), "ref": "main" }
    })
}

/// A check run: `ends` is its conclusion, or "" while it runs
pub fn run(id: u64, name: &str, commit: u8, ends: &str) -> Value {
    let ended = !ends.is_empty();
    json!({
        "id": id, "name": name, "head_sha": sha(commit), "status": if ended { "completed" } else { "in_progress" }, "conclusion": if ended { json!(ends) } else { Value::Null },
        "started_at": iso(now()), "completed_at": if ended { json!(iso(now())) } else { Value::Null }, "html_url": format!("https://github.com/Me/It/runs/{id}"), "check_suite": { "id": 5 }
    })
}

pub fn review(id: u64, state: &str, commit: u8) -> Value {
    json!({ "id": id, "state": state, "commit_id": sha(commit), "user": { "login": "other" }, "submitted_at": iso(now()), "html_url": "https://github.com/Me/It/pull/1#r" })
}

impl Github {
    /// With one repo, Me/It, whose main is at the commit ee
    pub async fn start() -> Github {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        let mut w = World::default();
        w.repos.insert("me/it".into(), Repo { branches: BTreeMap::from([("main".into(), sha(0xee))]), ..Repo::default() });
        let world = Arc::new(Mutex::new(w));
        let of = world.clone();
        tokio::spawn(async move {
            loop {
                let Ok((conn, _)) = listener.accept().await else { return };
                tokio::spawn(answer(conn, of.clone()));
            }
        });
        Github { api, world }
    }

    pub fn world(&self) -> MutexGuard<'_, World> {
        self.world.lock().unwrap()
    }

    /// Change what's in Me/It, telling no one
    pub fn it<R>(&self, f: impl FnOnce(&mut Repo) -> R) -> R {
        f(self.world().repos.get_mut("me/it").unwrap())
    }

    /// Have a pull request be so, and its branch where it is
    pub fn set(&self, p: &Value) {
        self.it(|r| {
            r.pulls.insert(p["number"].as_u64().unwrap(), p.clone());
            r.branches.insert(p["head"]["ref"].as_str().unwrap().into(), p["head"]["sha"].as_str().unwrap().into());
        });
    }

    /// The requests so far, and those to come from here on
    pub fn take_asked(&self) -> Vec<(String, u16)> {
        std::mem::take(&mut self.world().asked)
    }
}

async fn answer(mut conn: TcpStream, world: Arc<Mutex<World>>) {
    let mut data = Vec::new();
    while !data.windows(4).any(|w| w == b"\r\n\r\n") {
        let mut some = [0; 4096];
        match conn.read(&mut some).await {
            Ok(n) if n > 0 => data.extend_from_slice(&some[..n]),
            _ => return,
        }
    }
    let text = String::from_utf8_lossy(&data).into_owned();
    let header = |name: &str| text.lines().filter_map(|l| l.split_once(": ")).find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.to_string());
    let target = text.split(' ').nth(1).unwrap().to_string();
    let reply = {
        let mut w = world.lock().unwrap();
        let (status, headers, body) = if let Some((status, headers)) = &w.refuses {
            (*status, headers.clone(), String::new())
        } else if !text.starts_with("GET ") || header("authorization") != Some(format!("Bearer {TOKEN}")) || header("user-agent").is_none() {
            (401, String::new(), String::new())
        } else {
            match look_up(&w, &target) {
                None => (404, String::new(), String::new()),
                Some(v) => {
                    let body = v.to_string();
                    let etag = format!("W/\"{}\"", Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect::<String>());
                    let same = header("if-none-match") == Some(etag.clone());
                    (if same { 304 } else { 200 }, format!("ETag: {etag}\r\n"), if same { String::new() } else { body })
                }
            }
        };
        w.asked.push((target, status));
        format!("HTTP/1.1 {status} X\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    };
    let _ = conn.write_all(reply.as_bytes()).await;
}

fn look_up(w: &World, target: &str) -> Option<Value> {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let asks = |name: &str| query.split('&').find_map(|q| q.strip_prefix(name)?.strip_prefix('='));
    let words: Vec<&str> = path.strip_prefix("/repos/")?.split('/').collect();
    let repo = w.repos.get(&words[..2].join("/"))?;
    let page = |all: Vec<Value>| {
        let (n, page): (usize, usize) = (asks("per_page").unwrap_or("30").parse().unwrap(), asks("page").unwrap_or("1").parse().unwrap());
        all.into_iter().skip(n * (page - 1)).take(n).collect::<Vec<_>>()
    };
    Some(match words[2..] {
        [] => json!({ "full_name": "Me/It", "default_branch": "main" }),
        ["pulls"] => {
            let mut all: Vec<Value> = repo.pulls.values().filter(|p| p["state"] == asks("state").unwrap_or("open")).cloned().collect();
            all.sort_by_key(|p| std::cmp::Reverse(p["updated_at"].as_str().unwrap().to_string()));
            json!(page(all))
        }
        ["pulls", n] => repo.pulls.get(&n.parse().ok()?)?.clone(),
        ["pulls", n, "reviews"] => json!(page(repo.reviews.get(&n.parse().ok()?).cloned().unwrap_or_default())),
        ["branches"] => json!(page(repo.branches.iter().map(|(name, sha)| json!({ "name": name, "commit": { "sha": sha } })).collect())),
        ["commits", sha, "check-runs"] => {
            let all: Vec<Value> = repo.runs.iter().filter(|r| r["head_sha"] == sha).cloned().collect();
            json!({ "total_count": all.len(), "check_runs": page(all) })
        }
        _ => return None,
    })
}

// ── webhooks ────────────────────────────────────────────────────────────────

pub fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body);
    format!("sha256={}", mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>())
}

/// Send bytes where webhooks come, and read the answer: its status, or 0 if it closed with none
pub async fn send(to: &str, bytes: &[u8]) -> u16 {
    let mut conn = TcpStream::connect(to).await.unwrap();
    // it may answer, and close, before it has read all of this
    let _ = conn.write_all(bytes).await;
    let mut answer = Vec::new();
    let _ = conn.read_to_end(&mut answer).await;
    String::from_utf8_lossy(&answer).split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0)
}

/// A webhook of Me/It, signed with this
pub async fn webhook_by(secret: &str, to: &str, event: &str, mut body: Value) -> u16 {
    body["repository"] = json!({ "full_name": "Me/It" });
    body["sender"] = json!({ "login": "someone" });
    let body = body.to_string();
    let head = format!("POST /github HTTP/1.1\r\nHost: x\r\nX-GitHub-Event: {event}\r\nx-hub-signature-256: {}\r\nContent-Length: {}\r\n\r\n", sign(secret, body.as_bytes()), body.len());
    send(to, format!("{head}{body}").as_bytes()).await
}

/// A webhook that's taken
pub async fn webhook(to: &str, event: &str, body: Value) {
    assert_eq!(webhook_by(SECRET, to, event, body).await, 200, "{event}");
}

pub fn push(branch: &str, from: u8, to: u8) -> Value {
    json!({ "ref": format!("refs/heads/{branch}"), "before": sha(from), "after": sha(to) })
}
