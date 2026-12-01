# crates/devtools-protocol
Types shared by the runtime's inspector server (`runtime-desktop/src/inspector.rs`)
and the inspector app (`crates/inspector`). Newline-delimited JSON over TCP
(127.0.0.1 only), first message must be `hello` with the token from the
discovery file (`inspector.json`, mode 600).
