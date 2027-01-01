# rust-utils

Small Rust libraries for command-line programs. Each crate has its own dependencies. The [measure example](cli/examples/measure.rs) is a complete executable.

```sh
cargo build --locked --example measure
target/debug/examples/measure size 'café' --json
target/debug/examples/measure size --schema
target/debug/examples/measure --help --json
target/debug/examples/measure skill show
```

## adrian-cli

Keep Clap's parser and derive the wire shape from the type you serialize. Add output metadata on the command itself.

```rust
/// Count characters and UTF-8 bytes
#[command(add = Output::json::<Size>())]
Size { text: String }
```

Pass the derived command to `Program::new` and call `parse_from` before opening files, credentials, clients or runtimes. Declare a global boolean `--json` in the parser. Only `Some(args)` starts the application. Write machine data with `emit`. The caller owns the error vocabulary and exit status.

- `Output::json::<T>()` describes one value. `Output::stream::<T>()` describes one record per line. `Output::terminal()` refuses machine output. `Output::custom` takes a lazy schema provider for types defined by an external protocol.
- `permissions` describes the application's access requirements. The application enforces them. An argument or a description cannot grant access.
- `--help --json` walks the actual command tree. A missing output declaration on any visible leaf fails discovery. `--schema` uses the serialization view of the type and works without required execution arguments. The command metadata uses Clap's `unstable-ext` feature, constrained to the tested minor line.
- `Program::skill` takes the routing description and domain guidance. Command names and summaries come from Clap. `skill show` renders Markdown without touching disk. `skill install` links the managed copy into existing Codex and Claude homes. `skill` reports freshness. `skill remove` unlinks only managed entries. Run the new binary's installer with each upgrade.

Use the [shared conformance harness](https://github.com/adriangalilea/utils/tree/main/conformance) against a built executable. It checks every advertised command and runs the skill lifecycle in a temporary home.

## adrian-log

Use ordinary `tracing` events and spans. For a standalone binary, attach the writer to a subscriber you own.

```rust
use tracing_subscriber::prelude::*;
let subscriber = tracing_subscriber::registry().with(adrian_log::Events::new("indexer"));
tracing::subscriber::with_default(subscriber, || {
    tracing::info_span!("index", files = 3).in_scope(|| {
        tracing::info!(target: "indexer::disk", bytes = 4096, "read");
    });
});
```

Declare `err = tracing::field::Empty` on a fallible span and record an error there to mark failure. Use `traceparent(&span)` for the outgoing header. Wrap explicitly sensitive formatting arguments in `Redacted`. Neither the visitor nor the writer can infer which arbitrary strings contain secrets.

The writer defaults to human stderr on a terminal and JSON elsewhere. It reads `LOG_FORMAT`, `LOG_TIME`, `LOG_LEVEL`, scoped levels, `LOG_SERVICE`, `TRACEPARENT` and the optional record file settings from the [event contract](https://github.com/adriangalilea/utils). HTTP delivery requires the `ship` feature, `.with_shipping()` and `LOG_SHIP`. A bounded background queue drops excess events and warns once. Drop the scoped subscriber before exit to drain it. A global subscriber can outlive shutdown.

Embedded hosts can disable default features and use `Fields` to collect a message and JSON fields, or `Capture` with a typed store for a foreign interface. Neither installs a subscriber or opens a file or connection.
