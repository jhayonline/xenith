# TCP exchange

A small Xenith TCP client and server that exchange a `ping`/`pong` byte pair.
It demonstrates listening, accepting one connection, connecting to a server,
setting read and write timeouts, and reporting network failures without
terminating the process unexpectedly.

Build from this directory:

```sh
xenith build
```

Start the one-connection server:

```sh
xenith run -- server 127.0.0.1:9000 5000
```

Then, in another terminal, run the client:

```sh
xenith run -- client 127.0.0.1:9000 5000
```

The last argument is the read and write timeout in milliseconds. The server
accepts one client and exits after replying. Both commands default to a
5-second timeout; the server defaults to `127.0.0.1:9000`.

This is a compact example protocol, not a general message framing layer. TCP
is a byte stream, and `std::net.read` returns up to the requested number of
bytes; this demo reads once and uses fixed, very small payloads. A production
protocol should define framing and keep reading until a complete frame arrives.

Socket creation, accept, connect, timeout, and write failures are converted to
`Outcome` values at the network boundary. `std::net` currently reports read
failures as catchable errors, so this example returns the read error message
alongside the bytes. It also avoids returning `Outcome<bytes, E>` from a helper:
that currently loses the received bytes in this compiled path. These are gaps
to address in the network API/compiler before using this as a general-purpose
TCP implementation.
