// The git core: one actor, this entry composed with git-rules (what counts, what's so by it, and what's news), ntwk-sync
// (the protocol), ntwk-peers (its connections), ntwk-causal (events after their parents), ntwk-client (the node) and
// ntwk-accepting (what this node accepts). The entry owns the actor's surface: the interface commands and other actors
// call (ntwk:git/core), the one its host calls (ntwk:git/peers), and Theater's callbacks for its connections and its
// node's watch.
//
// It never reaches the git host. On the one node that writes, the two actors beside it do, webhooks/ and reconcile/: each
// says what it saw (seen), and this writes what's news.

record channel-accept {
    accepted: bool,
    message: option<list<u8>>,
}

// git-rules' (rules/rules.pact)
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

record said {
    id: string,
    body: string,
}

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

record stored-event {
    id: string,
    scopes: list<string>,
}

// ntwk-peers' (../ntwk/peers/peers.pact)
record peer {
    conn: string,
    key: option<string>,
    initiator: bool,
    scopes: list<string>,
}

record done {
    sent: u32,
    dropped: list<string>,
}

record address {
    address: string,
    conn: option<string>,
}

// a peer, for its host: whose it is ("" until it has proved it), and the git ntwks syncing with it
record connected {
    key: string,
    ntwks: list<string>,
}

imports {
    theater:simple/self {
        log: func(msg: string),
        self: func() -> string,
    }
    theater:simple/message-server-host {
        register: func() -> result<_, string>,
    }
    ntwk:git/rules {
        setup: func(node: string, watcher: string) -> result<string, string>,
        me: func() -> string,
        ntwks: func() -> list<git>,
        live: func(ntwk: string, repo: string) -> result<list<said>, string>,
        about: func(ntwk: string, repo: string, what: string) -> result<list<said>, string>,
        events: func(ntwk: string, after: string, most: u32) -> result<list<said>, string>,
        keep: func(host: string, repos: list<string>) -> result<string, string>,
        seen: func(facts: list<string>, asked: u64) -> result<seen, string>,
        seen-branches: func(repo: string, branches: list<string>, asked: u64) -> result<seen, string>,
        follow: func(ntwk: string) -> result<_, string>,
        held: func(id: string) -> bool,
        noted: func(message: list<u8>) -> noted,
    }
    ntwk:peers/connections {
        setup: func(listen: string) -> result<_, string>,
        add-peer: func(address: string) -> bool,
        tick: func() -> bool,
        addresses: func() -> list<address>,
        peers: func() -> list<peer>,
        accepted: func(conn: string) -> result<done, string>,
        connected: func(conn: string, outcome: result<_, string>) -> result<done, string>,
        received: func(conn: string, data: list<u8>) -> done,
        closed: func(conn: string) -> bool,
        stored: func(events: list<stored-event>) -> done,
        refresh: func() -> done,
        send: func(conn: string, data: list<u8>) -> done,
        drop: func(conn: string, why: string) -> done,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,

    // for commands, and other actors. `ntwk` is "" for the one git ntwk there is
    ntwk:git/core.me: func() -> result<string, string>,
    ntwk:git/core.ntwks: func() -> result<list<git>, string>,
    // What's going on in a repo: that it's followed, its open changes and their reviews, its branches, and the checks of the
    // commits those are at, or that still run. Each is the last event about it, and rules/rules.pact says how that reads.
    // An error if the repo isn't followed
    ntwk:git/core.live: func(ntwk: string, repo: string) -> result<list<said>, string>,
    // what's so of one thing in a repo: `#12`, a change, with its reviews and the checks of its commit; a branch, with
    // those of the one it's at; or a commit's checks, by its whole id
    ntwk:git/core.about: func(ntwk: string, repo: string, what: string) -> result<list<said>, string>,
    // the events that count, in the order they arrived here: at most this many (and 256), after this one ("": from the
    // first)
    ntwk:git/core.events: func(ntwk: string, after: string, most: u32) -> result<list<said>, string>,
    // sync a git ntwk from whoever has it
    ntwk:git/core.follow: func(ntwk: string) -> result<_, string>,
    // whether a peer (with this key, or any if it's "") holds this event of a git ntwk: ask until so
    ntwk:git/core.reached: func(ntwk: string, id: string, key: string) -> result<bool, string>,

    // for the app, on the node that writes: have a git ntwk of this host's, that follows these repos and no others. Answers
    // its id
    ntwk:git/core.keep: func(host: string, repos: list<string>) -> result<string, string>,
    // for its adapters: what they saw, each as an event's body. What's news is written. `asked` is when the host was asked,
    // in ms since 1970, or 0: it told of it by itself
    ntwk:git/core.seen: func(facts: list<string>, asked: u64) -> result<seen, string>,
    // and all of a repo's branches, each as "<name> <commit>"
    ntwk:git/core.seen-branches: func(repo: string, branches: list<string>, asked: u64) -> result<seen, string>,

    // for its host: once, the node, and where to listen for peers. Answers my key; then peers
    ntwk:git/peers.setup: func(node: string, listen: string) -> result<string, string>,
    ntwk:git/peers.add-peer: func(address: string) -> result<_, string>,
    ntwk:git/peers.tick: func() -> result<_, string>,
    ntwk:git/peers.connected: func() -> result<list<connected>, string>,
    ntwk:git/peers.status: func() -> result<string, string>,

    theater:simple/tcp-client.handle-connection: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.handle-connection-transfer: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.on-connect: func(connection-id: string, outcome: result<_, string>) -> result<_, string>,
    theater:simple/tcp-client.on-data: func(connection-id: string, data: list<u8>) -> result<_, string>,
    theater:simple/tcp-client.on-close: func(connection-id: string, reason: string) -> result<_, string>,

    theater:simple/message-server-client.handle-send: func(message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-request: func(request-id: string, message: list<u8>) -> result<option<list<u8>>, string>,
    theater:simple/message-server-client.handle-channel-open: func(channel-id: string, message: list<u8>) -> result<channel-accept, string>,
    theater:simple/message-server-client.handle-channel-message: func(channel-id: string, message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-channel-close: func(channel-id: string) -> result<_, string>,
}
