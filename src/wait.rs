//! What `wait` waits for, and whether it has come: from what's so, and nothing else.

use git_facts::{checks, Change, Check, Checks, Did, Fact, Review, Verdict};

/// Once every check has passed, how long to wait for another to start, in ms. A job that needs others is there only
/// once they have passed
pub const SETTLE: u64 = 10_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum For {
    Checks,
    Merged,
    Review,
}

#[derive(Debug, PartialEq)]
pub enum Is {
    /// not yet: why
    Waiting(String),
    /// as was hoped
    So,
    /// it came out otherwise: how
    Otherwise(String),
}

fn change(facts: &[Fact]) -> Option<&Change> {
    facts.iter().find_map(|f| if let Fact::Change(c) = f { Some(c) } else { None })
}

fn run(facts: &[Fact]) -> Vec<&Check> {
    facts.iter().filter_map(|f| if let Fact::Check(c) = f { Some(c) } else { None }).collect()
}

/// `facts` are about one thing ([`git_facts::Known::about`]), at this time
pub fn is(what: For, facts: &[Fact], now: u64) -> Is {
    let change = change(facts);
    match what {
        For::Checks => {
            if let Some(c) = change.filter(|c| c.did == Did::Abandoned) {
                return Is::Otherwise(format!("#{} is closed", c.number));
            }
            let all = run(facts);
            match checks(all.iter().copied()) {
                Checks::None => Is::Waiting("no check of it is known yet".to_string()),
                Checks::Running(n) => Is::Waiting(format!("{n} of {} checks haven't ended", all.len())),
                Checks::Failed => Is::Otherwise(all.iter().filter(|c| c.outcome == git_facts::Outcome::Failed).map(|c| format!("{} failed: {}", c.name, c.url)).collect::<Vec<_>>().join("\n")),
                Checks::Passed => {
                    let last = all.iter().map(|c| c.time).max().unwrap_or(0);
                    if now.saturating_sub(last) < SETTLE {
                        Is::Waiting("all its checks have passed, and another may start".to_string())
                    } else {
                        Is::So
                    }
                }
            }
        }
        For::Merged => match change {
            None => Is::Waiting("nothing is known of it yet".to_string()),
            Some(c) if c.did == Did::Merged => Is::So,
            Some(c) if c.did == Did::Abandoned => Is::Otherwise(format!("#{} is closed, and not merged", c.number)),
            Some(_) => Is::Waiting("it's open".to_string()),
        },
        For::Review => {
            let Some(c) = change else { return Is::Waiting("nothing is known of it yet".to_string()) };
            let last = |r: &&Review| (r.time, r.id);
            let of = facts.iter().filter_map(|f| if let Fact::Review(r) = f { Some(r) } else { None });
            match of.filter(|r| r.commit == c.commit && r.verdict != Verdict::Withdrawn).max_by_key(last) {
                Some(r) if r.verdict == Verdict::Change => Is::Otherwise(format!("{} asks for changes: {}", r.by, r.url)),
                Some(_) => Is::So,
                None if !c.did.open() => Is::Otherwise(format!("#{} is {}, and its last commit wasn't reviewed", c.number, c.did.word())),
                None => Is::Waiting(format!("no one has reviewed {}", &c.commit[..12])),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use git_facts::Outcome;

    fn a_change(did: Did) -> Fact {
        Fact::Change(Change {
            repo: "a/b".into(),
            number: 7,
            did,
            time: 1,
            commit: "a".repeat(40),
            branch: "work".into(),
            into: "main".into(),
            draft: false,
            by: "x".into(),
            title: "t".into(),
            url: String::new(),
            merged: String::new(),
        })
    }

    fn check(outcome: Outcome, time: u64) -> Fact {
        Fact::Check(Check { repo: "a/b".into(), commit: "a".repeat(40), name: "test".into(), suite: 1, run: 1, outcome, detail: String::new(), time, url: "u".into() })
    }

    fn review(id: u64, verdict: Verdict, commit: &str) -> Fact {
        Fact::Review(Review { repo: "a/b".into(), number: 7, id, verdict, commit: commit.repeat(40), by: "y".into(), time: id, url: "u".into() })
    }

    fn waits(x: Is) -> bool {
        matches!(x, Is::Waiting(_))
    }

    fn otherwise(x: Is) -> bool {
        matches!(x, Is::Otherwise(_))
    }

    #[test]
    fn checks_have_passed_once_none_starts_for_a_while_and_fail_at_once() {
        let open = a_change(Did::Proposed);
        let is = |facts: &[Fact], now| is(For::Checks, facts, now);
        assert!(waits(is(&[], 0)) && waits(is(std::slice::from_ref(&open), 0)));
        assert!(waits(is(&[open.clone(), check(Outcome::Passed, 5), check(Outcome::Started, 9)], 99_999)));
        assert!(waits(is(&[check(Outcome::Passed, 5_000)], 5_000 + SETTLE - 1)));
        assert_eq!(is(&[check(Outcome::Passed, 5_000)], 5_000 + SETTLE), Is::So);
        assert!(otherwise(is(&[open, check(Outcome::Failed, 5), check(Outcome::Started, 9)], 9)));
        assert!(otherwise(is(&[a_change(Did::Abandoned), check(Outcome::Started, 9)], 9)));
        assert_eq!(is(&[a_change(Did::Merged), check(Outcome::Passed, 0)], SETTLE), Is::So, "merged before they ended");
    }

    #[test]
    fn merged_or_closed() {
        let is = |facts: &[Fact]| is(For::Merged, facts, 0);
        assert!(waits(is(&[])) && waits(is(&[a_change(Did::Revised)])));
        assert!(is(&[a_change(Did::Merged)]) == Is::So && otherwise(is(&[a_change(Did::Abandoned)])));
    }

    #[test]
    fn the_last_review_of_the_commit_its_at() {
        let open = a_change(Did::Revised);
        let is = |facts: &[Fact]| is(For::Review, facts, 0);
        assert!(waits(is(&[open.clone(), review(1, Verdict::Accept, "b")])), "of another commit");
        assert!(waits(is(&[open.clone(), review(1, Verdict::Withdrawn, "a")])));
        assert_eq!(is(&[open.clone(), review(1, Verdict::Comment, "a")]), Is::So);
        assert_eq!(is(&[open.clone(), review(2, Verdict::Accept, "a"), review(1, Verdict::Change, "a")]), Is::So);
        assert!(otherwise(is(&[open, review(1, Verdict::Accept, "a"), review(2, Verdict::Change, "a")])));
        assert!(otherwise(is(&[a_change(Did::Merged)])));
    }
}
