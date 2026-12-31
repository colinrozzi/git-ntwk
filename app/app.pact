// git-ntwk's root actor: the app itself. Its host grants it everything the app may reach, and it spawns its children
// with a share of that (each from the manifest beside its actor):
//
//   git-app
//     ├── ntwk-node       (ntwk's node/manifest.toml)
//     ├── git-core        (core/manifest.toml): given the node
//     ├── git-reconcile   (reconcile/manifest.toml): given the core. Only if there are repos to tell of
//     └── git-webhooks    (webhooks/manifest.toml): given both. Only if there's an address for it too
//
// It monitors each child. When one ends, it starts it again, and what depends on it after it: a new node means a new
// core, and that a new adapter, which is the last two. If it can't, or has too often, it panics: without one of them it
// isn't the app, and whoever keeps it up can start it afresh. It passes its host's peer calls to whichever core is
// running.
//
// Any Theater host can run it (git-ntwk, src/runtime.rs, or a keeper): it needs the handlers self, rpc, message-server,
// random, timer, lifecycle, runtime (its children: the built-in packages ntwk-node, git-core, git-reconcile and
// git-webhooks), filesystem (its files), keys (ntwk-me, ntwk-node-*) and tcp (listening where it syncs); to tell of repos
// also the key ntwk-git, http-client (GitHub's API) and, for webhooks, listening where they come; one call of setup, whose
// arguments are text; and then ntwk:git/peers' add-peer, for each other core it hears of, and tick, every few seconds.

variant spawn-failure {
    bad-manifest(string),
    wasm-fetch(string),
    handler-registry(string),
    wasm-invalid(string),
    interface-mismatch(string),
    missing-interface(string),
    missing-metadata(string),
    init-failed(string),
    child-panicked(string),
    child-stopped(string),
    timeout(string),
    internal(string),
}

variant runtime-error {
    permission-denied(string),
    runtime-unavailable,
    actor-not-found(string),
    invalid-argument(string),
    spawn-failed(spawn-failure),
    internal(string),
}

// a peer: whose it is ("" until it has proved it), and the git ntwks syncing with it
record connected {
    key: string,
    ntwks: list<string>,
}

imports {
    theater:simple/self {
        log: func(msg: string),
        self: func() -> string,
        panic: func(reason: string) -> result<_, string>,
    }
    theater:simple/rpc {
        call: func(actor-id: string, function: string, params: value, options: value) -> value,
    }
    theater:simple/runtime {
        spawn: func(manifest: string, init-state: option<value>, wasm-bytes: option<list<u8>>) -> result<string, runtime-error>,
        stop-actor: func(id: string) -> result<_, runtime-error>,
    }
    theater:simple/lifecycle {
        monitor: func(subject: string) -> result<_, string>,
    }
}

exports {
    theater:simple/actor.init: func(config: value) -> result<_, string>,

    // once, from its host:
    //   node           a folder, by its full path, for its node's store
    //   sync           where the core syncs, an address
    //   node-manifest  the manifest its node runs with (ntwk-host's NODE_MANIFEST)
    //   follow         the id of a git ntwk to follow, or ""
    // and for the one node that tells of repos, the rest, which are "" on any other:
    //   repos          the repos, as owner/name, with spaces between
    //   webhooks       the address GitHub's webhooks come to ("": none do, and what happens is seen at the next look)
    //   files          a folder, by its full path, with the token in it, `reconcile/token`, and `webhooks/secret`
    //   every          how long from one look at GitHub to the next, as in "90s", "5m" or "1h" ("": 5m)
    //   api            where GitHub's API is ("": https://api.github.com)
    // Answers the core's id
    ntwk:git/app.setup: func(node: string, sync: string, node-manifest: string, follow: string, repos: string, webhooks: string, files: string, every: string, api: string) -> result<string, string>,
    // the core running now (a restart makes a new one)
    ntwk:git/app.core: func() -> result<string, string>,

    // passed to the core
    ntwk:git/peers.add-peer: func(address: string) -> result<_, string>,
    ntwk:git/peers.tick: func() -> result<_, string>,
    ntwk:git/peers.connected: func() -> result<list<connected>, string>,
    ntwk:git/peers.status: func() -> result<string, string>,

    // a child ended
    theater:simple/lifecycle-handlers.handle-actor-event: func(subject: string, event-type: string, data: list<u8>) -> result<_, string>,
}
