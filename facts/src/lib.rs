//! What a git ntwk says: each event is a [`Fact`], in our words and not GitHub's, so that whatever hosts the git can say
//! the same.
//!
//! A fact is about one thing ([`Fact::about`]): a change, a check of a commit, a review, a branch, or whether a repo is
//! followed. What's so of a thing now is the last fact about it, so a [`Known`] is those last facts. An adapter hands
//! it what it has seen, and [`Known::news`] says whether that's worth an event, and which.
//!
//! No I/O, and no clock: whoever calls says what time it is.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// How long a host's answers may be behind what it told of by itself, in ms: a webhook can come before the API shows
/// what it's about. An answer to something asked less than this after a branch moved is no word on that branch
pub const LAG: u64 = 5_000;

/// The longest title, or other text of someone's, that goes in an event, in bytes
const MAX_TEXT: usize = 1024;

/// What became of a change
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Did {
    /// it's new here, or open again
    Proposed,
    /// it has another commit, goes into another branch, or is a draft or no longer
    Revised,
    Merged,
    /// closed, and not merged
    Abandoned,
}

impl Did {
    pub fn open(self) -> bool {
        matches!(self, Did::Proposed | Did::Revised)
    }

    pub fn word(self) -> &'static str {
        match self {
            Did::Proposed => "proposed",
            Did::Revised => "revised",
            Did::Merged => "merged",
            Did::Abandoned => "abandoned",
        }
    }

    fn read(x: &str) -> Option<Did> {
        [Did::Proposed, Did::Revised, Did::Merged, Did::Abandoned].into_iter().find(|d| d.word() == x)
    }
}

/// A change to a repo that's proposed: on GitHub, a pull request
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub repo: String,
    pub number: u64,
    pub did: Did,
    /// when the host says it last changed, in ms since 1970
    pub time: u64,
    /// the commit that's proposed
    pub commit: String,
    /// the branch it's on, and the one it goes into
    pub branch: String,
    pub into: String,
    pub draft: bool,
    pub by: String,
    pub title: String,
    pub url: String,
    /// once merged: the commit that made on the branch it went into
    pub merged: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// it's waiting to run, or running
    Started,
    Passed,
    Failed,
}

impl Outcome {
    pub fn word(self) -> &'static str {
        match self {
            Outcome::Started => "started",
            Outcome::Passed => "passed",
            Outcome::Failed => "failed",
        }
    }

    fn read(x: &str) -> Option<Outcome> {
        [Outcome::Started, Outcome::Passed, Outcome::Failed].into_iter().find(|o| o.word() == x)
    }
}

/// A check of a commit: a job of CI, say
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub repo: String,
    pub commit: String,
    pub name: String,
    /// which lot it was run in: one of the same name in another lot is another check
    pub suite: u64,
    /// which run of it this is: a later one has a greater number, and is the one that counts
    pub run: u64,
    pub outcome: Outcome,
    /// the host's own word for how it ended, if that says more: `skipped`, `cancelled`, ...
    pub detail: String,
    pub time: u64,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// it's good as it is
    Accept,
    /// it has to change
    Change,
    /// something was said, and neither of those
    Comment,
    /// it no longer counts
    Withdrawn,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Verdict::Accept => "accept",
            Verdict::Change => "change",
            Verdict::Comment => "comment",
            Verdict::Withdrawn => "withdrawn",
        }
    }

    fn read(x: &str) -> Option<Verdict> {
        [Verdict::Accept, Verdict::Change, Verdict::Comment, Verdict::Withdrawn].into_iter().find(|v| v.word() == x)
    }
}

/// What someone said of a change
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub repo: String,
    pub number: u64,
    /// the host's number for it
    pub id: u64,
    pub verdict: Verdict,
    /// the commit they looked at, or ""
    pub commit: String,
    pub by: String,
    pub time: u64,
    pub url: String,
}

