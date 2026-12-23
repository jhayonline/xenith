# HTTP hello

A hello world HTTP server written on `std::net`, for measuring how many
requests per second Xenith can answer. `GET /` gets `Hello, World!`; any
other request gets a 404.

Build and start it from this directory:

```sh
xenith build
./target/host/debug/http_hello              # listens on 127.0.0.1:8080
./target/host/debug/http_hello 127.0.0.1:9000
```

Every build is optimised, so the `debug` folder holds the fast binary.

Then, in another terminal, measure it with ApacheBench:

```sh
curl -i http://127.0.0.1:8080/
ab -k -n 500000 -c 50 http://127.0.0.1:8080/
```

The server keeps a connection open for as many requests as the client sends on
it, and waits on every connection at once with a poller from `std::net`, so
`-k` is what measures it: about 230,000 requests a second on an Apple M5,
against about 43,000 without `-k`, where each request opens a connection of
its own and that is what is measured. It closes after a reply only when the
client asks, or speaks HTTP/1.0 without asking to keep the connection.

It reads each request once, which is enough for `ab` and `curl`, but a client
that sends its request in several pieces, or several requests in one piece,
may have them cut short.
