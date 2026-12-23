<p align="center">
  <img src=".github/logo.png" alt="Piecemeal" width="140">
</p>

<h1 align="center">Piecemeal</h1>

<p align="center">
  <a href="https://github.com/thomasgho/piecemeal/actions/workflows/ci.yml"><img src="https://github.com/thomasgho/piecemeal/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI"></a>
  <a href="https://github.com/thomasgho/piecemeal/releases/latest"><img src="https://img.shields.io/github/v/release/thomasgho/piecemeal" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/thomasgho/piecemeal" alt="License"></a>
</p>

**Piecemeal provides information flow control for fleets of AI agent sandboxes.**

Each sandbox in an [OpenShell](https://github.com/ai-openshell/openshell) fleet has a network
policy: the services it may reach. Policies that each look safe can still open a path from a
secret to a service outside the fleet:

- **Across sandboxes.** Sandboxes share stores such as Git repositories and build caches.
  One agent can write a secret to a store that another agent reads and sends out.
- **Across time.** A store keeps what was written to it after the sandbox that wrote it is
  deleted. A new policy can be unsafe because of access granted earlier.

Piecemeal runs as an interceptor in the OpenShell gateway and checks every policy change
against the other sandboxes and their history. It rejects a change that would open such a
path before the change takes effect. A Lean 4 kernel with machine-checked proofs makes each
decision, and a hash-chained ledger records it.

## Example

A writer agent reads customer data and writes to a shared repository. Later the writer is
deleted and a publisher agent, which reads the repository and uploads to a public server, is
proposed. Each policy is safe on its own, but the repository may still hold customer data,
so Piecemeal rejects the publisher.

```text
Customer data ──► Writer agent ──► Shared repository ──► Publisher agent ──► Public server
```

## Installation

On Debian, Ubuntu, Fedora or RHEL (x86-64):

```sh
curl -LsSf https://raw.githubusercontent.com/thomasgho/piecemeal/main/install.sh | sh
```

This installs the latest release. Set `PIECEMEAL_VERSION` to choose another.

On other Linux distributions with glibc 2.28 or later, download the archive from
[GitHub Releases](https://github.com/thomasgho/piecemeal/releases/latest), extract it and add
its `bin` directory to your `PATH`.

### Building from source

Requires [rustup](https://rustup.rs), [elan](https://github.com/leanprover/elan), a C compiler
and Make.

```sh
git clone https://github.com/thomasgho/piecemeal.git
cd piecemeal
make build
export PATH="$PWD/dist/bin:$PATH"
```

## Quickstart

The [examples](examples/README.md) run on bundled policies and recorded ledgers, with no
OpenShell gateway. Start with the [shared-store example](examples/shared-store/README.md).

## Deployment

Piecemeal works with OpenShell 0.1.12 to 0.1.14. Run it as the same user as the gateway, on
a fleet whose sandboxes and stores are all new: Piecemeal cannot know what existing ones
already hold.

1. Write a [catalog](#configuration) to `~/.config/piecemeal/catalog.yaml`.
2. With the gateway stopped, create the ledger and start Piecemeal, where `NAME` is the
   gateway's name in `openshell gateway list`:

   ```sh
   piecemeal serve --create --gateway NAME
   ```

3. Give the gateway Piecemeal's configuration and start it:

   ```sh
   install -d -m 700 ~/.config/openshell/gateway.d
   install -m 600 ~/.local/state/piecemeal/gateway.toml ~/.config/openshell/gateway.d/90-piecemeal.toml
   systemctl --user start openshelld
   ```

From then on, run Piecemeal as a service, which starts before the gateway: stop the one in
the terminal and run `systemctl --user enable --now piecemeal@NAME`.

To try Piecemeal on an existing fleet, add `--advisory --state DIR` in step 2 and install
`DIR/gateway.toml` in step 3. It then logs what it would reject and lets everything through.

## Configuration

Create a YAML catalog using the [shared-store catalog](examples/shared-store/catalog.yaml)
as a template.

| Field | Purpose |
| --- | --- |
| `secrets` | Sensitive data sources |
| `stores` | Shared services that receive and retain data |
| `sinks` | External destinations that secrets must not reach |
| `trusted` | Services assumed to preserve confidentiality |
| `default: public` | Default sink for unlisted hostnames |

Write endpoints as `https://` or `http://` URLs; the port defaults to 443 or 80. Secrets
and stores can list more endpoints under `also`. A sink can name a `releases` origin, from
which sandboxes read the files released to it. A policy that reaches an IP address the
catalog does not list, or a listed host on a port it does not list, is unresolved.

The catalog defaults to `~/.config/piecemeal/catalog.yaml` and the state directory to
`~/.local/state/piecemeal`, following `XDG_CONFIG_HOME` and `XDG_STATE_HOME`. Override them
with `--catalog FILE` and `--state DIR`.

To change the catalog, stop Piecemeal, edit the file and run `piecemeal rebase`. The rebase
succeeds only if every earlier approval still holds under the new catalog, and every
endpoint that may hold a secret is still listed as tainted.

## CLI reference

| Command | Description |
| --- | --- |
| `piecemeal check POLICY` | Preview a policy change with `--sandbox NAME` or `--new-sandbox NAME`. |
| `piecemeal status` | Inspect active flows and tainted nodes. |
| `piecemeal explain ENTRY` | Inspect a ledger entry and its decision provenance. |
| `piecemeal serve` | Run the OpenShell interceptor. |
| `piecemeal release FILE --to SINK --reason TEXT` | Declassify a reviewed file for one sink: record it and stage it for serving. |
| `piecemeal rebase` | Re-evaluate the ledger with an updated catalog. |
| `piecemeal doctor` | Verify the installed kernel. |

The interceptor rejects with `PM001` when a secret could reach a sink, and with `PM002`
when it cannot tell what an operation would allow, such as creating a child sandbox. A
request made from inside a sandbox gets the code without the path, so it learns nothing
about the rest of the fleet.

Sandbox names use `WORKSPACE/NAME`. `check` reads only the policy file, so it leaves out
access that OpenShell providers add. The `check`, `status` and `explain` commands support
`--json`. See `piecemeal --help` for all options and exit codes.

For OpenClaw, add the [agent skill](skills/piecemeal/SKILL.md) directory to
`skills.load.extraDirs` to guide agents in responding to policy rejections.

## Security model

The [formal semantics](kernel/Piecemeal/Semantics.lean) and
[Lean proofs](kernel/Piecemeal/Proofs/) establish that approved policy changes preserve
the model's security invariant and that each kernel rejection has a valid information
flow path. The ledger is replayed through the kernel to verify recorded decisions.

The guarantees depend on the following assumptions.

- OpenShell enforces network policies and exposes relevant operations to Piecemeal.
- The catalog accurately classifies endpoints and their aliases. Unlisted hostnames are
  assumed to hold no secrets.
- Initial sandboxes and stores have no undeclared historical exposure.
- Trusted services keep what they receive confidential.
- Operators and the state directory are trusted, and whoever releases a file has reviewed it.

Piecemeal reasons about what policies permit, not about the traffic that actually flows. The
kernel is verified; the Rust code that turns OpenShell requests into flows is tested, not
verified. Out-of-band actions, such as an operator copying files into a sandbox, are outside
the model.

## Development

```sh
make setup         # Install Git hooks
make check         # Build, proofs, lint and tests
make dependencies  # Audit dependencies
make e2e           # End-to-end tests (OpenShell, Podman, OpenClaw)
```

The [Rust service and CLI](crates/piecemeal) and [Lean kernel](kernel) are developed in the
same repository. Run `make help` for additional targets.

## License

[Apache-2.0](LICENSE).
