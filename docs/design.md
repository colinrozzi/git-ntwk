# git-ntwk

A design, not built yet.

## What it's for

What happens to our code (a change opened, its checks passed, a review, a merge) as events in an ntwk, so the
rest of the system acts on them instead of asking GitHub.

Colin, 2026-12-31: "make the github state machine part of our system, so that it could be updated and used as a
trigger for actions inside the system ... one possible solution to our rate limit problem is to just have one
thing one place that is always syncing with github and publishing a ntwk of those status changes, and the rest
of the system could key off of that." And: "by moving the interface into the system, we make way for us to move
away from github into the future."

The agents that act on these events are ntwk-agents' (docs/controllers.md there).

## In our terms, not GitHub's

The events say what happened to our code, not what GitHub's API calls it. Then whatever follows them is the same
with GitHub, or with something of ours later: only the adapter changes.

- **A change**: a proposed edit to a repo's branch. Proposed, revised (a new head commit), merged, or abandoned.
  A pull request, on GitHub.
- **A check**: a named check of one commit. Started, then passed or failed, with a link to what it said. A CI job,
  on GitHub.
- **A review**: of a change at one commit, by a person or an agent. Its verdict (accept, change it, comment) and
  what it says.
- **A branch moved**: a branch's head, from one commit to another. A merge or a push.

Each repo is named the same way everywhere (colinrozzi/ntwk, say), and each change by its repo and number.

## The GitHub adapter

One actor, on one machine, writes the ntwk from what GitHub says. Nothing else talks to GitHub to learn what
happened, so there's one client and one rate limit.

- **Webhooks**, for news within seconds: GitHub sends each one, signed with a secret, to an address that's always
  up (server3 already answers HTTPS). The adapter checks the signature before believing it.
- **A slow reconcile**, every few minutes, for what a webhook missed: it reads each repo's open changes and recent
  checks and writes what the ntwk doesn't have. Conditional requests that come back unchanged don't count against
  the rate limit.
- GitHub is right about GitHub: when the two disagree, the ntwk is what's corrected, by a new event.

## Writes go through it too

Colin, 2026-12-31: "I would love if reads and writes could both go through it". Opening a change, pushing to
it, commenting, reviewing, merging: whoever wants one writes an event that asks for it, and the adapter does it
and writes what came of it. So nothing but the adapter talks to GitHub, either way.

- **One identity, one record.** GitHub sees one actor. The ntwk has who asked for what, and what happened.
- **Rules are kept in one place.** Who may ask for what (an agent may push to its own change and comment, but not
  merge) is checked where the asks are read, as an ntwk's rules check any event.
- **Pushing is git's, not the API's.** Commits still have to get to GitHub: either the adapter pushes branches it's
  asked to, from where the commits are, or agents keep pushing with git and only the API goes through here. To
  decide.

## Not decided

- Which repos it follows: all of colinrozzi's, or the ones a list names.
- Where the adapter runs: server3, beside Caddy, or under keeper on any machine with the webhook proxied to it.
- Git's own objects and refs in an ntwk (with the storage ntwk, t-6fb7ea), so GitHub is a mirror we can drop.
  Later.

## First slice

1. The adapter, reading first: changes, checks and branch moves for a few repos, from webhooks and the reconcile.
2. Its ntwk followed by the coordinator and by agents waiting on their checks, instead of polling GitHub.
3. Writes: comments and reviews, then opening changes, then merges (by whoever the rules let).
