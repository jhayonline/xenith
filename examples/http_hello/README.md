# HTTP hello

A hello world HTTP and HTTPS server written on `std::net` and `std::task`, for measuring how many
requests per second Xenith can answer. `GET /` gets `Hello, World!`; any
other request gets a 404.

Build and start it from this directory:

```sh
xenith build
./target/host/debug/http_hello              # listens on 127.0.0.1:8080
./target/host/debug/http_hello 127.0.0.1:9000
./target/host/debug/http_hello 127.0.0.1:8443 cert.pem key.pem    # HTTPS
```

Every build is optimised, so the `debug` folder holds the fast binary.

Then, in another terminal, measure it with ApacheBench:

```sh
curl -i http://127.0.0.1:8080/
ab -k -n 500000 -c 50 http://127.0.0.1:8080/
```

Each connection has a task of its own, which answers as many requests as the
client sends on it. While it waits for the client, the others run, so `-k` is
what measures the server: about 237,000 requests a second on an Apple M5, and
187,000 with HTTPS, on one processor core. Without `-k` it is about 46,000,
because each request opens a connection of its own and that is what is
measured. The server closes after a reply only when the client asks, or speaks
HTTP/1.0 without asking to keep the connection.

It reads each request once, which is enough for `ab` and `curl`, but a client
that sends its request in several pieces, or several requests in one piece,
may have them cut short.

For HTTPS on your own computer, make a certificate that signs itself:

```sh
openssl req -x509 -newkey rsa:2048 -nodes -days 365 -subj /CN=localhost \
    -addext subjectAltName=DNS:localhost -keyout key.pem -out cert.pem
curl --cacert cert.pem https://localhost:8443/
```
