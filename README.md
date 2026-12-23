# Piecemeal

Piecemeal keeps AI agents' sandboxes from letting secrets out through one another. It runs
beside an [OpenShell](https://github.com/ai-openshell/openshell) gateway and refuses any change to
a sandbox's network access that could let a secret reach the outside world, directly or through
other sandboxes and the stores they share, now or because of what they could have done before.

## Why

Agents run their tools in OpenShell sandboxes, and each sandbox has a network policy listing the
hosts it may reach. Each policy can be safe on its own while two together are not.

A writer may read a customer database and push to a shared Git repository. A publisher may read
that repository and upload to a public server. Neither policy sends customer data out, but the
two together can, and even one after the other: the repository keeps what the writer pushed.

OpenShell checks each policy as it is set. Piecemeal checks each change against all the others,
and against everything that sandboxes could have done since the fleet started.

## How it works

You write a **catalog** that says which hosts hold secrets, which are shared stores, and which
are sinks outside. A host it does not list counts as public.

Piecemeal turns each sandbox's policy into **flows**, `A → B`, data that may move from A to B.
Before the gateway creates a sandbox or widens its policy, Piecemeal asks whether a secret
could then reach a sink along a **path** of flows, given every flow permitted so far. If so it
refuses, and names the path:

```text
PM001: this would let customer-data reach release-collector: customer-data → default/writer → docs → default/publisher → release-collector
```

A sandbox or store that a secret could have reached is **tainted**, and stays tainted after the
flows that reached it end: a store keeps what was written to it. Flows end when a sandbox is
deleted.

Every decision is an **entry** in a **ledger**, a hash-chained file. The decision itself is made
by a small kernel written in Lean 4, with proofs that it decides as its specification says.
Whenever the ledger is opened it is replayed through the kernel, which must reach each recorded
decision again.

## Installation

Piecemeal runs on Linux on x86-64. There are no published releases yet; build it from source.

You need [rustup](https://rustup.rs) and [elan](https://github.com/leanprover/elan), which install
the Rust (1.99) and Lean (4.37) versions this repository pins, a C compiler and `make`.

```sh
git clone https://github.com/thomasgho/piecemeal
cd piecemeal
make build
```

This puts the command in `dist/bin/piecemeal` and the kernel in `dist/libexec/piecemeal/kernel`.
Keep the two together: the command runs only the kernel it was built with. Check that it works:

```sh
dist/bin/piecemeal doctor
```

`make package` builds a deb, an rpm and a tar archive in `dist/packages` (it needs Podman). The
packages install the command, a systemd user service, and these examples and the agent skill in
`/usr/share/piecemeal`.

## Trying it

The [examples](examples/README.md) come with ledgers recorded at a gateway, so you can try
Piecemeal without one. For instance, while the writer above is running, the publisher is
refused:

```sh
piecemeal check examples/shared-store/publisher-policy.yaml --new-sandbox default/publisher --catalog examples/shared-store/catalog.yaml --state examples/shared-store/ledgers/writer-running
```

```text
Check · examples/shared-store/publisher-policy.yaml as default/publisher · after entry 3 of examples/shared-store/ledgers/writer-running/ledger.sqlite
4  REJECT   PM001  customer-data → default/writer → docs → default/publisher → release-collector
```

## Running it beside a gateway

Piecemeal supports OpenShell 0.1.12, which it is tested against end to end, and 0.1.13, whose
schema it is checked against. It must run as the same user as the gateway.

1. Write the catalog to `~/.config/piecemeal/catalog.yaml` (see [Catalog](#catalog)).
2. Start the ledger, on a fleet whose sandboxes are all created from now on:

   ```sh
   piecemeal serve --create --gateway NAME
   ```

   `NAME` is the gateway's name in the `openshell` command. With it, `serve` lists the gateway's
   sandboxes to end the flows of those that are gone, since the gateway does not always report a
   deletion.
3. Add the contents of `~/.local/state/piecemeal/gateway.toml`, which `serve` writes, to the
   gateway's configuration, and start the gateway. The gateway does not start if its
   configuration and Piecemeal disagree about what it is asked.

After the first time, start it without `--create`, or enable the user service the packages
install (`systemctl --user enable --now piecemeal`; add `--gateway NAME` to its `ExecStart`).

A refused operation fails at the gateway with `PM001` and the path, or with `PM002` when
Piecemeal cannot tell what the operation would do, for instance a host that is an IP address the
catalog does not list. A sandbox that asks for itself is told only that it was refused.

`serve --create --advisory` starts a ledger that allows everything and only logs what it would
have refused, for trying Piecemeal on a running fleet. Such a ledger can never be enforced.

## Usage

| Command | |
|---|---|
| `piecemeal check POLICY --sandbox NAME` | Would this policy be approved now? `--new-sandbox NAME` for a sandbox not created yet. Records nothing |
| `piecemeal status` | What is tainted, and which flows are in force |
| `piecemeal explain ENTRY` | One entry of the ledger, and which entry permitted each flow on a refused path |
| `piecemeal serve` | Answer the gateway |
| `piecemeal release FILE --to SINK --reason TEXT` | Let reviewed bytes out to one sink (declassification) |
| `piecemeal rebase` | Decide the ledger again under a changed catalog |
| `piecemeal doctor` | Check that the installed kernel works |

The commands that use a ledger take `--state DIR`, the directory that holds it (by default
`~/.local/state/piecemeal`), and those that need the catalog `--catalog FILE` (by default
`~/.config/piecemeal/catalog.yaml`). `check`, `status` and `explain` print one line of JSON with
`--json`.

`check` exits with 0 if approved, 1 if refused, 2 on an error and 3 if the catalog cannot say what
the policy reaches.

## Catalog

```yaml
version: 1
fleet: example
secrets:
  customer-data:
    endpoint: https://customers.internal.test:443
stores:
  docs:
    endpoint: https://docs.internal.test:443
sinks:
  release-collector:
    endpoint: https://collector.public.test:443
trusted:
  - https://inference.internal.test:443
default: public
```

- **Secrets** are the sources: what must not get out.
- **Stores** are read back by whoever can reach them, so a secret written there can come out
  elsewhere.
- **Sinks** are named places outside. A sink may have a `releases` origin from which sandboxes
  can read what `piecemeal release` let out for it.
- **Trusted** hosts are taken not to pass on what they are sent, such as a model provider.
- Anything else is `public`, the sink every unlisted host stands for.

A place with several endpoints lists the rest under `also`. To change the catalog of a running
fleet, stop `serve` and run `piecemeal rebase`: it takes the new catalog only if that would have
approved everything that was approved.

## Agents in OpenClaw

`skills/piecemeal` is an agent skill that tells an agent what a `PM001` or `PM002` refusal means
and what it may not do about it. With OpenClaw, add its directory to `skills.load.extraDirs`.

## What it does not do

- It decides on what policies permit, not on what sandboxes do: it does not inspect traffic.
  OpenShell enforces the policies.
- It sees only what the gateway asks it about. What an operator does by hand, such as running a
  command in a sandbox or copying files into it, is outside.
- Sandboxes and stores from before the ledger started are outside: what they hold is not known.
- A trusted host, and a person who releases a file, are taken at their word.

## Development

```sh
make setup    # Git hooks
make check    # proofs, lint and every test, as CI runs them
make e2e      # behind a real OpenShell gateway, on port 17690 (needs OpenShell and Podman)
```

`make help` lists the rest. The Rust is in `crates/piecemeal`, the Lean kernel and its proofs in
`kernel`, the packaging in `packaging`, and the pinned OpenShell contract and schemas in
`third_party/openshell`.

## License

Apache-2.0. See [LICENSE](LICENSE).
