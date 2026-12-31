//! What counts, whoever wrote it: stores of events signed here, as a node that doesn't refuse what git-ntwk does could
//! write them, read by an app on its own.

mod accepts;

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use accepts::{accepts, nearest, stored};
use ed25519_dalek::{Signer, SigningKey};
use git_facts::Fact;
use git_ntwk::{App, Git, Options};
use ntwk_event::{encode, id_of, parse, to_sign};

/// A person, or a node
struct Who(SigningKey);

impl Who {
    fn new(seed: u8) -> Who {
        Who(SigningKey::from_bytes(&[seed; 32]))
    }

    /// Bare, as an app says it
    fn hex(&self) -> String {
        self.0.verifying_key().as_bytes().iter().map(|x| format!("{x:02x}")).collect()
    }

    /// As events name it
    fn key(&self) -> String {
        format!("ed25519:{}", self.hex())
    }
}

/// The events of a store, in the order written: each its id, its line of the log, and its file
#[derive(Default)]
struct Events(Vec<(String, String, Vec<u8>)>);

fn options(home: &Path, keys: &Path) -> Options {
    Options { keys: keys.into(), peers_dir: None, ..Options::new(home, ntwk_syncer::free_address().unwrap()) }
}

/// Wait until a store has this many events, and a moment more, for any that shouldn't come
async fn settled(home: &Path, n: usize) {
    for _ in 0..300 {
        if stored(home).len() >= n {
            tokio::time::sleep(Duration::from_millis(500)).await;
            return assert_eq!(stored(home).len(), n);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("{} of {n} events", stored(home).len());
}

impl Events {
    /// Write an event of a ntwk, or, with none, a genesis: answers its id
    fn write(&mut self, who: &Who, ntwk: &str, parents: &[&str], body: &str) -> String {
        let parents: Vec<String> = parents.iter().map(|p| p.to_string()).collect();
        self.sign(who, encode(Some(ntwk).filter(|n| !n.is_empty()), &who.key(), &parents, body.as_bytes()).unwrap())
    }

    fn sign(&mut self, who: &Who, text: Vec<u8>) -> String {
        let id = id_of(&text);
        let e = parse(&text).unwrap();
        let (ntwk, parents) = (e.ntwk, e.parents);
        let file = [who.0.sign(to_sign(&id).as_bytes()).to_bytes().as_slice(), &text].concat();
        let after = if parents.is_empty() { "-".to_string() } else { parents.join(",") };
        self.0.push((id.clone(), format!("{id} {} {} {after}\n", ntwk.as_deref().unwrap_or("-"), who.key()), file));
        id
    }

    fn lay(&self, home: &Path, order: &[usize]) {
        let node = home.join("node");
        std::fs::create_dir_all(node.join("events")).unwrap();
        for (id, _, file) in &self.0 {
            std::fs::write(node.join("events").join(id), file).unwrap();
        }
        std::fs::write(node.join("log"), order.iter().map(|i| self.0[*i].1.as_str()).collect::<String>()).unwrap();
    }

    /// What an app makes of these, once it has read them all and written the `counted` accepts: the same
    /// whatever order they came in
    async fn read(&self, counted: usize) -> (Git, Vec<Fact>) {
        let n = self.0.len();
        let written: Vec<usize> = (0..n).collect();
        // every other one first, and those last to first: most come before what they follow
        let mixed = written.iter().rev().filter(|i| *i % 2 == 0).chain(written.iter().filter(|i| *i % 2 == 1)).copied().collect();
        let read = |order: Vec<usize>| async move {
            let home = tempfile::tempdir().unwrap();
            self.lay(home.path(), &order);
            let app = App::run(options(home.path(), &home.path().join("keys"))).await.unwrap();
            // and the vouch, and the output's genesis
            settled(home.path(), n + 2 + counted).await;
            let ntwks = app.ntwks().await.unwrap();
            assert_eq!(ntwks.len(), 1, "one git ntwk: {ntwks:?}");
            assert_eq!(ntwks[0].events as usize, counted);
            let facts = app.live("", REPO).await.unwrap();

            let wrote = accepts(home.path(), &format!("sha256:{}", ntwks[0].id));
            let ids: BTreeSet<&String> = wrote.graph.keys().collect();
            for (event, follows) in &wrote.graph {
                assert_eq!(*follows, nearest(home.path(), event, &ids), "what {event} follows");
            }
            // which arrived last is each node's own
            (Git { last: String::new(), ..ntwks.into_iter().next().unwrap() }, facts, wrote.graph)
        };
        let (a, b, c) = tokio::join!(read(written.clone()), read(written.into_iter().rev().collect()), read(mixed));
        assert!(a == b && a == c, "whatever order they came in: {a:#?} {b:#?} {c:#?}");
        (a.0, a.1)
    }
}

const REPO: &str = "me/it";
const GENESIS: &str = "kind git\nhost github.com\n";
const FOLLOWED: &str = "kind repo\nrepo me/it\nis followed\ntime 100\n";

fn sha(n: u8) -> String {
    format!("{n:02x}").repeat(20)
}

fn change(did: &str, commit: u8, time: u64) -> String {
    format!("kind change\nrepo me/it\nnumber 7\ndid {did}\ntime {time}\ncommit {}\nbranch work\ninto main\ntitle T\n", sha(commit))
}

fn commits(facts: &[Fact]) -> Vec<String> {
    facts.iter().filter_map(|f| if let Fact::Change(c) = f { Some(c.commit.clone()) } else { None }).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_what_its_writer_says_counts_and_the_last_of_that_is_so() {
    let (git, other) = (Who::new(1), Who::new(2));
    let mut e = Events::default();
    let g = e.write(&git, "", &[], GENESIS);
    let r = e.write(&git, &g, &[&g], FOLLOWED);
    let c = e.write(&git, &g, &[&r], &change("proposed", 1, 200));
    // someone else says it's another, and that it's merged
    let lie = e.write(&other, &g, &[&c], &change("revised", 9, 900));
    e.write(&other, &g, &[&lie], &change("merged", 9, 950));
    // and what the writer says after that counts, though it isn't one of these, or half a one, doesn't
    let c = e.write(&git, &g, &[&lie], &change("revised", 2, 300));
    let odd = e.write(&git, &g, &[&c], "kind weather\nrepo me/it\ntime 1\n");
    let half = e.write(&git, &g, &[&odd], "kind change\nrepo me/it\nnumber 7\ntime 999\n");
    e.write(&git, &g, &[&half], &format!("kind branch\nrepo me/it\nbranch main\nto {}\ntime 400\n", sha(5)));
    // nor does a second genesis within it
    e.write(&git, &g, &[&g], GENESIS);
    let (ntwk, facts) = e.read(5).await;
    assert_eq!((ntwk.author, ntwk.host.as_str(), ntwk.repos), (git.hex(), "github.com", vec![REPO.to_string()]));
    assert_eq!(commits(&facts), [sha(2)]);
    assert!(facts.iter().any(|f| matches!(f, Fact::Branch(b) if b.to == sha(5))));
}

/// Its key on two nodes at once, say, that didn't know of each other: every reader takes the same one for the last
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_two_at_once_the_order_says_which_is_last() {
    let git = Who::new(1);
    let mut e = Events::default();
    let g = e.write(&git, "", &[], GENESIS);
    let r = e.write(&git, &g, &[&g], FOLLOWED);
    let a = e.write(&git, &g, &[&r], &change("proposed", 1, 300));
    let b = e.write(&git, &g, &[&r], &change("proposed", 2, 200));
    let (_, facts) = e.read(4).await;
    // at one depth the greater id, whatever time they say
    assert_eq!(commits(&facts), [sha(if a > b { 1 } else { 2 })]);
    e.write(&git, &g, &[&a, &b], &change("revised", 3, 100));
    let (_, facts) = e.read(5).await;
    assert_eq!(commits(&facts), [sha(3)]);
}
