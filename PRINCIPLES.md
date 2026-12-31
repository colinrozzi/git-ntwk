# Principles

The decisions that shape git-ntwk, with the reason for each where one was given. Judge a change by these, and by
[ntwk's](https://github.com/colinrozzi/ntwk/blob/main/PRINCIPLES.md), which they follow. When a change makes a new
decision of this kind, add it here in the same PR: what, why, what it means in practice, and where it was decided.

What Colin said comes first, from [docs/design.md](docs/design.md). What was decided in building the first slice, ticket
t-2e6940f6e574, comes after.

## One place syncs with GitHub, and the rest follows its ntwk

Colin, 2026-12-31: "make the github state machine part of our system, so that it could be updated and used as a trigger for
actions inside the system ... one possible solution to our rate limit problem is to just have one thing one place that is
always syncing with github and publishing a ntwk of those status changes, and the rest of the system could key off of that."

**So:** nothing that wants to know what happened asks GitHub. If the ntwk lacks something, it's added here.

*Colin, 2026-12-31.*

## The interface is ours

Colin, 2026-12-31: "by moving the interface into the system, we make way for us to move away from github into the future."

**So:** the events are in our terms (a change, a check, a review, a branch), as the design has them. Only `github/`,
`webhooks/` and `reconcile/` know what GitHub calls things.

*Colin, 2026-12-31; the terms are the design's.*

## Writes will go through it too

Colin, 2026-12-31: "I would love if reads and writes could both go through it".

**So:** not in the first slice, which only reads.

*Colin, 2026-12-31.*

---

# Decided in building

All of these: *decided in building, ticket t-2e6940f6e574.*

## One ntwk for each host, that only its creator writes

The adapter writes with a key of its own, `ntwk-git`, and the ntwk's genesis names the host. Only events by the genesis's author
count.

**Why:** the ntwk is one witness's account of what GitHub says. Who else may say so is a question for when there's another
adapter. One ntwk for all the repos is one thing to follow; which repos is the reader's to pick. The genesis is always the
same for a key and host, so a node that lost its store makes the same ntwk again, not another.

**So:** anyone can check who said a change was merged, and it's the adapter's word, not GitHub's signature. A reader who doesn't
trust that key doesn't follow the ntwk.

## What's so is the last event about each thing

A change, a check, a review or a branch is as its last event says, last in the ntwk's own order, not by the time in it.

**Why:** then each event says all there is about its thing, a correction is just another event, and every node has the
same answer.

## Only news is written

What's seen is compared with what's so, and an event is written if it says something else. A title that's edited isn't news.

**Why:** webhooks and the looks tell the same things over and over. It also means neither has to know what the other did.

## An answer from just after a branch moved is asked for again

GitHub's API may answer with what was so a few seconds ago. An answer to something asked less than 5 s after a branch was seen to
move is no word on that branch, and a push from a commit the branch wasn't known to be at isn't believed as it stands. Either has
the repo looked at again, some seconds later.

**Why:** else a look that crosses a webhook would write that main moved back. And a missed push would be papered over
with a move that never was.

## Taking webhooks and asking GitHub are two actors

**Why:** GitHub wants an answer in 10 s, and an actor that's asking the API does nothing else meanwhile. And what faces the
internet should hold as little as it can: it has the secret, but not the token, and can't reach GitHub.

**So:** they only share the core, which has neither. If either ends, both are started again.

## It works without webhooks

An address for webhooks is a setting that may be empty. A token isn't.

**Why:** deploying it can begin with nothing public, and everything still comes, some minutes later. The other way round, a
webhook that was lost would be lost for good.

## The repos are a list, in its settings

This answers the design's open question. **Why:** a private repo's news can be read by whoever can reach a node, so following one
is something to say, not a default; and each repo needs a webhook made by hand anyway.

**So:** a repo that's taken off the list gets an event that says it's no longer followed.

## Waiting is a command, and says how it came out

`wait` ends with 0, or with 4 if what was waited for came out otherwise.

**Why:** what agents poll `gh` for is nearly always one of three things: its checks, a merge, a review. A review that only comments
counts as a review, since agents share one GitHub account, and that can't accept its own changes.

## GitHub is in the tests

They run the whole app against a server that's in the test, which answers and signs as GitHub's docs say.

**Why:** they'd need a token and a public address, and use up the limit this is meant to spare.

**So:** they show that it does what the docs say, not that GitHub does.
