//! `git-ntwk`: what happens to git repos on GitHub, followed as a ntwk. The runtime and what runs in it:
//! src/runtime.rs.
//!
//!   git-ntwk keep              a node that stays up; with --repos, the one that tells of them
//!   git-ntwk <command> ...     do one thing, and exit once it's done (oneshot.rs)
//!
//! All of it is in `$GIT_NTWK_HOME`, or `~/.local/share/git-ntwk`: `keep`'s node, what it's given to ask GitHub and
//! check its webhooks with, and a node for each command that runs at once in `spare`. The nodes that stay up list
//! themselves in `$NTWK_PEERS/git`, where the others find them.

mod oneshot;
mod wait;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use git_ntwk::{App, Options};
use tokio::signal::unix::{signal, SignalKind};

const USAGE: &str = "usage: git-ntwk keep [--follow <id>]        a node that stays up. It has the git ntwks of your other nodes;
                                            someone else's, by its id
                [--repos <owner/name ...>] [--webhooks <address>] [--every <5m>] [--api <url>]
                                            and tells of these repos, on one node of yours: it asks GitHub every
                                            so often, with the token in reconcile/token, and takes its webhooks
                                            on this address, signed with webhooks/secret
       git-ntwk <command> [options]         one command. None of them asks GitHub:
         follow <id>                        have someone else's git ntwk, by its id
         ls [<repo>]                        the git ntwk, its id first, and the open changes, their checks and reviews
         show <repo>#<n>                    a change; or <repo>@<branch or commit>
         wait <repo>#<n> [checks]           until its commit's checks have all passed, or one has failed;
                                            or <repo>@<branch or commit>. --commit <id>: this one's checks, for
                                            just after a push or a merge
         wait <repo>#<n> merged             until it's merged, or closed
         wait <repo>#<n> review             until someone has reviewed its commit
         events [--repo <repo>] [--after <event>] [--follow]
                                            what happened, one a line; --follow: and what happens from now on
       <repo> is owner/name, or the name alone. Each with [--json], [--timeout <seconds>] (60; for wait 3600, for
       events --follow none), and [--in <id>], if you have more than one git ntwk. Exits 0 when done, 1 if it
       failed, 2 if it was asked wrongly, 3 if no other node is up, 4 if what was waited for came out otherwise
       (a check failed, changes are asked for, it was closed), 124 if it timed out";

fn home() -> PathBuf {
    if let Some(h) = std::env::var_os("GIT_NTWK_HOME") {
        return PathBuf::from(h);
    }
    let base = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join(".local/share/git-ntwk")
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
    match args.as_slice() {
        ["keep", rest @ ..] => {
            let Some(opts) = options(rest) else {
                eprintln!("{USAGE}");
                return ExitCode::from(oneshot::MISUSED);
            };
            match keep(opts).await {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("git-ntwk: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        ["help" | "--help" | "-h"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        [command, rest @ ..] if oneshot::COMMANDS.contains(command) => oneshot::main(command, rest).await,
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(oneshot::MISUSED)
        }
    }
}

/// What `keep` is told. None if it's something else, or how to tell of repos without which
fn options(args: &[&str]) -> Option<Options> {
    let mut o = Options::new(home(), String::new());
    for pair in args.chunks(2) {
        let [name, value] = pair else { return None };
        let of = match *name {
            "--follow" => &mut o.follow,
            "--repos" => &mut o.tells.repos,
            "--webhooks" => &mut o.tells.webhooks,
            "--every" => &mut o.tells.every,
            "--api" => &mut o.tells.api,
            _ => return None,
        };
        *of = value.trim().to_string();
    }
    let t = &o.tells;
    let tells = [&t.webhooks, &t.every, &t.api].iter().any(|x| !x.is_empty());
    (!tells || !t.repos.is_empty()).then_some(o)
}

/// A node and core, up until this is stopped
async fn keep(mut opts: Options) -> Result<(), String> {
    let mut term = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
    opts.sync = ntwk_syncer::free_address()?;
    let app = App::run(opts).await?;
    println!("git-ntwk keep: syncing on {} (with the key {}; data in {})", app.listen(), &app.key()[..16], home().display());
    let gone = async {
        // the root starts its core again if that ends: it's over only if it can't
        let mut misses = 0;
        while misses < 5 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            misses = if app.core().await.is_ok() { 0 } else { misses + 1 };
        }
    };
    tokio::select! {
        r = tokio::signal::ctrl_c() => r.map_err(|e| e.to_string()),
        _ = term.recv() => Ok(()),
        _ = gone => Err("the app has stopped".to_string()),
    }
}
