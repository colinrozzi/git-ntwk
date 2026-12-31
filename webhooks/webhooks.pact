// git-webhooks: where GitHub's webhooks come, over plain HTTP/1.1. Something else puts HTTPS in front. On the one node
// that writes, the app spawns it beside the core, when it's given an address to serve on.
//
// Its folder has `secret`: what the webhooks were given to sign with. A request that isn't signed with it is refused, and
// nothing in it is read. Of one that is, github/src/lib.rs reads what it says, and the core is told, which writes what's
// news. Any path will do. Each connection is one request.
//
//   200  it's taken: what it said is written, if it was news. Or it's of a kind, or a repo, that isn't followed
//   400  not HTTP, or signed but not a webhook of GitHub's
//   401  not signed with the secret
//   405  not POST
//   411  with no Content-Length
//   413  more than 4 MiB, or its headers more than 16 KiB
//   503  the core is starting again
//
// GitHub sends each webhook once, whatever the answer. One that's lost is found by git-reconcile's next look. If a push
// shows that one was lost already, git-reconcile is told to look at that repo soon.

record seen {
    wrote: u32,
    doubts: list<string>,
}

variant filesystem-error {
    not-found(string),
    permission-denied(string),
    already-exists(string),
    not-a-directory(string),
    is-a-directory(string),
    invalid-path(string),
    io-error(string),
}

imports {
    theater:simple/self {
        log: func(msg: string),
    }
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    theater:simple/message-server-host {
        send: func(actor-id: string, msg: list<u8>) -> result<_, string>,
    }
    theater:simple/filesystem {
        read-file: func(path: string) -> result<list<u8>, filesystem-error>,
    }
    theater:simple/timer {
        now: func() -> u64,
    }
    theater:simple/tcp {
        listen: func(address: string) -> result<string, string>,
        activate: func(connection-id: string) -> result<_, string>,
        set-active: func(connection-id: string, mode: string) -> result<_, string>,
        send: func(connection-id: string, data: list<u8>) -> result<u64, string>,
        set-write-timeout: func(timeout-ms: u64) -> result<_, string>,
        close: func(connection-id: string) -> result<_, string>,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,

    // from the app, once: which actors the core and git-reconcile are, and where to serve
    ntwk:git/webhooks.setup: func(core: string, reconcile: string, listen: string) -> result<_, string>,

    theater:simple/tcp-client.handle-connection: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.handle-connection-transfer: func(connection-id: string) -> result<_, string>,
    theater:simple/tcp-client.on-data: func(connection-id: string, data: list<u8>) -> result<_, string>,
    theater:simple/tcp-client.on-close: func(connection-id: string, reason: string) -> result<_, string>,
}
