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
ab -n 100000 -c 50 http://127.0.0.1:8080/
```

The server answers one connection at a time and closes it after each reply
(`Connection: close`), so don't pass `-k` to `ab`. It reads each request
once, which is enough for `ab` and `curl`, but a client that sends its
request in several pieces may have it cut short.
