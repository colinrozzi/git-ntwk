// A git ntwk's rules: what its events say, which of them count, what's so by them, and who it syncs with. And for the one
// node that writes it, what of all an adapter sees is worth an event. A package: the git core links it with ntwk-sync (to
// which it gives ntwk:sync/app), ntwk-causal (which hands it events after their parents), ntwk-client (its node) and
// ntwk-accepting (which writes what this node accepts).
//
// The events' bodies (facts/src/lib.rs reads and writes them; a <commit> is its whole id, a <time> is in ms since 1970):
//
//   kind git\nhost <host>\n                the genesis: what git host this is what happens on. It says nothing more, so the
//                                          same writer's for the same host is always the same ntwk
//   kind repo\nrepo <owner/name>\nis followed|left\ntime <time>\n
//                                          a repo is followed from here on, or no longer
//   kind change\nrepo\nnumber <n>\ndid proposed|revised|merged|abandoned\ntime\ncommit <commit>\nbranch <its branch>\n
//     into <branch>\n[draft yes\n]by <who>\ntitle\nurl\n[merged <commit>\n]
//                                          a change (a pull request) is new or open again; has another commit, goes into
//                                          another branch, or is a draft or no longer; is merged; or is closed
//   kind check\nrepo\ncommit\nname\nsuite <n>\nrun <n>\noutcome started|passed|failed\n[detail <the host's word>\n]time\nurl\n
//                                          a check of a commit. Of the runs of one name in one suite the greatest counts
//   kind review\nrepo\nnumber <of the change>\nid <n>\nverdict accept|change|comment|withdrawn\ncommit\nby\ntime\nurl\n
//                                          what someone said of a change, at a commit
//   kind branch\nrepo\nbranch\n[from <commit>\n][to <commit>\n][by <who>\n]time\n
//                                          a branch is at another commit: new with no `from`, gone with no `to`
//
// Each is about one thing, and what's so of that is the last event about it, by the ntwk's order: depth, then id.
//
// What counts: the genesis, and what its author writes that reads as one of those. Nobody else's does.
//
// What's accepted is written as a ntwk of this node's own (ntwk's accepting/README.md), which isn't synced: whoever has
// the git ntwk works it out.
//
// It syncs, whole and under its id, with whoever asks: two nodes that both have it, or follow it, sync it. A node takes
// up all that my other nodes have, and of anyone else's what it was told to follow.
//
// Ids and keys are named with their algorithm in events and by the node. The protocol wants bare hex, and callers are
// given it: they're 64 hex in all of these exports.

record git {
    id: string,
    author: string,
    // what git host it's about: github.com
    host: string,
    // the repos it follows now
    repos: list<string>,
    // the events that count so far, and the last that arrived ("": none)
    events: u32,
    last: string,
    // false while it's being followed and its genesis hasn't arrived
    here: bool,
}

// an event that counts, with its body as above
record said {
    id: string,
    body: string,
}

// what came of what an adapter saw
record seen {
    // how many events that was
    wrote: u32,
    // the repos of which something was missed, or can't be told yet: ask the host how they are, a little later
    doubts: list<string>,
}

record noted {
    // the events the node stored, for the protocol to push
    events: list<stored-event>,
    // a git ntwk arrived: what syncs has changed
    policy: bool,
}

record listed {
    ids: list<string>,
    last: u64,
    more: bool,
}

// ntwk-sync's (../ntwk/sync/package/sync.pact)
record stored-event {
    id: string,
    scopes: list<string>,
}

record fingerprint {
    sum: string,
    count: u64,
}

record event-file {
    id: string,
    file: list<u8>,
}

// ntwk-client's (../ntwk/client/client.pact)
record event {
    id: string,
    author: string,
    sm: string,
    genesis: bool,
    parents: list<string>,
    body: list<u8>,
}

record stored {
    pos: u64,
    id: string,
    sm: string,
    author: string,
    parents: list<string>,
}

record notification {
    watch: string,
    stored: list<stored>,
}

record node-key {
    name: string,
    key: string,
}

record accepted {
    event: string,
    follows: list<string>,
}

// ntwk-causal's (../ntwk/causal/package/causal.pact), whose `event` this is
record given {
    id: string,
    ntwk: string,
    parents: list<string>,
    waits-for: option<list<string>>,
}

record place {
    depth: u32,
    id: string,
}

record waiting {
    id: string,
    parents: list<string>,
}


