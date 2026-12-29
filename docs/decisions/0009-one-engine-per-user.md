# 0009. One engine per user

Date: 2026-12-29. Status: accepted.

## Context

The engine is to run as its own process, on the user's machine or on a server or cluster, with
the desktop app as its client ([#1164](https://github.com/gargouille-dev/gargouille/issues/1164),
[research](../research/2026-12-29-remote-engine-and-sandboxes.md)). On a server, it could serve
one person or several.

Most of what the engine holds and works out belongs to one person:
- what needs the user, worked out against their identity on each connection;
- the notifications already sent;
- their tokens, which decide what it reads and what it writes in their name;
- their done items, views, review drafts, briefs, model spend and sessions;
- the provider keys their agents use.

## Options

| | What changes | What it gives |
|---|---|---|
| One engine serving several users | An owner on every table, source, secret, session and sandbox; who may see what; quotas per user | One process for a team |
| One engine per user | Nothing in the store or the sources | A team runs one engine each, as JupyterHub or Coder run one server or workspace each |

## Decision

One engine per user. A team on a cluster runs one engine for each person, sharing the
cluster's nodes, warm pools and image caches. A hub in front (one sign-in through the company's
identity provider, starting each person's engine and routing to it) can come later, without
changing the engine.

An engine reachable over a network is still authenticated, even for one user: it starts agents
with that user's tokens. Each device is paired and holds its own token, which can be revoked.

## Consequences

- The store, the sources and the secrets keep no notion of a user.
- The protocol carries a bearer token from the start, so a hub can issue them later.
- Sandboxes are labelled with their engine and owner, even with one owner, so several engines
  can share a cluster.
- Team features (seeing a colleague's sessions, handing one over) are a layer above the engines,
  not a change to them.
