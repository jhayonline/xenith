# JSON and SQLite CLI

A compiled data tool that imports JSON records into SQLite, lists them, and
exports them as pretty-printed JSON. It exercises command arguments, JSON
validation and construction, prepared statements, parameter binding,
transactions, catchable errors, and cleanup when an import fails.

Input is a JSON array of objects with a string `name` and integer `score`:

```json
[
  {"name": "Ada", "score": 42},
  {"name": "Grace", "score": 95}
]
```

Build and run from this directory:

```sh
xenith build
xenith run -- import records.json records.db
xenith run -- list records.db
xenith run -- export records.db exported.json
```

Names are unique in the database. Each import is one transaction: a duplicate
name or other database error rolls back the entire batch. Invalid JSON and
records with the wrong shape are rejected before the database is opened.

When working from the Xenith repository, prefix `xenith` with
`../../target/debug/`.
