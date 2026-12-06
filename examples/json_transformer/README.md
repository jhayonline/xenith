# JSON transformer

A small Xenith command line program that reads a JSON object, escapes its
`name` field, adds `2` to its integer `score` field, and writes a new file.
It exercises process arguments, file I/O, JSON decoding and escaping,
collections, and catchable runtime errors.

From this directory, build and run it with Xenith installed:

```sh
xenith build
./target/host/debug/json_transformer input.json output.json
cat output.json
```

When working from the Xenith repository, replace `xenith build` with
`../../target/debug/xenith build`.

The example input produces:

```json
{"name":"Ada \"Countess\" Lovelace","score":42}
```

The input must be a JSON object with a string `name` and integer `score`. The
executable takes exactly two arguments: the input path and output path.
