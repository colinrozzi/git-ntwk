//! What things go by in the commands: a git ntwk by the start of its id, a repo by its name, and what's in one by
//! `<repo>#<number>` or `<repo>@<branch or commit>`.

use git_facts::is_repo;

use crate::{Git, Peer};

/// The least of an id that names something, in hex characters
pub const SHORTEST: usize = 6;

/// The git ntwk this names. With no name, the one there is: a machine mostly follows one
pub fn find_ntwk<'a>(ntwks: &'a [Git], name: Option<&str>) -> Result<&'a Git, String> {
    let is = |g: &Git, name: &str| name.len() >= SHORTEST && g.id.starts_with(&name.to_ascii_lowercase());
    let found: Vec<&Git> = ntwks.iter().filter(|g| g.here && name.is_none_or(|n| is(g, n))).collect();
    match (found.as_slice(), name) {
        ([g], _) => Ok(g),
        ([], Some(name)) => Err(format!("no git ntwk {name}")),
        ([], None) => Err("no git ntwk is here: `follow` one by its id, or have a node of yours tell of repos (`git-ntwk keep --repos`)".to_string()),
        (_, name) => Err(format!(
            "more than one git ntwk{}: say which with --in and its id: {}",
            name.map(|n| format!(" is {n}")).unwrap_or_default(),
            found.iter().map(|g| format!("{} ({}, by {})", g.id, g.host, &g.author[..8])).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Whose key this is, or the start of, if it's one that's known here. A key looks just as an id does
pub fn whose_key(x: &str, me: &str, peers: &[Peer], ntwks: &[Git]) -> Option<String> {
    let is = |key: &str| x.len() >= SHORTEST && key.starts_with(x);
    if is(me) {
        return Some("your nodes'".to_string());
    }
    if let Some(g) = ntwks.iter().find(|g| is(&g.author)) {
        return Some(format!("what the git ntwk {} is written with", g.id));
    }
    peers.iter().any(|p| is(&p.key)).then(|| "another node's".to_string())
}

/// The repo this names, of those that are followed: `owner/name`, or the name alone if only one has it
pub fn find_repo(git: &Git, name: &str) -> Result<String, String> {
    let name = name.to_ascii_lowercase();
    let found: Vec<&String> = git.repos.iter().filter(|r| **r == name || r.split_once('/').is_some_and(|(_, n)| n == name)).collect();
    match found.as_slice() {
        [r] => Ok(r.to_string()),
        [] => Err(format!("{name} isn't followed: {}", if git.repos.is_empty() { "nothing is".to_string() } else { format!("there's {}", git.repos.join(", ")) })),
        _ => Err(format!("more than one repo is {name}: {}", found.iter().map(|r| r.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

/// `<repo>#<number>` or `<repo>@<branch or commit>`: the repo, and the rest as the core takes it (`#12`, or the branch
/// or commit)
pub fn split(x: &str) -> Result<(String, String), String> {
    let wrong = || format!("{x} isn't <repo>#<number> or <repo>@<branch or commit>");
    // a branch may have a # in it, and a repo neither
    let at = x.find(['#', '@']).ok_or_else(wrong)?;
    let (repo, what) = (x[..at].to_ascii_lowercase(), &x[at..]);
    let named = is_repo(&repo) || is_repo(&format!("x/{repo}"));
    let what = match what.strip_prefix('@') {
        Some(rest) => rest.to_string(),
        None => what.to_string(),
    };
    let right = match what.strip_prefix('#') {
        Some(n) if x[at..].starts_with('#') => n.parse::<u64>().is_ok(),
        _ => !what.is_empty(),
    };
    if named && right { Ok((repo, what)) } else { Err(wrong()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(id: &str, repos: &[&str], here: bool) -> Git {
        Git { id: id.repeat(16), author: "a".repeat(64), host: "github.com".into(), repos: repos.iter().map(|r| r.to_string()).collect(), events: 1, last: String::new(), here }
    }

    #[test]
    fn a_git_ntwk_goes_by_the_start_of_its_id_and_needs_no_name_if_its_the_only_one() {
        let one = [git("abcd", &[], true), git("ffff", &[], false)];
        assert_eq!(find_ntwk(&one, None).unwrap().id, "abcd".repeat(16));
        let two = [git("abcd", &[], true), git("0123", &[], true)];
        assert!(find_ntwk(&two, None).unwrap_err().contains("--in"));
        assert_eq!(find_ntwk(&two, Some("012301")).unwrap().id, "0123".repeat(16));
        assert!(find_ntwk(&two, Some("0123")).is_err() && find_ntwk(&[], None).is_err());
    }

    #[test]
    fn a_key_is_told_from_an_id() {
        let me = "1".repeat(64);
        let peers = ["2".repeat(64), String::new()].map(|key| Peer { key, ntwks: vec![] });
        let ntwks = [git("abcd", &[], true), Git { author: String::new(), ..git("ffff", &[], false) }];
        let whose = |x: &str| whose_key(x, &me, &peers, &ntwks);
        assert_eq!(whose(&me).unwrap(), "your nodes'");
        assert_eq!(whose("22222222").unwrap(), "another node's", "as the log has it");
        assert!(whose(&"a".repeat(64)).unwrap().contains(&ntwks[0].id));
        for not in [ntwks[0].id.as_str(), &"3".repeat(64), "1", ""] {
            assert_eq!(whose(not), None, "{not}");
        }
    }

    #[test]
    fn a_repo_goes_by_its_name_alone_if_only_one_has_it() {
        let g = git("abcd", &["a/thing", "b/thing", "b/other"], true);
        assert_eq!(find_repo(&g, "Other").unwrap(), "b/other");
        assert_eq!(find_repo(&g, "A/Thing").unwrap(), "a/thing");
        assert!(find_repo(&g, "thing").unwrap_err().contains("more than one"));
        assert!(find_repo(&g, "c/none").unwrap_err().contains("isn't followed"));
    }

    #[test]
    fn what_is_in_a_repo() {
        let of = |x| split(x).unwrap();
        assert_eq!(of("A/b#12"), ("a/b".into(), "#12".into()));
        assert_eq!(of("b#12"), ("b".into(), "#12".into()));
        assert_eq!(of("a/b@agent/Fix-#3"), ("a/b".into(), "agent/Fix-#3".into()));
        for not in ["a/b", "a/b#", "a/b#x", "#12", "@main", "a/b@", "a b#1"] {
            assert!(split(not).is_err(), "{not}");
        }
    }
}
