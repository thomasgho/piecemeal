# Examples

These examples demonstrate how Piecemeal evaluates information flows across multiple
OpenShell sandboxes, accounting for both active policies and historical data exposure.

Each example includes a YAML catalog, OpenShell sandbox policies and recorded SQLite
ledgers representing different fleet states. The ledgers are replayed through the decision
kernel during analysis.

## Prerequisites

Install Piecemeal using the instructions in the [project README](../README.md), then verify
the installation.

```sh
piecemeal doctor
```

Select an example below and run its commands from the corresponding directory. Source
builds and extracted release archives include the `examples/` directory. Package
installations place it at `/usr/share/piecemeal/examples`.

The walkthroughs use offline policy evaluation and require no running OpenShell gateway.

## Walkthroughs

| Example | Demonstrates |
| --- | --- |
| [Shared store](shared-store/README.md) | Indirect exposure through a shared repository and persistent taint after sandbox deletion. |
| [Build and release](build-and-release/README.md) | The effect of sandbox lifecycle ordering, overlapping policies and multi-hop information flows. |

Start with the shared-store example, which introduces the information flow model and
ledger inspection. Build and release extends that model to longer paths and different
execution histories.

## Reading the output

Each `piecemeal check` command evaluates a proposed sandbox policy against one of the
included ledgers without modifying it. Sandboxes are identified by `WORKSPACE/NAME`, using
OpenShell's `default` workspace in these examples.

An `APPROVE` result means the policy is admissible in the modeled fleet state. A
`REJECT PM001` result includes the potential path from a sensitive source to an external
sink. Rejections are expected outcomes in these walkthroughs and return exit code 1.

Use `piecemeal status --state DIR` to inspect the active flows and historical taint recorded
in a ledger.
