# A shared store

How two sandboxes that are each allowed can together let a secret out. New to Piecemeal? Read
[the introduction](../README.md) first.

A writer reads customer records and writes to the docs. A publisher reads the docs and posts to
a collector outside. Neither policy, alone, lets customer records out.

`catalog.yaml` says what each place in the policies is:

- `customers.internal.test` holds a secret, `customer-data`.
- `docs.internal.test` is a store: what is written there can be read back.
- `collector.public.test` is a sink, `release-collector`.
- `inference.internal.test`, the model provider, is trusted: what is sent there is taken not to
  come out again.

A host the catalog does not list counts as `public`.

## 1. Each policy alone

In `ledgers/empty` nothing has run yet. Either sandbox may be created. `--new-sandbox` names a
sandbox the ledger does not have yet, and `--state` is the folder that holds the ledger:

```sh
piecemeal check writer-policy.yaml --new-sandbox default/writer --catalog catalog.yaml --state ledgers/empty
```

```text
Check · writer-policy.yaml as default/writer · after entry 1 of ledgers/empty/ledger.sqlite
2  APPROVE  Newly tainted: default/writer, docs
```

`2` is the entry this change would get in the ledger. `Newly tainted` lists what could then hold
customer records: the writer, and the docs it writes to. The publisher alone is allowed too:

```sh
piecemeal check publisher-policy.yaml --new-sandbox default/publisher --catalog catalog.yaml --state ledgers/empty
```

```text
Check · publisher-policy.yaml as default/publisher · after entry 1 of ledgers/empty/ledger.sqlite
2  APPROVE
```

## 2. Both

In `ledgers/writer-running` the writer was created. Now the publisher is refused, and the
reason is the path the records could take:

```sh
piecemeal check publisher-policy.yaml --new-sandbox default/publisher --catalog catalog.yaml --state ledgers/writer-running
```

```text
Check · publisher-policy.yaml as default/publisher · after entry 3 of ledgers/writer-running/ledger.sqlite
4  REJECT   PM001  customer-data → default/writer → docs → default/publisher → release-collector
```

## 3. After the writer is gone

In `ledgers/writer-deleted` the writer was deleted. The publisher is still refused: the docs
may hold what the writer wrote.

```sh
piecemeal check publisher-policy.yaml --new-sandbox default/publisher --catalog catalog.yaml --state ledgers/writer-deleted
```

```text
Check · publisher-policy.yaml as default/publisher · after entry 4 of ledgers/writer-deleted/ledger.sqlite
5  REJECT   PM001  customer-data → default/writer → docs → default/publisher → release-collector
```

`status` shows what is tainted, and which flows are still in force:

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

## At a gateway

`piecemeal serve` asks the same question each time OpenShell is about to create a sandbox or
widen its policy, refuses what would let a secret reach a sink, and records the answer. The
ledgers here are such records. `tests/e2e/openshell.sh` runs this fleet behind a real gateway.
