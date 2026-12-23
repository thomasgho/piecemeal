# Examples

## What Piecemeal is for

AI agents often run their tools in [OpenShell](https://github.com/ai-openshell/openshell)
sandboxes. Each sandbox has a network policy: the hosts it may reach. A policy can look safe on its
own and still help leak data together with others.

Say one sandbox may read a customer database and write to a shared Git repository, and another
may read that repository and upload to the internet. Neither policy sends customer data out, but
the two together can: the first copies records into the repository, the second uploads them.

Piecemeal sits at the OpenShell gateway. Before a sandbox is created, or its policy widened, it
checks whether a secret could then reach anywhere outside, through any chain of sandboxes and
shared stores. It refuses the change if so. It records every decision, so it also counts what
sandboxes could have done earlier: a store that may have received a secret keeps it, even after
the sandbox that wrote it is gone.

## Words the examples use

- **Catalog**: a file you write, saying which hosts hold a **secret**, which are **stores**
  (what one sandbox writes there, another can read), and which are **sinks** outside. A host it
  does not list counts as `public`.
- **Policy**: an OpenShell sandbox's network policy, as a YAML file.
- **History**: the record Piecemeal kept at a gateway, a file called `ledger.sqlite`. The examples
  come with a few, so you can try everything without a gateway.
- **`piecemeal check`**: would this policy be approved, after this history? It prints `APPROVE`
  or `REJECT`, and exits with 0 or 1.
- **`piecemeal status`**: what may hold a secret by now (`Exposed`) and what access is in force
  (`Grants`).

A refusal shows the **route** a secret could take: `A → B` means data could move from A to B.
Sandboxes are named `default/NAME`, after OpenShell's default workspace.

## Trying them

Build with `make build` and put `dist/bin` on your `PATH`, or install a package, whose copy of
these folders is in `/usr/share/piecemeal/examples`. Then go into a folder and follow its guide:

1. [shared-store](shared-store/README.md): the case above. Two sandboxes that are each allowed,
   and together would let a secret out through the store they share.
2. [build-and-release](build-and-release/README.md): why the order of events matters. The same
   sandboxes, run in another order, get another answer, and a sandbox that reaches nothing
   outside can be refused.
