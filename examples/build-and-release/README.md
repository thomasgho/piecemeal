# Build and release

This example demonstrates how the order and overlap of sandbox lifecycles affect
information flow decisions. Identical sandbox policies may be admissible under one fleet
history and rejected under another.

It extends the [shared-store example](../shared-store/README.md) to a software build
pipeline with multiple shared services.

## Scenario

Three agents have access to different parts of a build and release pipeline.

```text
Production database
        │
        ▼
    Debug agent
        │
        ▼
   Git repository ──► Builder ──► Build cache ──► Packager ──► Public registry
```

| Sandbox | Network access |
| --- | --- |
| [Builder](builder-policy.yaml) | Git repository and build cache |
| [Debug agent](debug-agent-policy.yaml) | Production database and Git repository |
| [Packager](packager-policy.yaml) | Build cache and public package registry |

The [catalog](catalog.yaml) declares the production database
(`db.internal.test:5432`) as the secret source `prod-db`, and the Git repository and
build cache (`git.internal.test:443` and `cache.internal.test:443`) as shared stores.
The package registry (`upload.pypi.org:443`) is unlisted, so Piecemeal classifies it as
the default `public` sink.

Any of the three policies is individually admissible in an empty fleet.

Install Piecemeal as described in the [examples README](../README.md) and run the
following commands from this directory.

## 1. Sequential sandbox lifecycles

The `ledgers/sequential` ledger records the following sequence.

1. The builder is created and subsequently deleted.
2. The debug agent is created and subsequently deleted.

Evaluate the packager's policy against this history.

```sh
piecemeal check packager-policy.yaml --new-sandbox default/packager --catalog catalog.yaml --state ledgers/sequential
```

```text
Check · packager-policy.yaml as default/packager · after entry 7 of ledgers/sequential/ledger.sqlite
8  APPROVE
   Not in the catalog, so taken to hold no secret: upload.pypi.org:443
```

The builder was deleted before the debug agent could introduce sensitive data into the
Git repository. By the time the repository became tainted, no permitted flow to the
build cache remained. The packager can therefore access the cache and the public
registry.

## 2. Overlapping sandbox lifecycles

The `ledgers/overlapping` ledger records a different sequence.

1. The builder is created.
2. The debug agent is created while the builder is active.
3. Both sandboxes are deleted.

Evaluate the same packager policy.

```sh
piecemeal check packager-policy.yaml --new-sandbox default/packager --catalog catalog.yaml --state ledgers/overlapping
```

```text
Check · packager-policy.yaml as default/packager · after entry 7 of ledgers/overlapping/ledger.sqlite
8  REJECT   PM001  prod-db → default/debug-agent → git → default/builder → build-cache → default/packager → public
   public here means upload.pypi.org:443
```

The overlapping policies permitted sensitive data to move from the production database
through Git and the builder into the build cache. That cache may retain the data even
after both sandboxes have been deleted.

Inspect the ledger.

```sh
piecemeal status --state ledgers/overlapping
```

```text
Ledger   ledgers/overlapping/ledger.sqlite · entry 7
Head     c9630ff458e9cb6311aac3365da2f9d2ae094a48f8810f2eccd1d74d85e89c0b
Sources  prod-db
Sinks    public
Tainted  prod-db, default/debug-agent, git, default/builder, build-cache
Flows    none
```

Both histories have no active flows at the point of evaluation. Only the overlapping
history permits a transfer of sensitive data to the cache, which accounts for the
different decisions.

## 3. Connecting a sensitive source to an existing path

The `ledgers/bridged` ledger contains an active builder and packager. Their combined
policies permit data to flow from Git through the build cache to the public registry.

Evaluate the debug agent's policy against this fleet.

```sh
piecemeal check debug-agent-policy.yaml --new-sandbox default/debug-agent --catalog catalog.yaml --state ledgers/bridged
```

```text
Check · debug-agent-policy.yaml as default/debug-agent · after entry 5 of ledgers/bridged/ledger.sqlite
6  REJECT   PM001  prod-db → default/debug-agent → git → default/builder → build-cache → default/packager → public
```

The debug agent's network policy contains only internal endpoints. Its creation would
nevertheless establish a path from the production database to the public registry via
the two existing sandboxes.

Deleting the builder would remove the active flows from Git to the build cache,
allowing the debug agent to be created. A subsequent builder creation would then be
rejected because Git may contain sensitive data and the packager still has access
to the cache.

## Gateway enforcement

The [end-to-end test](../../tests/e2e/build-and-release.sh) exercises this scenario against
an OpenShell gateway, including the effect of deleting the builder on later decisions.
See the [deployment guide](../../README.md#deployment) for interceptor configuration.