/// A branch is at another commit
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Branch {
    pub repo: String,
    pub branch: String,
    /// "": it's new
    pub from: String,
    /// "": it's gone
    pub to: String,
    /// who moved it, or "": it was found moved
    pub by: String,
    pub time: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fact {
    /// a repo is followed from now on, or no longer. What ended before it was isn't told
    Repo { repo: String, followed: bool, time: u64 },
    Change(Change),
    Check(Check),
    Review(Review),
    Branch(Branch),
}

/// What a fact is about: the last one about each is what's so
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum About {
    Repo(String),
    Change(String, u64),
    /// by repo and commit, then suite and name
    Check(String, String, u64, String),
    Review(String, u64, u64),
    Branch(String, String),
}

/// Whether this can be a repo: `owner/name`, in lower case, as a host takes either
pub fn is_repo(x: &str) -> bool {
    let part = |p: &str| !p.is_empty() && p != "." && p != ".." && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b));
    x.split_once('/').is_some_and(|(owner, name)| part(owner) && part(name))
}

/// Whether this is a commit's whole id
pub fn is_commit(x: &str) -> bool {
    matches!(x.len(), 40 | 64) && x.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Text of someone's as one line of an event: with no control characters, and not too long
fn line(x: &str) -> String {
    let mut out = String::new();
    for c in x.chars().map(|c| if c.is_control() { ' ' } else { c }) {
        if out.len() + c.len_utf8() > MAX_TEXT {
            break;
        }
        out.push(c);
    }
    out.trim().to_string()
}

impl Fact {
    pub fn repo(&self) -> &str {
        match self {
            Fact::Repo { repo, .. } => repo,
            Fact::Change(c) => &c.repo,
            Fact::Check(c) => &c.repo,
            Fact::Review(r) => &r.repo,
            Fact::Branch(b) => &b.repo,
        }
    }

    pub fn time(&self) -> u64 {
        match self {
            Fact::Repo { time, .. } => *time,
            Fact::Change(c) => c.time,
            Fact::Check(c) => c.time,
            Fact::Review(r) => r.time,
            Fact::Branch(b) => b.time,
        }
    }

    pub fn about(&self) -> About {
        match self {
            Fact::Repo { repo, .. } => About::Repo(repo.clone()),
            Fact::Change(c) => About::Change(c.repo.clone(), c.number),
            Fact::Check(c) => About::Check(c.repo.clone(), c.commit.clone(), c.suite, c.name.clone()),
            Fact::Review(r) => About::Review(r.repo.clone(), r.number, r.id),
            Fact::Branch(b) => About::Branch(b.repo.clone(), b.branch.clone()),
        }
    }

    /// It as an event's body: a word a line, `kind` first. One that says nothing isn't there
    pub fn body(&self) -> String {
        let (kind, words): (&str, Vec<(&str, String)>) = match self {
            Fact::Repo { repo, followed, time } => ("repo", [("repo", repo.clone()), ("is", if *followed { "followed" } else { "left" }.to_string()), ("time", time.to_string())].into()),
            Fact::Change(c) => (
                "change",
                [
                    ("repo", c.repo.clone()),
                    ("number", c.number.to_string()),
                    ("did", c.did.word().to_string()),
                    ("time", c.time.to_string()),
                    ("commit", c.commit.clone()),
                    ("branch", c.branch.clone()),
                    ("into", c.into.clone()),
                    ("draft", if c.draft { "yes" } else { "" }.to_string()),
                    ("by", c.by.clone()),
                    ("title", c.title.clone()),
                    ("url", c.url.clone()),
                    ("merged", c.merged.clone()),
                ]
                .into(),
            ),
            Fact::Check(c) => (
                "check",
                [
                    ("repo", c.repo.clone()),
                    ("commit", c.commit.clone()),
                    ("name", c.name.clone()),
                    ("suite", c.suite.to_string()),
                    ("run", c.run.to_string()),
                    ("outcome", c.outcome.word().to_string()),
                    ("detail", c.detail.clone()),
                    ("time", c.time.to_string()),
                    ("url", c.url.clone()),
                ]
                .into(),
            ),
            Fact::Review(r) => (
                "review",
                [
                    ("repo", r.repo.clone()),
                    ("number", r.number.to_string()),
                    ("id", r.id.to_string()),
                    ("verdict", r.verdict.word().to_string()),
                    ("commit", r.commit.clone()),
                    ("by", r.by.clone()),
                    ("time", r.time.to_string()),
                    ("url", r.url.clone()),
                ]
                .into(),
            ),
            Fact::Branch(b) => (
                "branch",
                [("repo", b.repo.clone()), ("branch", b.branch.clone()), ("from", b.from.clone()), ("to", b.to.clone()), ("by", b.by.clone()), ("time", b.time.to_string())].into(),
            ),
        };
        let mut out = format!("kind {kind}\n");
        for (word, says) in words {
            let says = line(&says);
            if !says.is_empty() {
                out.push_str(&format!("{word} {says}\n"));
            }
        }
        out
    }

    /// The fact an event's body says, if it's a whole one
    pub fn read(body: &str) -> Option<Fact> {
        let word = |name: &str| body.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')).unwrap_or("").to_string();
        let some = |name: &str| Some(word(name)).filter(|x| !x.is_empty());
        let number = |name: &str| word(name).parse::<u64>().ok();
        let commit = |name: &str| Some(word(name)).filter(|x| is_commit(x));
        // a commit, or none
        let maybe = |name: &str| Some(word(name)).filter(|x| x.is_empty() || is_commit(x));
        let repo = Some(word("repo")).filter(|r| is_repo(r))?;
        let time = number("time")?;
        Some(match word("kind").as_str() {
            "repo" => Fact::Repo {
                repo,
                followed: match word("is").as_str() {
                    "followed" => true,
                    "left" => false,
                    _ => return None,
                },
                time,
            },
            "change" => Fact::Change(Change {
                repo,
                number: number("number")?,
                did: Did::read(&word("did"))?,
                time,
                commit: commit("commit")?,
                branch: some("branch")?,
                into: some("into")?,
                draft: word("draft") == "yes",
                by: word("by"),
                title: word("title"),
                url: word("url"),
                merged: maybe("merged")?,
            }),
            "check" => Fact::Check(Check {
                repo,
                commit: commit("commit")?,
                name: some("name")?,
                suite: number("suite")?,
                run: number("run")?,
                outcome: Outcome::read(&word("outcome"))?,
                detail: word("detail"),
                time,
                url: word("url"),
            }),
            "review" => Fact::Review(Review { repo, number: number("number")?, id: number("id")?, verdict: Verdict::read(&word("verdict"))?, commit: maybe("commit")?, by: word("by"), time, url: word("url") }),
            "branch" => Fact::Branch(Branch { repo, branch: some("branch")?, from: maybe("from")?, to: maybe("to")?, by: word("by"), time }),
            _ => return None,
        })
    }

    /// It as it reads back from an event
    fn plain(self) -> Option<Fact> {
        Fact::read(&self.body())
    }
}

/// Whether something seen is worth an event
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// it is: this one
    Is(Fact),
    /// it's known, or older than what is, or of a repo that isn't followed
    Not,
    /// it can't be told: a branch was moved from a commit it wasn't known to be at, so something was missed; or it has only
    /// just moved, and the host may answer with what was so before. Ask the host again, a little later
    Doubt,
}

