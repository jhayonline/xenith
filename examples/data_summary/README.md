# Data summary

A compiled data-oriented example that combines generic functions, immutable
closure captures, collection operations, and explicitly managed SQLite
resources. It filters scores against a captured threshold, adjusts the passing
scores, inserts them with a reused prepared statement, and computes a summary
through a second statement.

From this directory, build and run with Xenith installed:

```sh
xenith build
xenith run
```

The example captures immutable values in closures. Mutable closure captures are
currently rejected by the compiler. Xenith uses reference counting for managed
values and reports closure reference cycles as runtime errors; it does not
collect cycles. Statements and database handles are finalized and closed
explicitly.
