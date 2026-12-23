# Examples

Each folder is a small fleet: a catalog, its sandbox policies, and ledgers that Piecemeal
recorded for it at an OpenShell gateway. With them you can try Piecemeal without a gateway. Read
[the README](../README.md) first for what Piecemeal does and the words used here.

Build with `make build` and put `dist/bin` on your `PATH`, or install a package, which puts these
folders in `/usr/share/piecemeal/examples`. Then go into a folder and follow its guide:

1. [shared-store](shared-store/README.md): two sandboxes that are each allowed, and together
   would let a secret out through the store they share.
2. [build-and-release](build-and-release/README.md): why the order of events matters. The same
   sandboxes, run in another order, get another answer, and a sandbox that reaches nothing
   outside can be refused.

Sandboxes are named `default/NAME`, after OpenShell's default workspace.
