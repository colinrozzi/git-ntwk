use super::*;

const REPO: &str = "someone/thing";

fn sha(n: u8) -> String {
    format!("{n:02x}").repeat(20)
}

fn change(did: Did, time: u64, commit: u8) -> Change {
    Change {
        repo: REPO.into(),
        number: 7,
        did,
        time,
        commit: sha(commit),
        branch: "work".into(),
        into: "main".into(),
        draft: false,
        by: "someone".into(),
        title: "A title".into(),
        url: "https://x/7".into(),
        merged: String::new(),
    }
}

fn check(run: u64, outcome: Outcome) -> Check {
    Check { repo: REPO.into(), commit: sha(1), name: "test".into(), suite: 5, run, outcome, detail: String::new(), time: 200, url: "https://x/run".into() }
}

fn branch(from: &str, to: &str, time: u64) -> Branch {
    Branch { repo: REPO.into(), branch: "main".into(), from: from.into(), to: to.into(), by: "someone".into(), time }
}

fn review(verdict: Verdict) -> Review {
    Review { repo: REPO.into(), number: 7, id: 3, verdict, commit: sha(1), by: "other".into(), time: 300, url: String::new() }
}

/// What a writer knows, as it writes each piece of news
struct Writer(Known<u32>, u32);

impl Writer {
    fn new() -> Writer {
        let mut w = Writer(Known::default(), 0);
        assert!(w.sees(Fact::Repo { repo: REPO.into(), followed: true, time: 100 }).is_some());
        w
    }

    fn take(&mut self, news: News) -> Option<Fact> {
        let News::Is(f) = news else { return None };
        self.1 += 1;
        self.0.learn(self.1, f.clone());
        Some(f)
    }

    fn sees(&mut self, f: Fact) -> Option<Fact> {
        let news = self.0.news(f, None);
        self.take(news)
    }

    fn did(&mut self, c: Change) -> Option<Did> {
        self.sees(Fact::Change(c)).map(|f| if let Fact::Change(c) = f { c.did } else { panic!("{f:?}") })
    }
}

#[test]
fn every_fact_reads_back_from_its_event_and_half_a_one_is_none() {
    let full = Change { draft: true, merged: sha(9), did: Did::Merged, ..change(Did::Merged, 5, 1) };
    for f in [
        Fact::Repo { repo: REPO.into(), followed: false, time: 4 },
        Fact::Change(full),
        Fact::Check(Check { detail: "skipped".into(), ..check(2, Outcome::Passed) }),
        Fact::Review(review(Verdict::Change)),
        Fact::Branch(branch("", &sha(2), 9)),
        Fact::Branch(branch(&sha(2), "", 9)),
    ] {
        let body = f.body();
        assert_eq!(Fact::read(&body).as_ref(), Some(&f), "{body}");
        for word in ["kind", "repo", "time"] {
            let cut: String = body.lines().filter(|l| !l.starts_with(word)).map(|l| format!("{l}\n")).collect();
            assert_eq!(Fact::read(&cut), None, "with no {word}: {cut}");
        }
    }
    // someone's title can't say another word of the event, or make it too large
    let sly = Change { title: format!("a\nnumber 9\r{}", "é".repeat(5000)), ..change(Did::Proposed, 5, 1) };
    let Some(Fact::Change(c)) = Fact::read(&Fact::Change(sly).body()) else { panic!() };
    assert!(c.number == 7 && c.title.starts_with("a number 9 é") && c.title.len() <= MAX_TEXT);
    let not = |f: Fact| assert_eq!(Fact::read(&f.body()), None, "{f:?}");
    not(Fact::Change(Change { commit: "abc".into(), ..change(Did::Proposed, 5, 1) }));
    not(Fact::Change(Change { repo: "Someone/thing".into(), ..change(Did::Proposed, 5, 1) }));
    not(Fact::Check(Check { name: String::new(), ..check(1, Outcome::Passed) }));
    assert!(is_repo("a/b.c-d_1") && !is_repo("a") && !is_repo("a/..") && !is_repo("a/b/c") && !is_repo("/b"));
}

