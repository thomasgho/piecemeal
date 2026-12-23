# Build and release

Why Piecemeal remembers what ran before, and why a sandbox can be refused for what others may
do. New to Piecemeal? Read [the introduction](../README.md) first, then
[shared-store](../shared-store/README.md).

A builder reads git and writes the build cache. A debug agent reads the production database and
git. A packager reads the build cache and uploads to a public registry. Each policy, alone, is
allowed.

`catalog.yaml` says that `db.internal.test:5432` holds a secret, `prod-db`, and that
`git.internal.test` and `cache.internal.test` are stores. The registry, `upload.pypi.org`, is not
listed, so it counts as `public`.

## 1. One after the other

In `histories/sequential` the builder ran and was deleted, then the debug agent ran and was
deleted. The packager is allowed:

```sh
piecemeal check packager-policy.yaml --new-sandbox default/packager --catalog catalog.yaml --state histories/sequential
```

```text
Check · packager-policy.yaml as default/packager · after revision 7 of histories/sequential/ledger.sqlite
8  APPROVE
   Not in the catalog, so taken to hold no secret: upload.pypi.org:443
```

The builder was gone before the debug agent could write anything from the database to git.

## 2. At the same time

In `histories/overlapping` the same two ran at the same time, and were then deleted. Nothing is
running in either history, yet here the packager is refused:

```sh
piecemeal check packager-policy.yaml --new-sandbox default/packager --catalog catalog.yaml --state histories/overlapping
```

```text
Check · packager-policy.yaml as default/packager · after revision 7 of histories/overlapping/ledger.sqlite
8  REJECT   PM001  prod-db → default/debug-agent → git → default/builder → build-cache → default/packager → public
   public here is upload.pypi.org:443
```

While both ran, the builder could copy what the debug agent wrote to git into the build cache.
The build cache is among what may hold the secret:

```sh
piecemeal status --state histories/overlapping
```

```text
Ledger   histories/overlapping/ledger.sqlite · revision 7
Head     c9630ff458e9cb6311aac3365da2f9d2ae094a48f8810f2eccd1d74d85e89c0b
Sources  prod-db
Sinks    public
Exposed  prod-db, default/debug-agent, git, default/builder, build-cache
Grants   none
```

A check of what is running now would allow the packager both times. A check of every policy
ever given would refuse it both times.

## 3. A bridge

In `histories/bridged` the builder and the packager are running. The debug agent reaches nothing
outside, and is refused all the same:

```sh
piecemeal check debug-agent-policy.yaml --new-sandbox default/debug-agent --catalog catalog.yaml --state histories/bridged
```

```text
Check · debug-agent-policy.yaml as default/debug-agent · after revision 5 of histories/bridged/ledger.sqlite
6  REJECT   PM001  prod-db → default/debug-agent → git → default/builder → build-cache → default/packager → public
```

Once the builder is deleted, the debug agent is allowed. A builder created after that is
refused, since git may then hold what the debug agent read. `tests/e2e/build-and-release.sh`
does this behind a real OpenShell gateway.
