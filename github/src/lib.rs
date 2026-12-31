//! What GitHub says, as a git ntwk's facts: what its webhooks tell, and what its API answers. Only here is anything
//! known of GitHub's words. No I/O.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use git_facts::{is_repo, Branch, Change, Check, Did, Fact, Outcome, Review, Verdict};
use hmac::{Hmac, Mac};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use sha2::Sha256;

/// Where GitHub's API is
pub const API: &str = "https://api.github.com";
/// The most a page of the API's has: a page with as many may not be the last
pub const PAGE: usize = 100;

/// Whether a webhook's body was signed with this secret: `header` is its `X-Hub-Signature-256`. It takes as long
/// whatever is wrong with it
pub fn signed(secret: &[u8], body: &[u8], header: &str) -> bool {
    let Some(theirs) = header.strip_prefix("sha256=").and_then(unhex) else { return false };
    // an empty secret is no secret: anyone could sign with it
    if secret.is_empty() {
        return false;
    }
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret) else { return false };
    mac.update(body);
    mac.verify_slice(&theirs).is_ok()
}

fn unhex(h: &str) -> Option<Vec<u8>> {
    if !h.len().is_multiple_of(2) {
        return None;
    }
    let n = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    h.as_bytes().chunks(2).map(|p| Some(n(p[0])? << 4 | n(p[1])?)).collect()
}

/// `2026-12-31T06:05:24Z` in ms since 1970. GitHub's times are all UTC, to the second or finer
pub fn time(x: &str) -> Option<u64> {
    let n = |from: usize, to: usize| x.get(from..to)?.parse::<u64>().ok();
    let (year, month, day) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let (h, m, s) = (n(11, 13)?, n(14, 16)?, n(17, 19)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) || !x.ends_with('Z') {
        return None;
    }
    // days since 1970, in years that start in March
    let (y, mp) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * mp + 2) / 5 + day - 1 - 719_468;
    Some((days * 86_400 + h * 3600 + m * 60 + s) * 1000)
}

// ── GitHub's JSON: what's read of it ────────────────────────────────────────

#[derive(Deserialize)]
struct User {
    login: String,
}

#[derive(Deserialize)]
struct Ref {
    sha: String,
    #[serde(rename = "ref")]
    name: String,
}

#[derive(Deserialize)]
struct Pull {
    number: u64,
    state: String,
    title: String,
    #[serde(default)]
    draft: bool,
    html_url: String,
    updated_at: String,
    merged_at: Option<String>,
    merge_commit_sha: Option<String>,
    /// none: their account is gone
    user: Option<User>,
    head: Ref,
    base: Ref,
}

#[derive(Deserialize)]
struct Suite {
    id: u64,
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    name: String,
    head_sha: String,
    status: String,
    conclusion: Option<String>,
    started_at: Option<String>,
    completed_at: Option<String>,
    html_url: Option<String>,
    check_suite: Option<Suite>,
}