imports {
    theater:simple/self {
        log: func(msg: string),
    }
    theater:simple/keys {
        key-new: func(name: string) -> result<string, string>,
        public: func(name: string) -> result<string, string>,
        sign: func(name: string, data: list<u8>) -> result<string, string>,
    }
    theater:simple/random {
        random-u64: func() -> u64,
    }
    theater:simple/timer {
        now: func() -> u64,
    }
    ntwk:client/node {
        use: func(node: string) -> result<_, string>,
        key: func(name: string) -> result<string, string>,
        publish: func(key: string, sm: option<string>, parents: list<string>, body: list<u8>) -> result<string, string>,
        admit: func(file: list<u8>) -> result<string, string>,
        files: func(ids: list<string>) -> result<list<event-file>, string>,
        events: func(ids: list<string>) -> result<list<event>, string>,
        watch: func(watcher: string, sms: option<list<string>>, since: option<u64>) -> result<string, string>,
        unwatch: func(watch: string) -> result<_, string>,
    }
    ntwk:client/identity {
        node-key: func() -> result<node-key, string>,
        vouch: func(person: string) -> result<list<u8>, string>,
    }
    ntwk:client/store {
        has: func(ids: list<string>) -> result<list<bool>, string>,
        list: func(ntwk: string, after: u64) -> result<listed, string>,
    }
    // ntwk-accepting's (../ntwk/accepting/package/accepting.pact)
    ntwk:accepting/output {
        accept: func(input: string, rules: string, events: list<accepted>) -> result<string, string>,
        id: func(input: string, rules: string) -> result<string, string>,
        accepted: func(input: string, rules: string) -> result<list<string>, string>,
    }
    // ntwk-causal's (../ntwk/causal/package/causal.pact)
    ntwk:causal/delivery {
        take: func(ntwk: string, events: list<given>) -> list<place>,
        delivered: func(ntwk: string, start: option<place>) -> list<place>,
        heads: func(ntwk: string) -> list<string>,
        waiting: func(ntwk: string) -> list<waiting>,
        missing: func(ntwk: string) -> list<string>,
    }
    ntwk:client/events {
        read: func(text: list<u8>) -> result<event, string>,
        notification: func(message: list<u8>) -> option<notification>,
    }
}

exports {
    // once: the node, and the actor its watch tells (by message: pass those to noted). Answers my key
    ntwk:git/rules.setup: func(node: string, watcher: string) -> result<string, string>,
    ntwk:git/rules.me: func() -> string,
    ntwk:git/rules.ntwks: func() -> list<git>,

    // In all of these, `ntwk` is "" for the one git ntwk there is.
    // What's going on in a repo: that it's followed, its open changes and their reviews, its branches, and the checks of the
    // commits those are at, or that still run
    ntwk:git/rules.live: func(ntwk: string, repo: string) -> result<list<said>, string>,
    // what's so of one thing in a repo: `#12`, a change, with its reviews and the checks of its commit; a branch, with
    // those of the one it's at; or a commit's checks, by its whole id
    ntwk:git/rules.about: func(ntwk: string, repo: string, what: string) -> result<list<said>, string>,
    // the events that count, in the order they arrived here: at most this many, after this one ("": from the first)
    ntwk:git/rules.events: func(ntwk: string, after: string, most: u32) -> result<list<said>, string>,

    // For the node that writes: a git ntwk of this host's, in which these repos are followed and no others. Whatever is
    // missing for that is written, signed with the key ntwk-git. Answers its id
    ntwk:git/rules.keep: func(host: string, repos: list<string>) -> result<string, string>,
    // What an adapter saw, each as an event's body: what's news is written. `asked` is when the host was asked, in ms since
    // 1970, or 0: it told of it by itself
    ntwk:git/rules.seen: func(facts: list<string>, asked: u64) -> result<seen, string>,
    // and all of a repo's branches, each as "<name> <commit>"
    ntwk:git/rules.seen-branches: func(repo: string, branches: list<string>, asked: u64) -> result<seen, string>,

    // sync a git ntwk from whoever has it
    ntwk:git/rules.follow: func(ntwk: string) -> result<_, string>,
    // whether a peer has shown it holds this event: asks for it to be noted when one does
    ntwk:git/rules.held: func(id: string) -> bool,
    // a watch notification arrived
    ntwk:git/rules.noted: func(message: list<u8>) -> noted,

    ntwk:sync/app.key: func() -> string,
    ntwk:sync/app.sign: func(data: list<u8>) -> result<list<u8>, string>,
    ntwk:sync/app.nonce: func() -> string,
    ntwk:sync/app.knows: func(key: string) -> bool,
    ntwk:sync/app.offer: func(key: string) -> list<string>,
    ntwk:sync/app.take-up: func(key: string, scope: string) -> bool,
    ntwk:sync/app.ids: func(scope: string, prefix: string) -> list<string>,
    ntwk:sync/app.fingerprints: func(scope: string, prefixes: list<string>) -> list<fingerprint>,
    ntwk:sync/app.in-scopes: func(scopes: list<string>, ids: list<string>) -> list<string>,
    ntwk:sync/app.scopes-of: func(text: list<u8>) -> list<string>,
    ntwk:sync/app.get: func(ids: list<string>) -> list<event-file>,
    ntwk:sync/app.admit: func(file: list<u8>) -> result<string, string>,
}
