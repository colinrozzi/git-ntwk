use super::*;
use serde_json::{json, Value};

fn sha(n: u8) -> String {
    format!("{n:02x}").repeat(20)
}

fn a_pull(state: &str, merged: Value) -> Value {
    json!({
        "number": 7, "state": state, "title": "A title", "draft": false, "html_url": "https://github.com/Someone/Thing/pull/7",
        "updated_at": "2026-12-31T06:05:24Z", "merged_at": merged, "merge_commit_sha": sha(9), "user": { "login": "someone", "id": 1 },
        "head": { "sha": sha(1), "ref": "work", "repo": null }, "base": { "sha": sha(2), "ref": "main" }, "body": null
    })
}

fn told(event: &str, mut body: Value) -> Vec<Fact> {
    body["repository"] = json!({ "full_name": "Someone/Thing", "private": false });
    webhook(event, body.to_string().as_bytes(), 77).unwrap()
}

#[test]
fn a_signature_is_the_secrets_over_the_very_bytes() {
    // GitHub's own example
    let (secret, body) = ("It's a Secret to Everybody", "Hello, World!");
    let right = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
    assert!(signed(secret.as_bytes(), body.as_bytes(), right));
    assert!(!signed(secret.as_bytes(), b"Hello, World", right) && !signed(b"another", body.as_bytes(), right));
    for wrong in ["", "sha256=", "757107ea", &right[..40], &right.replace("sha256", "sha1"), &right.replace("757", "857"), "sha256=é0"] {
        assert!(!signed(secret.as_bytes(), body.as_bytes(), wrong), "{wrong}");
    }
    let mut empty = Hmac::<Sha256>::new_from_slice(b"").unwrap();
    empty.update(body.as_bytes());
    let by_no_secret: String = empty.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect();
    assert!(!signed(b"", body.as_bytes(), &format!("sha256={by_no_secret}")), "with no secret, nothing is signed");
}