#[derive(Deserialize)]
struct Runs {
    check_runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Reviewed {
    id: u64,
    state: String,
    commit_id: Option<String>,
    user: Option<User>,
    submitted_at: Option<String>,
    html_url: Option<String>,
}

#[derive(Deserialize)]
struct Repo {
    full_name: String,
}

#[derive(Deserialize)]
struct Default {
    default_branch: String,
}

#[derive(Deserialize)]
struct Tip {
    sha: String,
}

#[derive(Deserialize)]
struct Listed {
    name: String,
    commit: Tip,
}

#[derive(Deserialize)]
struct PullTold {
    repository: Repo,
    pull_request: Pull,
}

#[derive(Deserialize)]
struct ReviewTold {
    repository: Repo,
    pull_request: Pull,
    review: Reviewed,
}

#[derive(Deserialize)]
struct RunTold {
    repository: Repo,
    check_run: Run,
}

#[derive(Deserialize)]
struct Pushed {
    repository: Repo,
    #[serde(rename = "ref")]
    name: String,
    before: String,
    after: String,
    sender: Option<User>,
}

fn json<T: DeserializeOwned>(what: &str, body: &[u8]) -> Result<T, String> {
    serde_json::from_slice(body).map_err(|e| format!("GitHub's {what}: {e}"))
}

fn login(u: Option<User>) -> String {
    u.map(|u| u.login).unwrap_or_default()
}

/// A repo as facts name it, in lower case: GitHub takes either
fn named(r: Repo) -> Result<String, String> {
    Some(r.full_name.to_ascii_lowercase()).filter(|r| is_repo(r)).ok_or_else(|| "a repo with a name that isn't one".to_string())
}

// ── as facts ────────────────────────────────────────────────────────────────

fn change(repo: &str, p: Pull) -> Change {
    let merged = p.merged_at.is_some();
    Change {
        repo: repo.to_string(),
        number: p.number,
        did: match (merged, p.state.as_str()) {
            (true, _) => Did::Merged,
            (_, "open") => Did::Proposed,
            _ => Did::Abandoned,
        },
        time: time(&p.updated_at).unwrap_or(0),
        commit: p.head.sha,
        branch: p.head.name,
        into: p.base.name,
        draft: p.draft,
        by: login(p.user),
        title: p.title,
        url: p.html_url,
        // while it's open, that's a merge GitHub only tried
        merged: p.merge_commit_sha.filter(|_| merged).unwrap_or_default(),
    }
}

fn check(repo: &str, r: Run) -> Check {
    let conclusion = r.conclusion.unwrap_or_default();
    let (outcome, detail) = match (r.status.as_str(), conclusion.as_str()) {
        ("completed", "success") => (Outcome::Passed, ""),
        ("completed", "neutral" | "skipped") => (Outcome::Passed, conclusion.as_str()),
        ("completed", "failure") => (Outcome::Failed, ""),
        // cancelled, timed_out, action_required, ...: it didn't pass
        ("completed", other) => (Outcome::Failed, other),
        // queued, in_progress, waiting, ...
        _ => (Outcome::Started, ""),
    };
    let at = if outcome == Outcome::Started { r.started_at } else { r.completed_at.or(r.started_at) };
    Check {
        repo: repo.to_string(),
        commit: r.head_sha,
        name: r.name,
        suite: r.check_suite.map_or(0, |s| s.id),
        run: r.id,
        outcome,
        detail: detail.to_string(),
        time: at.and_then(|t| time(&t)).unwrap_or(0),
        url: r.html_url.unwrap_or_default(),
    }
}

/// None: it isn't submitted, and only its author sees it
fn review(repo: &str, number: u64, r: Reviewed) -> Option<Review> {
    Some(Review {
        repo: repo.to_string(),
        number,
        id: r.id,
        // the API shouts them, and webhooks don't
        verdict: match r.state.to_ascii_lowercase().as_str() {
            "approved" => Verdict::Accept,
            "changes_requested" => Verdict::Change,
            "commented" => Verdict::Comment,
            "dismissed" => Verdict::Withdrawn,
            _ => return None,
        },
        commit: r.commit_id.unwrap_or_default(),
        by: login(r.user),
        time: r.submitted_at.and_then(|t| time(&t)).unwrap_or(0),
        url: r.html_url.unwrap_or_default(),
    })
}

// ── what it tells, and what it answers ──────────────────────────────────────

/// What a webhook tells, by its `X-GitHub-Event`: nothing, if it's of a kind that's not followed. `now` is the time it
/// came, for a push, which says none
pub fn webhook(event: &str, body: &[u8], now: u64) -> Result<Vec<Fact>, String> {
    Ok(match event {
        "pull_request" => {
            let t: PullTold = json(event, body)?;
            [Fact::Change(change(&named(t.repository)?, t.pull_request))].into()
        }
        "pull_request_review" => {
            let t: ReviewTold = json(event, body)?;
            let (repo, number) = (named(t.repository)?, t.pull_request.number);
            let review = review(&repo, number, t.review).map(Fact::Review);
            // the change first, if it wasn't known
            [Fact::Change(change(&repo, t.pull_request))].into_iter().chain(review).collect()
        }
        "check_run" => {
            let t: RunTold = json(event, body)?;
            [Fact::Check(check(&named(t.repository)?, t.check_run))].into()
        }
        "push" => {
            let t: Pushed = json(event, body)?;
            let commit = |sha: String| if sha.bytes().all(|b| b == b'0') { String::new() } else { sha };
            match t.name.strip_prefix("refs/heads/") {
                Some(branch) => [Fact::Branch(Branch { repo: named(t.repository)?, branch: branch.to_string(), from: commit(t.before), to: commit(t.after), by: login(t.sender), time: now })].into(),
                // a tag
                None => Vec::new(),
            }
        }
        _ => Vec::new(),
    })
}

/// `GET /repos/<repo>`: its default branch
pub fn default_branch(body: &[u8]) -> Result<String, String> {
    json::<Default>("repo", body).map(|d| d.default_branch)
}

/// `GET /repos/<repo>/pulls`
pub fn pulls(repo: &str, body: &[u8]) -> Result<Vec<Change>, String> {
    Ok(json::<Vec<Pull>>("pulls", body)?.into_iter().map(|p| change(repo, p)).collect())
}

/// `GET /repos/<repo>/pulls/<number>`
pub fn pull(repo: &str, body: &[u8]) -> Result<Change, String> {
    json("pull", body).map(|p| change(repo, p))
}

/// `GET /repos/<repo>/branches`: each one's name, and the commit it's at
pub fn branches(body: &[u8]) -> Result<Vec<(String, String)>, String> {
    Ok(json::<Vec<Listed>>("branches", body)?.into_iter().map(|b| (b.name, b.commit.sha)).collect())
}

/// `GET /repos/<repo>/commits/<commit>/check-runs`
pub fn check_runs(repo: &str, body: &[u8]) -> Result<Vec<Check>, String> {
    Ok(json::<Runs>("check runs", body)?.check_runs.into_iter().map(|r| check(repo, r)).collect())
}

/// `GET /repos/<repo>/pulls/<number>/reviews`: how many it has, and what those that are submitted say
pub fn reviews(repo: &str, number: u64, body: &[u8]) -> Result<(usize, Vec<Review>), String> {
    let all: Vec<Reviewed> = json("reviews", body)?;
    Ok((all.len(), all.into_iter().filter_map(|r| review(repo, number, r)).collect()))
}

#[cfg(test)]
mod tests;