#[test]
fn a_change_is_told_when_it_is_another_and_only_then() {
    let mut w = Writer::new();
    assert_eq!(w.did(change(Did::Proposed, 200, 1)), Some(Did::Proposed));
    assert_eq!(w.did(change(Did::Proposed, 200, 1)), None, "told again");
    assert_eq!(w.did(Change { title: "Better".into(), ..change(Did::Proposed, 210, 1) }), None, "a title alone is no news");
    assert_eq!(w.did(change(Did::Proposed, 220, 2)), Some(Did::Revised));
    assert_eq!(w.did(change(Did::Proposed, 215, 1)), None, "what was so before, come late");
    assert_eq!(w.did(Change { draft: true, ..change(Did::Proposed, 230, 2) }), Some(Did::Revised));
    assert_eq!(w.did(Change { into: "next".into(), ..change(Did::Proposed, 240, 2) }), Some(Did::Revised));
    assert_eq!(w.did(change(Did::Abandoned, 250, 2)), Some(Did::Abandoned));
    assert_eq!(w.did(change(Did::Proposed, 260, 2)), Some(Did::Proposed), "open again");
    // two things in one second of the host's clock
    assert_eq!(w.did(change(Did::Merged, 260, 2)), Some(Did::Merged));
    assert_eq!(w.did(change(Did::Merged, 270, 2)), None);
    assert!(!w.0.change(REPO, 7).unwrap().did.open());
}

#[test]
fn history_and_repos_that_arent_followed_are_no_news() {
    let mut w = Writer::new();
    assert_eq!(w.did(change(Did::Merged, 99, 1)), None, "merged before the repo was followed");
    assert_eq!(w.did(Change { number: 8, ..change(Did::Proposed, 50, 1) }), Some(Did::Proposed), "an old one that's still open is what's so");
    assert_eq!(w.did(Change { number: 9, ..change(Did::Merged, 101, 1) }), Some(Did::Merged), "missed while it was open");
    assert_eq!(w.did(Change { repo: "else/where".into(), ..change(Did::Proposed, 200, 1) }), None);
    let repo = |followed, time| Fact::Repo { repo: REPO.into(), followed, time };
    assert_eq!(w.sees(repo(true, 300)), None, "it's followed already, since then");
    assert_eq!(w.0.since(REPO), Some(100));
    assert!(w.sees(repo(false, 400)).is_some());
    assert_eq!((w.sees(repo(false, 500)), w.did(change(Did::Proposed, 600, 3))), (None, None));
    assert!(w.0.repos().is_empty());
}

#[test]
fn the_last_run_of_a_check_counts_and_doesnt_start_again() {
    let mut w = Writer::new();
    let mut sees = |c: Check| w.sees(Fact::Check(c)).is_some();
    assert!(sees(check(1, Outcome::Started)) && !sees(check(1, Outcome::Started)));
    assert!(sees(check(1, Outcome::Failed)));
    assert!(!sees(check(1, Outcome::Started)), "its start, come after its end");
    assert!(sees(check(2, Outcome::Started)), "run again");
    assert!(!sees(check(1, Outcome::Failed)), "the run before");
    assert!(sees(check(2, Outcome::Passed)));
    assert!(sees(Check { suite: 6, ..check(1, Outcome::Failed) }), "another suite's is another check");
    assert!(sees(check(2, Outcome::Failed)), "the host is right about how it ended");
}

#[test]
fn a_review_that_is_withdrawn_stays_so() {
    let mut w = Writer::new();
    let mut sees = |v| w.sees(Fact::Review(review(v))).is_some();
    assert!(sees(Verdict::Accept) && !sees(Verdict::Accept));
    assert!(sees(Verdict::Withdrawn) && !sees(Verdict::Accept));
}

