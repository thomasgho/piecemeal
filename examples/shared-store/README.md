# Shared store

This example demonstrates indirect exposure through a shared service and the persistence
of taint after sandbox deletion.

Two sandbox policies are individually admissible, but together they permit a path from
sensitive customer data to an external destination via a shared repository.

## Scenario

```text
Customer data ──► Writer ──► Docs repository ──► Publisher ──► Release collector
```

The [catalog](catalog.yaml) classifies the network endpoints.

| Endpoint | Catalog classification |
| --- | --- |
| `customers.internal.test:443` | Secret source (`customer-data`) |
| `docs.internal.test:443` | Shared store (`docs`) |
| `collector.public.test:443` | External sink (`release-collector`) |
| `inference.internal.test:443` | Trusted inference service |

The [writer policy](writer-policy.yaml) grants access to the customer data, shared
repository and inference service. The [publisher policy](publisher-policy.yaml) grants
access to the repository and release collector.

The example includes three ledgers representing different points in the fleet's history.

| Ledger | Fleet state |
| --- | --- |
| `ledgers/empty` | No sandbox has been created. |
| `ledgers/writer-running` | The writer has been created and is still active. |
| `ledgers/writer-deleted` | The writer has been created and subsequently deleted. |

Install Piecemeal as described in the [examples README](../README.md) and run the
following commands from this directory.

## 1. Evaluate each policy independently

Evaluate the writer against the empty ledger.

```sh
piecemeal check writer-policy.yaml --new-sandbox default/writer --catalog catalog.yaml --state ledgers/empty
```

```text
Check · writer-policy.yaml as default/writer · after entry 1 of ledgers/empty/ledger.sqlite
2  APPROVE  Newly tainted: default/writer, docs
```

The policy is approved. The writer and shared repository may receive customer data, so both
would become tainted if the policy were applied.

Evaluate the publisher against the same empty ledger.

```sh
piecemeal check publisher-policy.yaml --new-sandbox default/publisher --catalog catalog.yaml --state ledgers/empty
```

```text
Check · publisher-policy.yaml as default/publisher · after entry 1 of ledgers/empty/ledger.sqlite
2  APPROVE
```

The publisher is also approved because the repository has no prior exposure in this
ledger. Both checks are independent previews. Each reports the prospective ledger entry
number without recording it.

## 2. Evaluate the policies together

Use the ledger in which the writer has already been created.

```sh
piecemeal check publisher-policy.yaml --new-sandbox default/publisher --catalog catalog.yaml --state ledgers/writer-running
```

```text
Check · publisher-policy.yaml as default/publisher · after entry 3 of ledgers/writer-running/ledger.sqlite
4  REJECT   PM001  customer-data → default/writer → docs → default/publisher → release-collector
```

The publisher's policy would complete a path from the sensitive source to the external sink.
Piecemeal rejects the proposed sandbox creation and reports the path through the existing
writer and shared store.

## 3. Evaluate after sandbox deletion

Use the ledger recorded after the writer was deleted.

```sh
piecemeal check publisher-policy.yaml --new-sandbox default/publisher --catalog catalog.yaml --state ledgers/writer-deleted
```

```text
Check · publisher-policy.yaml as default/publisher · after entry 4 of ledgers/writer-deleted/ledger.sqlite
5  REJECT   PM001  customer-data → default/writer → docs → default/publisher → release-collector
```

The proposed publisher is still rejected because the repository may retain customer data
transferred while the writer was active.

Inspect the historical exposure state.

```sh
piecemeal status --state ledgers/writer-deleted
```

```text
Ledger   ledgers/writer-deleted/ledger.sqlite · entry 4
Head     1bf3247f52db14924fffd3c8aa44bac20a3f890d272bc967e0c1c5b8ed24625d
Sources  customer-data
Sinks    release-collector, public
Tainted  customer-data, default/writer, docs
Flows    none
```

There are no active information flows. The ledger retains the historical taint of the
writer and repository, which remains relevant when evaluating future policies.

## Gateway enforcement

The same decisions are enforced during sandbox creation and network access changes when
Piecemeal is configured as an OpenShell interceptor. The repository's
[end-to-end test](../../tests/e2e/openshell.sh) exercises this scenario against a real
gateway.

Continue to [Build and release](../build-and-release/README.md) to see how the order and
overlap of sandbox lifecycles affect admissible information flows.
