// git-reconcile: asks GitHub how the followed repos are, every few minutes, and tells the core, which writes what's news.
// So a webhook that was lost, or came while this was down, is made up for; and with no webhooks at all everything still
// arrives, only later. It only reads: every request is a GET.
//
// Its folder has `token`: a token that may read the repos. A look at a repo asks for:
//
//   its default branch, its open pull requests, its branches
//   those that ended lately, and each one that was open here and no longer is there
//   the checks of each commit an open one is at, or the branch it goes into, or the default branch; and of each commit with
//     one that hasn't ended; and of the merge commit of each one that was merged in the last hour
//   the reviews of each open one
//
// Each answer is kept with its ETag, and asked for by it the next time: GitHub answers 304 if nothing has changed, and
// that doesn't count towards the rate limit. When GitHub says to wait, or that the limit is reached, it waits as long as
// that says. One request goes at a time.

record seen {
    wrote: u32,
    doubts: list<string>,
}

record said {
    id: string,
    body: string,
}

record http-header {
    name: string,
    value: string,
}

record http-request {
    method: string,
    url: string,
    headers: list<http-header>,
    body: option<list<u8>>,
}

record http-response {
    status: u16,
    headers: list<http-header>,
    body: option<list<u8>>,
}

record channel-accept {
    accepted: bool,
    message: option<list<u8>>,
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
        register: func() -> result<_, string>,
    }
    theater:simple/filesystem {
        read-file: func(path: string) -> result<list<u8>, filesystem-error>,
    }
    theater:simple/timer {
        set-interval: func(name: string, interval-ms: u64) -> result<string, string>,
        clear-interval: func(name: string) -> result<_, string>,
        now: func() -> u64,
    }
    theater:simple/http-client {
        request: func(req: http-request) -> result<http-response, string>,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,

    // from the app, once: which actor the core is, the git ntwk it writes, where the API is (https://api.github.com), the
    // repos, and how long from one look to the next, in ms. The first is at once
    ntwk:git/reconcile.setup: func(core: string, ntwk: string, api: string, repos: list<string>, every: u64) -> result<_, string>,

    theater:simple/timer.handle-tick: func(name: string) -> result<_, string>,

    // from git-webhooks: `soon <repo>`: something of it was missed
    theater:simple/message-server-client.handle-send: func(message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-request: func(request-id: string, message: list<u8>) -> result<option<list<u8>>, string>,
    theater:simple/message-server-client.handle-channel-open: func(channel-id: string, message: list<u8>) -> result<channel-accept, string>,
    theater:simple/message-server-client.handle-channel-message: func(channel-id: string, message: list<u8>) -> result<_, string>,
    theater:simple/message-server-client.handle-channel-close: func(channel-id: string) -> result<_, string>,
}
