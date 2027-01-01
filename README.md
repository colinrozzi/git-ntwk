# git-ntwk

What happens to our code (a change opened, its checks passed, a review, a branch moved) as events in an ntwk, so that whoever
wants to know follows that instead of asking GitHub. One node asks GitHub, and is told by it; everything else reads the ntwk.
The design is [docs/design.md](docs/design.md), and what was decided is in [PRINCIPLES.md](PRINCIPLES.md).

It only reads GitHub. Writing through it (comments, opening and merging changes) isn't built.

```sh
./build.sh                                  # needs nix, nothing else (see Building)
git-ntwk keep                               # on each machine, a node that stays up (or a keeper runs it: below)

git-ntwk ls                                 # the open changes, their checks and reviews
git push && git-ntwk wait ntwk#12 --commit "$(git rev-parse HEAD)"       # until the checks of what was pushed end
git-ntwk wait ntwk#12 merged
git-ntwk events --follow                    # what happens, as it does
```

## Instead of polling gh

| instead of | |
|---|---|
| `gh run watch`, `gh pr checks --watch` | `git-ntwk wait <repo>#<n> --commit <id>`, or `<repo>@<branch or commit>` |
| asking whether it's merged yet | `git-ntwk wait <repo>#<n> merged` |
| asking whether it's reviewed yet | `git-ntwk wait <repo>#<n> review` |
| `gh pr list`, `gh pr view` | `git-ntwk ls`, `git-ntwk show <repo>#<n>` |

None of them makes a request to GitHub, however many wait. What a job printed is still GitHub's: a check has the link.

**Say `--commit` just after a push, or a merge.** Without it, `wait` is about the commit the ntwk has the change or the branch
at, which for a while is the one before: seconds, or with no webhooks until the next look. After a merge, for main's checks:

```sh
c=$(git-ntwk wait ntwk#12 merged --json | jq -r '.[0].merged')
git-ntwk wait ntwk@main --commit "$c"
```

`wait` is for every check of the commit, a release's included: if one starts once CI has passed, `wait` may end only after it,
and with 4 if it fails.

## Commands

| command | |
|---|---|
| `follow <id>` | have someone else's git ntwk, by its id, which `ls` says there, and the log of the node that writes it. A node's key isn't one |
| `ls [<repo>]` | the ntwk, its id first, and the open changes, with their checks and reviews |
| `show <repo>#<n>` | a change; or `<repo>@<branch or commit>` |
| `wait <repo>#<n> [checks]` | until its commit's checks have all passed, or one has failed |
| `wait <repo>@<branch or commit> [checks]` | the same, for a branch's head as the ntwk has it, or a commit: main's checks after a merge |
| `wait ... --commit <id>` | this commit's checks, wherever the change or the branch is at |
| `wait <repo>#<n> merged` | until it's merged, or closed |
| `wait <repo>#<n> review` | until someone has reviewed its commit |
| `events [--repo <repo>] [--after <event>] [--follow]` | what happened, one a line; `--follow`: and what happens from now on |
| `keep` | stay up; `git-ntwk help` has its options |

- `<repo>` is `owner/name`, or the name alone if only one has it.
- `--json` prints the answer as JSON; `--timeout <seconds>` is how long to take: 60, an hour for `wait`, and no end for
  `events --follow`; `--in <id>` says which git ntwk, if you have more than one.
- Exit codes: 0 done; 1 it failed, and stderr says why; 2 asked wrongly; 3 no other node is up; 4 what was waited for came
  out otherwise (a check failed, changes are asked for, it was closed), and stderr says how; 124 timed out.
- `wait` takes checks as passed 10 s after the last one did, as a job that needs others is only there after them. A commit
  that no check ever runs for is waited for until the timeout.
- A review that only comments ends `wait review` with 0.

## What's told

