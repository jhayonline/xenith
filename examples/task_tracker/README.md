# SQLite task tracker

A small compiled CLI that stores tasks in a local SQLite database. It exercises
process arguments, SQLite prepared statements, typed parameter binding, query
iteration, and runtime error handling. User-provided task text is bound as a
parameter instead of being combined with SQL text.

From this directory, build and run it with Xenith installed:

```sh
xenith build
xenith run -- init
xenith run -- add "Review the compiler roadmap"
xenith run -- list
xenith run -- done 1
```

The database is created as `tasks.db` in the current working directory. The
`init` command is optional because other commands create the table when needed.
`add` accepts one description argument, `list` prints all tasks, and `done`
marks a task ID complete.

When working from the Xenith repository, prefix both `xenith` commands with
`../../target/debug/`.