/// What's so by the facts there are: the last one about each thing. `P` is where a fact is in the order, which is what
/// says which is last, whatever order they were learnt in
#[derive(Debug, Clone)]
pub struct Known<P>(BTreeMap<About, (P, Fact)>);

impl<P> Default for Known<P> {
    fn default() -> Self {
        Known(BTreeMap::new())
    }
}

impl<P: Ord + Clone> Known<P> {
    pub fn learn(&mut self, at: P, fact: Fact) {
        let about = fact.about();
        if self.0.get(&about).is_none_or(|(have, _)| *have < at) {
            self.0.insert(about, (at, fact));
        }
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn get(&self, about: &About) -> Option<&Fact> {
        self.0.get(about).map(|(_, f)| f)
    }

    /// The repos that are followed
    pub fn repos(&self) -> Vec<&str> {
        self.0.values().filter_map(|(_, f)| if let Fact::Repo { repo, followed: true, .. } = f { Some(repo.as_str()) } else { None }).collect()
    }

    /// Since when a repo has been followed, if it is
    pub fn since(&self, repo: &str) -> Option<u64> {
        match self.get(&About::Repo(repo.to_string())) {
            Some(Fact::Repo { followed: true, time, .. }) => Some(*time),
            _ => None,
        }
    }

    fn of<'a>(&'a self, repo: &'a str) -> impl Iterator<Item = &'a (P, Fact)> {
        self.0.values().filter(move |(_, f)| f.repo() == repo)
    }

    pub fn change(&self, repo: &str, number: u64) -> Option<&Change> {
        match self.get(&About::Change(repo.to_string(), number)) {
            Some(Fact::Change(c)) => Some(c),
            _ => None,
        }
    }

    /// The commit a branch is at, if there's such a branch
    pub fn head(&self, repo: &str, branch: &str) -> Option<&str> {
        match self.get(&About::Branch(repo.to_string(), branch.to_string())) {
            Some(Fact::Branch(b)) if !b.to.is_empty() => Some(&b.to),
            _ => None,
        }
    }

    /// What's going on in a repo, each fact with where it is: that it's followed, its open changes, their reviews, its
    /// branches, and the checks of any commit those are at, or that are still running
    pub fn live(&self, repo: &str) -> Vec<(P, Fact)> {
        let (mut open, mut commits) = (BTreeSet::new(), BTreeSet::new());
        for (_, f) in self.of(repo) {
            match f {
                Fact::Change(c) if c.did.open() => {
                    open.insert(c.number);
                    commits.insert(c.commit.as_str());
                }
                Fact::Branch(b) => {
                    commits.insert(b.to.as_str());
                }
                _ => {}
            }
        }
        let live = |f: &Fact| match f {
            Fact::Repo { followed, .. } => *followed,
            Fact::Change(c) => c.did.open(),
            Fact::Review(r) => open.contains(&r.number),
            Fact::Branch(b) => !b.to.is_empty(),
            Fact::Check(c) => c.outcome == Outcome::Started || commits.contains(c.commit.as_str()),
        };
        self.of(repo).filter(|(_, f)| live(f)).cloned().collect()
    }

    /// What's so of one thing in a repo: `#12`, a change, with its reviews and the checks of its commit; a branch, with
    /// those of the one it's at; or a commit, by its whole id, with its checks
    pub fn about(&self, repo: &str, what: &str) -> Vec<(P, Fact)> {
        let number = what.strip_prefix('#').and_then(|n| n.parse::<u64>().ok());
        let commit = match number {
            Some(n) => self.change(repo, n).map(|c| c.commit.as_str()),
            None => self.head(repo, what).or(Some(what).filter(|w| is_commit(w))),
        };
        let is = |f: &Fact| match f {
            Fact::Repo { .. } => false,
            Fact::Change(c) => Some(c.number) == number,
            Fact::Review(r) => Some(r.number) == number,
            Fact::Branch(b) => number.is_none() && b.branch == what,
            Fact::Check(c) => Some(c.commit.as_str()) == commit,
        };
        self.of(repo).filter(|(_, f)| is(f)).cloned().collect()
    }

    /// Whether something a host said is news. `asked` is when it was asked, if it was: a host may answer with what was so
    /// a little earlier ([`LAG`])
    pub fn news(&self, seen: Fact, asked: Option<u64>) -> News {
        // compared as it would read back, or a title cut short would be news each time
        let Some(seen) = seen.plain() else { return News::Not };
        let known = self.get(&seen.about());
        if let Fact::Repo { followed, .. } = &seen {
            let same = match known {
                Some(Fact::Repo { followed: is, .. }) => is == followed,
                _ => !followed,
            };
            return if same { News::Not } else { News::Is(seen) };
        }
        let Some(since) = self.since(seen.repo()) else { return News::Not };
        match (seen, known) {
            (Fact::Change(new), Some(Fact::Change(old))) => {
                let same = |new: &Change| (new.did.open(), new.did == Did::Merged, new.draft, &new.commit, &new.branch, &new.into) == (old.did.open(), old.did == Did::Merged, old.draft, &old.commit, &old.branch, &old.into);
                if new.time < old.time || same(&new) {
                    return News::Not;
                }
                let did = match (new.did.open(), old.did.open()) {
                    (true, true) => Did::Revised,
                    (true, false) => Did::Proposed,
                    (false, _) => new.did,
                };
                News::Is(Fact::Change(Change { did, ..new }))
            }
            // one that ended before the repo was followed is history
            (Fact::Change(new), _) if !new.did.open() && new.time < since => News::Not,
            (Fact::Change(new), _) => News::Is(Fact::Change(Change { did: if new.did.open() { Did::Proposed } else { new.did }, ..new })),
            (Fact::Check(new), Some(Fact::Check(old))) => {
                // a run that has ended doesn't start again: what says so was sent before its end, and came after
                let late = new.run < old.run || (new.run == old.run && new.outcome == Outcome::Started);
                if late || (new.run, new.outcome, &new.detail) == (old.run, old.outcome, &old.detail) {
                    News::Not
                } else {
                    News::Is(Fact::Check(new))
                }
            }
            (Fact::Review(new), Some(Fact::Review(old))) => {
                // one that's withdrawn stays so
                if new.verdict == old.verdict || old.verdict == Verdict::Withdrawn {
                    News::Not
                } else {
                    News::Is(Fact::Review(new))
                }
            }
            (Fact::Branch(new), old) => {
                let (at, moved) = match old {
                    Some(Fact::Branch(b)) => (b.to.as_str(), b.time),
                    _ => ("", 0),
                };
                if new.to == at {
                    return News::Not;
                }
                match asked {
                    Some(asked) if asked < moved.saturating_add(LAG) => News::Doubt,
                    Some(_) => News::Is(Fact::Branch(Branch { from: at.to_string(), ..new })),
                    None if new.from == at => News::Is(Fact::Branch(new)),
                    None => News::Doubt,
                }
            }
            (new, _) => News::Is(new),
        }
    }

    /// What a host's whole list of a repo's branches comes to: a fact for each, and for each that's no longer there
    pub fn branches(&self, repo: &str, all: &[(String, String)], now: u64) -> Vec<Fact> {
        let fact = |branch: &str, to: &str| Fact::Branch(Branch { repo: repo.to_string(), branch: branch.to_string(), from: String::new(), to: to.to_string(), by: String::new(), time: now });
        let there: BTreeSet<&str> = all.iter().map(|(b, _)| b.as_str()).collect();
        let gone = self.of(repo).filter_map(|(_, f)| match f {
            Fact::Branch(b) if !b.to.is_empty() && !there.contains(b.branch.as_str()) => Some(fact(&b.branch, "")),
            _ => None,
        });
        all.iter().map(|(b, to)| fact(b, to)).chain(gone).collect()
    }
}

/// What the checks of a commit come to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checks {
    /// none has been seen: there are none, or not yet
    None,
    /// how many still run
    Running(usize),
    Passed,
    /// one has failed: whatever the others do, that stays
    Failed,
}

pub fn checks<'a>(all: impl IntoIterator<Item = &'a Check>) -> Checks {
    let (mut any, mut running, mut failed) = (false, 0, false);
    for c in all {
        any = true;
        running += usize::from(c.outcome == Outcome::Started);
        failed |= c.outcome == Outcome::Failed;
    }
    match (any, failed, running) {
        (false, ..) => Checks::None,
        (_, true, _) => Checks::Failed,
        (.., 0) => Checks::Passed,
        (.., n) => Checks::Running(n),
    }
}

#[cfg(test)]
mod tests;