#[test]
fn a_push_from_where_the_branch_wasnt_is_a_doubt_and_the_hosts_answer_settles_it() {
    let mut w = Writer::new();
    let push = |from: &str, to: &str, time| Fact::Branch(branch(from, to, time));
    assert!(w.sees(push("", &sha(1), 1_000)).is_some());
    assert!(w.sees(push(&sha(1), &sha(2), 2_000)).is_some());
    assert_eq!(w.0.news(push(&sha(1), &sha(2), 2_100), None), News::Not, "told twice");
    assert_eq!(w.0.news(push(&sha(3), &sha(4), 3_000), None), News::Doubt, "how it got to 3 was missed");
    assert_eq!(w.0.news(push(&sha(0), &sha(1), 3_000), None), News::Doubt, "an old one, come late");
    // asked just after it moved, the host may not show that yet
    let all = |to| vec![("main".to_string(), sha(to))];
    let early = w.0.branches(REPO, &all(1), 2_500).remove(0);
    assert_eq!(w.0.news(early, Some(2_500)), News::Doubt);
    let found = w.0.branches(REPO, &all(4), 9_000).remove(0);
    let news = w.0.news(found, Some(9_000));
    let Some(Fact::Branch(b)) = w.take(news) else { panic!() };
    assert_eq!((b.from, b.to, b.by.as_str()), (sha(2), sha(4), ""));
    // one that isn't in the list is gone, and is told once
    let gone = w.0.branches(REPO, &[], 20_000);
    assert_eq!(gone.len(), 1);
    let news = w.0.news(gone[0].clone(), Some(20_000));
    assert!(w.take(news).is_some());
    assert!(w.0.branches(REPO, &[], 30_000).is_empty() && w.0.head(REPO, "main").is_none());
}

#[test]
fn the_last_fact_is_by_the_order_not_by_when_it_was_learnt() {
    let facts = [(1, Fact::Repo { repo: REPO.into(), followed: true, time: 100 }), (2, Fact::Change(change(Did::Proposed, 200, 1))), (3, Fact::Change(change(Did::Revised, 210, 2))), (4, Fact::Branch(branch("", &sha(2), 220)))];
    let (mut a, mut b) = (Known::default(), Known::default());
    facts.iter().for_each(|(at, f)| a.learn(*at, f.clone()));
    facts.iter().rev().for_each(|(at, f)| b.learn(*at, f.clone()));
    assert_eq!(a.live(REPO), b.live(REPO));
    assert_eq!(a.change(REPO, 7).unwrap().commit, sha(2));
}

#[test]
fn what_is_live_and_what_is_about_one_thing() {
    let mut w = Writer::new();
    w.did(change(Did::Proposed, 200, 1));
    w.did(Change { number: 8, ..change(Did::Proposed, 200, 3) });
    w.did(Change { number: 8, ..change(Did::Merged, 210, 3) });
    for c in [check(1, Outcome::Passed), Check { commit: sha(3), ..check(2, Outcome::Passed) }, Check { commit: sha(4), ..check(3, Outcome::Started) }] {
        w.sees(Fact::Check(c));
    }
    w.sees(Fact::Review(review(Verdict::Comment)));
    w.sees(Fact::Branch(branch("", &sha(1), 250)));
    let kinds = |all: Vec<(u32, Fact)>| all.iter().map(|(_, f)| f.body().lines().next().unwrap()[5..].to_string()).collect::<Vec<_>>().join(" ");
    // not the merged change, nor the check of a commit nothing is at any more
    assert_eq!(kinds(w.0.live(REPO)), "repo change check check review branch");
    assert_eq!(kinds(w.0.about(REPO, "#7")), "change check review");
    assert_eq!(kinds(w.0.about(REPO, "#8")), "change check");
    assert_eq!(kinds(w.0.about(REPO, "main")), "check branch");
    assert_eq!(kinds(w.0.about(REPO, &sha(4))), "check");
    assert!(w.0.about(REPO, "#9").is_empty() && w.0.about("else/where", "#7").is_empty());
}

#[test]
fn what_checks_come_to() {
    let some = |all: &[Outcome]| checks(&all.iter().map(|o| check(1, *o)).collect::<Vec<_>>());
    use Outcome::*;
    assert_eq!(some(&[]), Checks::None);
    assert_eq!(some(&[Passed, Started, Started]), Checks::Running(2));
    assert_eq!(some(&[Passed, Started, Failed]), Checks::Failed);
    assert_eq!(some(&[Passed, Passed]), Checks::Passed);
}
