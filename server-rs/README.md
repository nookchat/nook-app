# The Nook server, in Rust

The same server as [`server/`](../server/README.md), which is in Node: the same
API, the same WebSocket protocol, the same settings, the same database and the
same files. Either can take the other's place, and they can follow each other
in a cluster. What the server does, and every setting, is in
[server/README.md](../server/README.md); this says only what is different.

The image people run, `nook-server`, is still the Node one. This one is published
beside it as `ghcr.io/nookchat/nook-server-rs`, to be tried.

## Running it

```
cargo run --release --manifest-path server-rs/Cargo.toml
```

It reads `DATABASE_URL` and the rest of the settings from the environment, as
the Node server does. To put it in place of the Node server in a Docker setup:

```
NOOK_IMAGE=ghcr.io/nookchat/nook-server-rs:latest docker compose -f server/docker-compose.yml up -d --no-build nook
```

Going back is the same command without `NOOK_IMAGE`: neither server changes
anything that the other cannot read. Do not run both on one database at once.

## Where things are

| File | Holds |
| --- | --- |
| `main.rs` | Starting, listening and stopping |
| `api.rs` | Every address the server answers |
| `sockets.rs` | The WebSockets, and who is in which space |
| `store.rs` | Lines, claims and records, in Postgres |
| `files.rs` | Uploaded files, on disk |
| `cluster.rs`, `live.rs` | Following the other servers of a cluster |
| `links.rs` | Device links and vaults |
| `push.rs`, `preview.rs`, `gifs.rs`, `webhooks.rs` | Web Push, link cards, GIF search, webhooks |
| `db.rs` | The pool and the schema. A migration here must be in `server/src/db.mjs` too |
| `js.rs` | JSON and numbers as JavaScript has them, which what the app signs depends on |

## Checks

```
cargo test --manifest-path server-rs/Cargo.toml
```

`NOOK_SERVER_BIN` runs the checks in `test/` against this server instead of the
Node one:

```
NOOK_SERVER_BIN=server-rs/target/release/nook-server node test/server-twin.test.mjs
```

`server-twin` asks both servers the same things and compares the answers. It
is the one to run after a change to either.

## What is different on purpose

- A lost connection to Postgres is made again. The Node server stops, and
  counts on Docker to start it.
- An upload may take as long as it needs, as long as bytes keep coming. The
  Node server cuts every request off after five minutes.
- A body that is too big gets its 413. The Node server hangs up first.
- A request that asks for HTTP/2 over plain HTTP (`Upgrade: h2c`, as some Java
  clients do) is answered over HTTP/1.1. The Node server refuses it.
- A number in a setting that is empty or not a number counts as not set.
- Half of an emoji on its own (a lone surrogate), which a webhook can send,
  becomes `\ufffd`. Rust's strings cannot hold one.