| event | |
|---|---|
| `change` | proposed, revised (another commit, or a draft that's ready), merged or abandoned: a pull request |
| `check` | of a commit, by name: started, passed or failed, with a link: a check run, so every GitHub Actions job |
| `review` | of a change at a commit: accept, change, comment, or withdrawn |
| `branch` | a branch's head, from one commit to another |
| `repo` | a repo is followed from here on, or no longer |

[facts/](facts/src/lib.rs) has their fields. Not told: what a review or comment says (there's a link), comments that aren't
reviews, commit statuses (what some services outside of GitHub use instead of checks), tags, and changes that ended before the
repo was followed.

## Deploying it

One node, on one machine, tells of repos: two would each ask GitHub, and write the same ntwk without knowing of each other.
Nothing of this has been done yet.

**1. A token**, for asking, in `~/.local/share/git-ntwk/reconcile/token`, which only its user can read (`chmod 600`). It only has
to read: repos, pull requests, their reviews, branches and check runs.

- A **classic** token does: with no scope for public repos, or `repo` for private ones, which also lets it write.
- A **fine-grained** one can't be given what check runs take: GitHub lists no *Checks* permission for them (as of
  2026-12-31). With one, checks may come from webhooks only; the log says which requests were refused.
- A GitHub App's token has *Checks: read*, but it lasts an hour, and nothing here renews it.

It counts towards its account's limit, 5000 requests an hour, along with whatever else that account does. A look at a repo
where nothing changed gets answers that don't count.

**2. The app**, under a keeper that can grant `http-client`:
[keeper#6](https://github.com/colinrozzi/keeper/pull/6), not merged as of this writing.
[examples/keep.toml](examples/keep.toml) starts with the commands that get its files, and the rest is for
`~/.config/keeper/keep.toml`: the repos to tell of are in its `args`. With `127.0.0.1:7807` there replaced by `""`, and taken
out of `allowed_listen`, it works from here on, with no address anyone can reach: it asks every 5 minutes.

**3. Webhooks**, for news in seconds:

- **A secret**: `openssl rand -hex 32`, in `~/.local/share/git-ntwk/webhooks/secret` (`chmod 600`). With an address for webhooks and
  no secret, the app doesn't start.
- **A public URL with HTTPS**, passed on to `127.0.0.1:7807` as plain HTTP. With Caddy, on the same machine or through a
  tunnel to it:

  ```
  git.example.com {
      reverse_proxy 127.0.0.1:7807
  }
  ```

  Any path is taken. What isn't signed with the secret gets a 401, and is written nowhere.
- **A webhook on each repo** (Settings, Webhooks): that URL, content type `application/json`, that secret, and the
  events *Pull requests*, *Pull request reviews*, *Check runs* and *Pushes*. GitHub sends a ping at once: *Recent
  Deliveries* should show a 200.

**4. The other machines**: a node that only follows, on each where something is to `wait` or `ls`. The same list with the last five
`args` `""`; or `git-ntwk keep`. See *Another machine*.

**Whoever can reach a node can read all it has**: the names, titles, branches and authors of what's told. So think before
listing a private repo.

**The token and the secret are in the memory of the actors that use them**, and in those actors' chains of what they did, which
nothing here writes to disk. Theater has no way yet to use a secret without an actor seeing it.

### Another machine

Nodes find each other in a folder, `$NTWK_PEERS/git` (`~/.local/share/ntwk/peers/git`): each file in it is an address to sync
with. For a node on another machine, forward a port to where it syncs, and list your end of that:

```sh
ssh -N -L 7906:127.0.0.1:7806 box                                # or one more -L on a tunnel you have
echo 127.0.0.1:7906 > ~/.local/share/ntwk/peers/git/box          # on this machine only
```

Your own nodes have each other's git ntwks. Someone else's has yours once it's told to `follow` its id, which `ls` says.

## How it follows GitHub

- **A webhook** is believed if it's signed with the secret. What's news in it is written at once.
- **Every 5 minutes** (a setting) each repo is looked at: its open changes and their reviews, the ones that ended lately, its
  branches, and the checks of the commits those are at and of any that haven't ended. What the ntwk doesn't have is
  written, so a webhook that was lost costs a few minutes. GitHub doesn't send one again.
- **What doesn't fit is asked about.** A push from a commit the branch wasn't known to be at means one was missed: the repo
  is looked at within seconds.
- **GitHub is right about GitHub.** Where the two disagree, a new event says what GitHub says.
- **It waits when told to**, by `Retry-After` or the limit's reset, and goes on where it was. Webhooks are taken meanwhile.

## How it's put together

As [store-ntwk](https://github.com/colinrozzi/store-ntwk) is: a process with one Theater runtime in it (`src/runtime.rs`), or a
keeper, runs one actor, the root, which spawns the rest with a share of its grant:

```text
git-app                     app/              granted in src/runtime.rs, or a keeper's list
  ├── ntwk-node             ntwk's node/manifest.toml: its store of events, and a key of its own
  ├── git-core              core/manifest.toml: the keys, and listening where it syncs
  ├── git-webhooks          webhooks/manifest.toml: listening where webhooks come, and its folder, with the secret
  └── git-reconcile         reconcile/manifest.toml: GitHub's API and no other host, and its folder, with the token
```

The last two are only where repos are told of. What faces the internet hasn't the token, and can't reach GitHub.

```
app/        the root actor: the tree above, and restarts
facts/      git-facts, a crate with no I/O: what's told, as events' bodies; what's so by them; and what's news
github/     git-github, a crate with no I/O: GitHub's webhooks and answers as facts, and the signature
rules/      git-rules, a package: which events count, and writing what's news
core/       the core's entry: composed with git-rules, ntwk-sync, ntwk-peers, ntwk-causal, ntwk-client and ntwk-accepting
webhooks/   takes webhooks, and tells the core
reconcile/  asks GitHub, and tells the core
src/        the host: runtime.rs (the runtime and the root), lib.rs (App: running it, calling the core), main.rs (keep),
            oneshot.rs (the commands), wait.rs (whether what's waited for has come), names.rs
tests/      github/, a GitHub that's in the test; app.rs, the app with that; rules.rs, what counts, in several orders;
            commands.rs, the binary's commands, and a keeper; release.sh, a release's files under a keeper
```

A home has `node/` and `lock`, `keep`'s or the keeper's; `reconcile/token` and `webhooks/secret`; and `spare/1`, `spare/2`, ..., a
node for each command that runs at once. It's `$GIT_NTWK_HOME`, or `~/.local/share/git-ntwk`.

## Building

```sh
./build.sh                                             # target/release/git-ntwk: needs nix, nothing else
nix build                                              # the same, in result/bin/
nix develop .#test -c cargo test --release             # the tests, after ./build.sh. None reaches GitHub
(cd facts && nix develop .. -c cargo test)             # and those of the two crates
(cd github && nix develop .. -c cargo test)
```

The `test` shell has a keeper, and the app as nix builds it from what git tracks here: `git add` a new file first.
`tools/update-deps.sh` takes the newest ntwk and Theater; `tools/local-deps.sh on` builds with the ones checked out beside
this.