#[test]
fn times() {
    assert_eq!(time("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(time("2026-12-31T06:05:24Z"), Some(1_798_697_124_000));
    assert_eq!(time("2024-02-29T23:59:59Z"), Some(1_709_251_199_000));
    assert_eq!(time("2026-12-31T06:05:24.123Z"), Some(1_798_697_124_000));
    for not in ["", "2026-12-31", "2026-13-31T06:05:24Z", "2026-12-31T06:05:24+01:00", "né26-12-31T06:05:24Z"] {
        assert_eq!(time(not), None, "{not}");
    }
}

#[test]
fn pull_requests_are_changes() {
    let Fact::Change(open) = told("pull_request", json!({ "action": "opened", "pull_request": a_pull("open", Value::Null) })).remove(0) else { panic!() };
    assert_eq!((open.repo.as_str(), open.number, open.did, open.time), ("someone/thing", 7, Did::Proposed, 1_798_697_124_000));
    assert_eq!((open.commit, open.branch.as_str(), open.into.as_str(), open.merged.as_str()), (sha(1), "work", "main", ""));
    let list = json!([a_pull("closed", json!("2026-12-31T06:05:24Z")), a_pull("closed", Value::Null)]).to_string();
    let ended = pulls("someone/thing", list.as_bytes()).unwrap();
    assert_eq!((ended[0].did, ended[0].merged.clone(), ended[1].did, ended[1].merged.as_str()), (Did::Merged, sha(9), Did::Abandoned, ""));
    let mut gone = a_pull("open", Value::Null);
    gone["user"] = Value::Null;
    assert_eq!(pull("someone/thing", gone.to_string().as_bytes()).unwrap().by, "");
}

#[test]
fn check_runs_are_checks() {
    let run = |status: &str, conclusion: Value| {
        json!({ "id": 12, "name": "test", "head_sha": sha(1), "status": status, "conclusion": conclusion, "started_at": "2026-12-31T06:00:14Z",
            "completed_at": if status == "completed" { json!("2026-12-31T06:05:13Z") } else { Value::Null }, "html_url": "https://x/12", "check_suite": { "id": 5 } })
    };
    let read = |r: Value| {
        let c = check_runs("someone/thing", json!({ "total_count": 1, "check_runs": [r] }).to_string().as_bytes()).unwrap().remove(0);
        (c.outcome, c.detail, c.time)
    };
    assert_eq!(read(run("queued", Value::Null)), (Outcome::Started, "".into(), 1_798_696_814_000));
    let ended = 1_798_697_113_000;
    for (conclusion, outcome, detail) in [
        ("success", Outcome::Passed, ""),
        ("skipped", Outcome::Passed, "skipped"),
        ("neutral", Outcome::Passed, "neutral"),
        ("failure", Outcome::Failed, ""),
        ("cancelled", Outcome::Failed, "cancelled"),
        ("timed_out", Outcome::Failed, "timed_out"),
    ] {
        assert_eq!(read(run("completed", json!(conclusion))), (outcome, detail.into(), ended));
    }
    let Fact::Check(c) = told("check_run", json!({ "action": "completed", "check_run": run("completed", json!("success")) })).remove(0) else { panic!() };
    assert_eq!((c.repo.as_str(), c.commit, c.name.as_str(), c.suite, c.run), ("someone/thing", sha(1), "test", 5, 12));
}

#[test]
fn reviews_in_either_case_and_none_that_are_pending() {
    let r = |id: u64, state: &str| json!({ "id": id, "state": state, "commit_id": sha(1), "user": { "login": "other" }, "submitted_at": "2026-12-31T06:05:24Z", "html_url": "https://x/r" });
    let list = json!([r(1, "APPROVED"), r(2, "CHANGES_REQUESTED"), r(3, "COMMENTED"), r(4, "DISMISSED"), { "id": 5, "state": "PENDING", "user": null }]);
    let (n, all) = reviews("someone/thing", 7, list.to_string().as_bytes()).unwrap();
    assert_eq!((n, all.iter().map(|r| r.verdict).collect::<Vec<_>>()), (5, vec![Verdict::Accept, Verdict::Change, Verdict::Comment, Verdict::Withdrawn]));
    let both = told("pull_request_review", json!({ "action": "submitted", "review": r(1, "approved"), "pull_request": a_pull("open", Value::Null) }));
    assert!(matches!(&both[..], [Fact::Change(c), Fact::Review(r)] if c.number == 7 && r.number == 7 && r.verdict == Verdict::Accept));
}

#[test]
fn pushes_move_branches() {
    let push = |name: &str, before: String, after: String| told("push", json!({ "ref": name, "before": before, "after": after, "sender": { "login": "someone" }, "commits": [] }));
    let none = "0".repeat(40);
    let branch = |from: String, to: String| vec![Fact::Branch(Branch { repo: "someone/thing".into(), branch: "agent/x".into(), from, to, by: "someone".into(), time: 77 })];
    assert_eq!(push("refs/heads/agent/x", sha(1), sha(2)), branch(sha(1), sha(2)));
    assert_eq!(push("refs/heads/agent/x", none.clone(), sha(2)), branch("".into(), sha(2)));
    assert_eq!(push("refs/heads/agent/x", sha(1), none), branch(sha(1), "".into()));
    assert!(push("refs/tags/v1", sha(1), sha(2)).is_empty());
}

#[test]
fn other_kinds_tell_nothing_and_half_a_one_is_an_error() {
    assert!(webhook("ping", b"{}", 1).unwrap().is_empty() && webhook("star", b"not json", 1).unwrap().is_empty());
    assert!(webhook("push", b"{}", 1).is_err() && webhook("pull_request", b"[", 1).is_err());
    let bad = json!({ "ref": "refs/heads/x", "before": sha(1), "after": sha(2), "repository": { "full_name": "a b\n/c" } });
    assert!(webhook("push", bad.to_string().as_bytes(), 1).is_err());
    assert_eq!(default_branch(br#"{"default_branch":"trunk"}"#).unwrap(), "trunk");
    assert_eq!(branches(format!(r#"[{{"name":"main","commit":{{"sha":"{}"}}}}]"#, sha(1)).as_bytes()).unwrap(), [("main".to_string(), sha(1))]);
}
