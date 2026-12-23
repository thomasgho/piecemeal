# Examples

Each folder is a small fleet: a catalog, the sandbox policies, and histories of the fleet as
Piecemeal's interceptor recorded them at an OpenShell gateway. You need only `piecemeal`, no
gateway. Run the commands from inside the folder.

1. [shared-store](shared-store/README.md): two sandboxes that are each allowed, and together
   would let a secret out through the store they share.
2. [build-and-release](build-and-release/README.md): why Piecemeal keeps a history. The same
   sandboxes, run in another order, get another answer, and a sandbox that reaches nothing
   outside can be refused.
