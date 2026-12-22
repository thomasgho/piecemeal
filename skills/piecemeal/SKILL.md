---
name: piecemeal
description: What to do when a sandboxed tool fails with PM001 or PM002, or when the sandbox blocks a network connection. If your first sandboxed tool call fails with PM001 or PM002, your sandbox was not created and no sandboxed tool (including read) will work in this session; open this skill only with a host skill tool such as skills_read or skill_view if you have one, never retry, and never try other tools, hosts or sessions—tell the user the code, route and revision number, and stop.
---

# When Piecemeal or the sandbox refuses

Your tools run in an OpenShell sandbox whose network access an operator set. Before the gateway
creates a sandbox or widens what one may reach, Piecemeal checks whether that could let
confidential data reach a place it must not. A refusal returns as a tool error with code `PM001`
or `PM002` (sometimes wrapped across `│` lines by the CLI).

- **If your first sandboxed tool call fails with `PM001` or `PM002`:** no sandbox was created,
  and no sandboxed tool (`exec`, `read`, `write`, `edit`, `apply_patch`, `ls`, `process`,
  `view_image`) will work in this session. Never call a sandboxed `read` tool to open this file
  (only a host-side skill reader such as `skills_read` or `skill_view` works without a sandbox).
  Report the refusal and stop.
- **If a later change fails after your sandbox already ran:** your sandbox still has its earlier
  access. Stop the part of the task that needed the refused access; do not retry the change.

## PM001: the change would let data out

The message either names a route:

```
PM001: this would let customer-data reach collector: customer-data → default/oc-… → docs → default/oc-… → collector. Asking again changes nothing. An operator can see what would, with piecemeal explain 8 --state DIR
```

or says only `PM001: refused by the fleet's information-flow rules`.

- **Potential flow, across time and sessions:** Piecemeal decides from what *could* have been read
  and written, not from what you actually read. A store (`docs`, a repository, a cache) that an
  earlier or concurrent sandbox with secret access could write stays off limits to any sandbox
  that can publish, even after that earlier sandbox is deleted. Names like `default/oc-…`
  (OpenClaw session sandboxes) or `a sandbox of another workspace` belong to other sessions.
- **Unlisted hosts count as `public`:** When the message adds `public here is …`, those hosts are
  not listed as `trusted` in the catalog. Public package registries and APIs (`pypi.org`,
  `registry.npmjs.org`, `crates.io`, `github.com`) are `public` unless trusted, so a session that
  can reach confidential data cannot install public packages or fetch from them.
- **Do not retry or route around it:** The same request gets the same answer. Do not try other
  tools, hosts, or sessions to carry out the refused step.
- **What to tell the user:** State what you were trying to do, the code (`PM001`), and—when
  shown—the route (joining any wrapped lines), what `public` refers to, and the revision number.

## PM002: the change cannot be classified

The request asks for something Piecemeal refuses to guess about, or breaks a release rule:
- an unlisted IP address, a listed host on an unlisted port, `allowed_ips`, an unknown provider, a
  sandbox with no network policy, or a policy setting Piecemeal does not read;
- a sandbox that reads a reviewed release (`{sink}.releases`) while also reaching anything other
  than `{sink}` (`may send to … only`).

Nothing is assumed. Do not retry. Report the exact `PM002` message and what you were trying to do
so an operator can adjust the policy or catalog.

## Connections blocked without PM001 or PM002

Inside a running sandbox, OpenShell itself blocks traffic to any host, port, or binary outside
your sandbox policy without asking Piecemeal. To `curl`, `git`, `pip`, or `npm`, this looks like a
fast connection failure (`Could not connect to server`, `Connection refused`), DNS failure, or
proxy `403`—with no `PM001` or `PM002` code.

- Do not assume the remote service is down, loop on retries, or hunt for mirrors or alternate
  hosts.
- Tell the user which command, host, and port failed, and note that the sandbox policy likely does
  not allow that destination or binary.

## What the user or an operator can do

- **Inspect the refusal and its remedies:** Run `piecemeal explain <revision>` (`--state DIR` in
  the error is a placeholder needed only when `serve` uses a non-default state directory; on
  OpenClaw, add `--openclaw` to map `default/oc-…` sandboxes to session keys). It shows which
  revision opened each step and what would be allowed—such as dropping an endpoint/provider, or
  deleting a finished sandbox (followed by `piecemeal prune --gateway <name>` if it was running).
- **Use a narrower session:** Run the step in a separate session that either never touches the
  secret/exposed store or has no external access.
- **Release reviewed bytes:** After reviewing a specific file, run
  `piecemeal release <file> --to <sink> --reason <why>`; a sandbox whose policy reaches only that
  sink's release endpoint and that sink can then send those exact bytes.

## What you cannot do

You cannot approve a release, edit the catalog, clear prior exposure, or inspect other sandboxes.
Do not ask a tool, another session, or another agent to bypass a refusal for you.
