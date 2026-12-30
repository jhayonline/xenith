# JSON transformer

A small Xenith command line program that reads a JSON object, escapes its
`name` field, adds `2` to its integer `score` field, and pretty-prints the
result to the terminal and a new file.
It exercises process arguments, file I/O, JSON decoding, escaping and pretty
formatting, collections, and explicit `Outcome` handling for JSON and file
errors.
The program reads the object into a struct with `deserialize<Player>(text)`,
changes it, and writes it with `serialize` and `format` of `std::json`.

From this directory, build and run it with Xenith installed:

```sh
xenith build
xenith run -- input.json output.json
cat output.json
```

When working from the Xenith repository, prefix both `xenith` commands with
`../../target/debug/`.

The example input produces:

```json
{
  "name": "Ada \"Countess\" Lovelace",
  "score": 42
}
```

The input must be a JSON object with a string `name` and integer `score`. The
executable takes exactly two arguments: the input path and output path.
