# core-net — TCP transport (NET-02) and FFI spike (CORE-00)

Owner paths: `core/crates/lp-net/**`, `core/crates/lp-ffi/**`, `scripts/build-core.sh`,
`apple/Packages/LocalPocketCoreFFI/**`, this file.

## 1. What was built

### lp-net (`core/crates/lp-net`)

| Module | Public API |
|---|---|
| `framing` | `FrameWriter<W>` / `FrameReader<R>` (generic over tokio streams); `TcpFrameSender` / `TcpFrameReceiver` aliases implement lp-model `FrameSender` / `FrameReceiver`. Wire format: u32 big-endian length + body. `MAX_WIRE_FRAME_BYTES = MAX_FRAME_BYTES + 64 KiB` (`FRAME_OVERHEAD_BYTES`). Writer rejects oversize with `Invalid`; reader rejects an oversize *announced* length with `Protocol` before allocating, and grows the body buffer in 64 KiB steps. `recv` is **cancellation-safe** (state kept in the reader, so it can sit in `select!`); clean EOF at a frame boundary → `Ok(None)` (sticky), EOF mid-frame → `Closed`; after any error the reader stays failed (`Closed`). Optional `set_idle_timeout` (→ `Timeout`, reader stays usable) and `set_write_timeout`. `close()` = TCP half-close (FIN). |
| `listener` | `Connection { sender, receiver, peer_addr, local_addr }` (+ `into_parts()`); `Listener::bind(addr)` / `bind_with(addr, SocketOptions)` (SO_REUSEADDR; `[::]` is dual-stack; port 0 → `port()` / `local_addr()`), `accept()`, and `impl Stream<Item = Result<Connection>>`; `dial(addr, timeout)`, `dial_with(addr, timeout, opts)`, `dial_endpoint(&Endpoint, timeout, opts)` (resolves, tries each address, whole attempt bounded by `timeout`). `ListenerService::spawn(addr, opts, gate)` → `(service, mpsc::Receiver<Connection>)`: bound only while the gate is open, closes the socket when it shuts, re-binds the **same port** on re-open (falls back to `addr`), `port()` / `port_watch()` for Bonjour re-advertising. |
| `socket` | `SocketOptions { nodelay (true), keepalive_idle (15 s), keepalive_interval (5 s), keepalive_retries (3), read_idle_timeout (None), write_timeout (30 s) }`, applied to every accepted/dialed stream via socket2. |
| `endpoint` | `Endpoint { host, port }`: `FromStr` for `host:port`, `1.2.3.4:p`, `[v6]:p`, `[fe80::1%en0]:p`; `Display` round-trips; `From<SocketAddr>`; `socket_addr()`; `async resolve()`. Validates (non-empty, ≤ 253 chars, no whitespace/`/@[]`, port 1–65535). |
| `backoff` | `Backoff::new(base, cap)` (+ `with_factor`, `with_jitter`): delay n = `min(cap, base·factor^n)` reduced by up to `jitter` (default 2×, 30 %; default 250 ms → 30 s). `next_delay()`, deterministic `next_delay_with(r)`, `nominal(n)`, `attempt()`, `reset()`. Never exceeds cap, no overflow. |
| `gate` | `NetworkGate` (cloneable `watch` flag): `set_allowed`, `is_allowed`, `subscribe`, `async opened()` / `closed()`. The platform's network monitor drives it (§7.4); sessions should `select!` on `gate.closed()` and drop their connection. |
| `dialer` | `PeerDialer::spawn(endpoints, gate, DialerConfig)` → `(dialer, mpsc::Receiver<Connection>)`. Tries endpoints in order each round, back-off between rounds, hands out one connection and then waits for `connection_lost()`; `set_endpoints()` (resets back-off, interrupts a sleep), `status()` / `status_watch()` (`Idle` = gate closed or no endpoints → "Waiting for Wi-Fi", `Dialing`, `BackingOff`, `Connected`), `shutdown()`; dropping stops it. Does nothing while the gate is closed (TC40). |

Nothing in lp-net logs payloads; it does not log at all.

### lp-ffi (`core/crates/lp-ffi`) — UniFFI 0.32.2, proc-macros, library mode

- `crate-type = ["staticlib", "lib"]`; `uniffi.toml` sets Swift `module_name = "LocalPocketCoreFFI"`,
  `ffi_module_name = ffi_module_filename = "LocalPocketCoreRust"`.
- Bin `uniffi-bindgen` (`uniffi::uniffi_bindgen_main()`), behind feature `bindgen` (= `uniffi/cli`)
  so iOS/macOS library builds never compile the bindgen CLI.
- `error.rs` — `FfiError` (`#[derive(uniffi::Error)]`), one case per `CoreError` variant with
  named fields + `Internal { detail }`; `From<CoreError>`, `From<io::Error>`,
  `From<UnexpectedUniFFICallbackError>` (so Swift callbacks may throw anything).
- `events.rs` — `FfiEvent` (`uniffi::Enum`, full mirror of `CoreEvent`, ids as hex strings);
  foreign trait `EventListener { fn on_event(&self, event: FfiEvent) }`
  (`#[uniffi::export(foreign)]`); `ListenerSink` — an `lp_model::EventSink` that forwards to the
  current listener (hand clones of it to the core crates).
- `platform.rs` — foreign trait `SecretStore { get(key) -> Option<Vec<u8>>, set(key, value), delete(key) }`, all `Result<_, FfiError>` (Keychain stand-in).
- `runtime.rs` — `CoreRuntime`: 2-worker multi-thread Tokio runtime owned by the core object;
  `run(fut)` spawns onto it and awaits the `JoinHandle` (pollable from Swift's executor);
  `shutdown_background()` on drop.
- `core.rs` — `#[uniffi::Object] CoreHandle`: `#[uniffi::constructor] new(data_dir, secrets)`
  (creates the dir), `set_event_listener(Option<listener>)`, `data_dir()`.
- `spike.rs` — CORE-00 demo methods on `CoreHandle` (separate `#[uniffi::export] impl` block, delete
  when the real API lands): `list_items() -> Vec<SpikeItem>` (sync, `uniffi::Record`),
  `add_item(title)` (emits `LibraryChanged`), `get_item(id)` (`NotFound`), `async echo_after(text, delay_ms)`,
  `async net_loopback_check(frame_bytes)` (lp-net listener + dial + 2 MiB echo, in-process — proves
  the TCP stack on iOS), `start_ticker(count, interval_ms)` (events from a plain `std::thread`),
  `device_key()` / `forget_device_key()` (calls the Swift `SecretStore`).
- Free functions `core_version()`, `protocol_version()`.

### Swift package `apple/Packages/LocalPocketCoreFFI`

- `binaryTarget(name: "LocalPocketCoreRust", path: "LocalPocketCoreFFI.xcframework")` +
  target/product `LocalPocketCoreFFI` (generated `LocalPocketCoreFFI.swift` + hand-written
  `EventStream.swift`: `CoreEventStream.make()` → `(AsyncStream<FfiEvent>, listener)`).
  Platforms macOS 14 / iOS 17, `swiftLanguageModes: [.v5]`, tools 6.0.
- `.gitignore` in the package ignores the xcframework, the generated Swift file and `build/`.
- Test target `LocalPocketCoreFFITests` (XCTest, 12 tests): free functions, constructor/data dir,
  sync records, every error path (`NotFound`, `Invalid`, constructor error), async call, 50
  concurrent async calls, cancellation doesn't crash, Rust TCP loopback 0 B / 2 MiB / oversize,
  callback from the Rust `lp-spike-ticker` thread (checked via `pthread_getname_np`, never main)
  delivered through `CoreEventStream`, `SecretStore` call sequence, typed Swift error round-trip
  (`FfiError.Io` thrown in Swift comes back as `.Io`) and untyped Swift error → `.Internal`,
  64-way `concurrentPerform` on one `CoreHandle`.

## 2. Build and test

```sh
# Rust (from repo root)
source scripts/env.sh
export CARGO_TARGET_DIR=$PWD/core/target/net
(cd core && cargo test -p lp-net -p lp-ffi)
(cd core && cargo clippy -p lp-net -p lp-ffi --all-targets)

# XCFramework + Swift bindings (debug or release); own target dir core/target/ffi
scripts/build-core.sh            # = debug
scripts/build-core.sh release
# Intel slices: rustup target add x86_64-apple-darwin x86_64-apple-ios
#   LP_TARGETS="aarch64-apple-darwin x86_64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios" scripts/build-core.sh
#   (the script lipo-merges archs of the same platform)

# Swift tests on macOS
(cd apple/Packages/LocalPocketCoreFFI && swift test)

# iOS
cd apple/Packages/LocalPocketCoreFFI
xcodebuild -scheme LocalPocketCoreFFI -destination 'generic/platform=iOS Simulator' -derivedDataPath build build
xcodebuild test -scheme LocalPocketCoreFFI -destination 'platform=iOS Simulator,name=iPhone 17' -derivedDataPath build
xcodebuild build-for-testing -scheme LocalPocketCoreFFI -destination 'generic/platform=iOS' -derivedDataPath build CODE_SIGNING_ALLOWED=NO
```

Results (25 Nov 2026, M-series Mac, Xcode 26.4.1, Swift 6.3.1, rustc 1.100):

- `cargo test -p lp-net`: 16 unit + 17 integration tests pass (run 3× — stable). `cargo test -p lp-ffi`: 6 pass. Clippy clean for both crates.
- `swift test` (macOS): 12/12 pass, no compiler warnings.
- iOS Simulator `xcodebuild ... build`: **BUILD SUCCEEDED**; `xcodebuild test` on the iPhone 17
  simulator: **12/12 pass** (including the in-process TCP loopback); iOS device
  `build-for-testing` (links the device slice): **TEST BUILD SUCCEEDED**.
- Timings — see the table in §2a.

### 2a. Build timings and sizes

| Build | Time |
|---|---|
| Clean debug (`core/target/ffi` empty), 3 targets + bindgen + xcframework | 44.6 s (cargo 19.1 s, bindgen 24.2 s — first build of the host bindgen tool, xcframework 1.3 s) |
| Incremental debug, real edit in lp-ffi (recompiles lp-ffi ×3 targets) | 5–7 s (cargo ~2 s, bindgen ~2–4 s, xcframework ~1–3 s) |
| Incremental debug, real edit in lp-net (recompiles lp-net + lp-ffi ×3) | 5.4–5.6 s |
| No-op rerun | 3.7–7 s (mostly bindgen + re-creating the xcframework) |
| `swift build --build-tests` after a core rebuild (relink) | 3–6 s |
| Clean release (`lto = "thin"`, `codegen-units = 1`; host bindgen already built) | 35.2 s (cargo 32.5 s) |

| XCFramework | Size |
|---|---|
| debug | 89 MB (≈ 29–30 MB per slice) |
| release | 74 MB (25 MB per slice) |

The static archives contain every dependency's objects; the app's linker dead-strips, so app size
impact is much smaller than the archive size: the macOS test bundle linked against the release
slice is 3.4 MB in total. `swift test` also passes against the release XCFramework (UniFFI
metadata survives `strip = true` + thin LTO).

The architecture's "< 1 min debug rebuild" target is met with a wide margin (clean 45 s,
incremental ≈ 6 s). Disk: `core/target/ffi` ≈ 1.6 GB with debug + release + host bindgen;
`cargo clean --target-dir core/target/ffi` if space is short.

## 3. Deviations and decisions

- **Script name**: `scripts/build-core.sh` (the brief) rather than `build-xcframework.sh` (architecture §4).
- **Package/module naming**: the architecture names the framework `LocalPocketCore.xcframework`
  consumed by `LocalPocketKit`; per the brief it is `LocalPocketCoreFFI.xcframework` in its own
  package. Three names: Swift module/product `LocalPocketCoreFFI`, clang module (and binary
  target name) `LocalPocketCoreRust`. SwiftPM accepts a local binary target whose name differs
  from the `.xcframework` file name.
- **x86_64 slices skipped** (brief); `LP_TARGETS` adds them (lipo merge built in).
- **UniFFI 0.32.2** (published 2026-09-23). Foreign traits use the new `#[uniffi::export(foreign)]`
  flag (`with_foreign` / `callback_interface` are deprecated in 0.32).
- **Async**: no `uniffi/tokio` feature; the object owns a Tokio runtime and async methods
  `spawn` + await the `JoinHandle` (architecture §11.1 "small Tokio runtime"). Works from Swift's
  cooperative executor.
- **lp-net `Endpoint` resolution** uses the OS resolver (`getaddrinfo`), which also resolves
  `.local` names through mDNSResponder on Apple platforms; no Rust mDNS (as briefed).
- **Dialer reconnect contract**: the dialer cannot see when a session ends, so the owner calls
  `connection_lost()`. Existing connections are not force-closed by the gate; lp-node must
  `select!` on `gate.closed()` and drop sessions (documented on `NetworkGate`).

## 4. Contract requests

None required. Nice-to-have for the lead: workspace-level `[workspace.dependencies] uniffi = "0.32.2"`
if another crate ever needs it (today only lp-ffi does).

## 5. Known gaps / TODOs

- No end-to-end test with two `lp-cli` peers through network drops (NET-02 "done when"): lp-cli /
  lp-node don't exist yet. The pieces (dialer reconnect, gate, idle timeout, keepalive) are tested
  on loopback; the integration agent should add the two-peer test.
- `send` is not cancellation-safe (documented); a cancelled send means the connection must be dropped.
- The spike API (`spike.rs`) is temporary — `TODO(integration)` in the file.
- UniFFI async calls are not cancelled when the Swift `Task` is cancelled (UniFFI limitation); the
  Rust work runs to completion. Long operations in the real API should take a cancel token / use
  events, as the architecture already plans.
- The SwiftUI-on-a-real-iPhone part of CORE-00's "done when" is not done (no app target here; the
  device slice is verified by linking the test bundle for `generic/platform=iOS`).

## 6. Gotchas hit (UniFFI 0.32 / Swift 6.3 / Xcode 26)

- **bash 3.2** (macOS `/bin/bash`): `"${empty_array[@]}"` under `set -u` is an "unbound variable"
  error — the script uses a plain string for the optional `--release` flag.
- **Feature leakage**: building the bindgen bin with `--target aarch64-apple-darwin` would rebuild
  and *re-uplift* `liblp_ffi.a` with the CLI linked in. The script builds the bindgen tool for the
  host *without* `--target` (separate `target/ffi/debug` dir), so the xcframework libraries never
  include it. Costs one extra host compile on a clean build (~20 s), cached after.
- **Library mode with a staticlib works** (`--library path/liblp_ffi.a`); no cdylib needed.
- UniFFI writes `<module>.swift`, `<ffi>.h`, `<ffi>.modulemap`. The modulemap must be renamed
  `module.modulemap` and placed in `Headers/LocalPocketCoreRust/` (subdirectory named after the
  module): Xcode copies all XCFrameworks' headers into one include dir, so a top-level
  `module.modulemap` would collide with any other XCFramework. Clang finds
  `<include>/<ModuleName>/module.modulemap` on its own.
- `--no-format` is passed so the output does not depend on whether `swiftformat` is installed
  (keeps the "only rewrite if changed" check stable).
- Foreign-only traits still generate `EventListenerImpl` / `SecretStoreImpl` classes; ignore them.
- Swift error cases keep Rust casing (`FfiError.NotFound(what:)`), enum cases are lowerCamel
  (`FfiEvent.transferProgress(...)`).
- Generated protocols are `AnyObject, Sendable`; Swift implementations need
  `final class ...: @unchecked Sendable` with a lock (see the tests). The package compiles in
  Swift 5 language mode; no warnings with Swift 6.3.1.
- `Thread.current.name` is empty for threads Rust created; use `pthread_getname_np`.
- The workspace is shared: any member's broken manifest (e.g. a `[[test]]` whose file does not
  exist yet) makes **every** cargo command fail, including `build-core.sh`. Retry once the other
  agent's crate parses again.
- On this host a TCP connect to `192.0.2.1` (TEST-NET-1) *succeeds* (some VPN/proxy intercepts
  it), so the dial-timeout integration test only asserts the call is bounded; the exact `Timeout`
  mapping is unit-tested with a never-completing future.

## 7. Extending the FFI (for the integration agent, CORE-07)

1. Real state goes into `CoreHandle` (`core.rs`): open the stores in `new(...)`, keep
   `Arc`s to `lp-node`/`lp-store` objects. Keep `rt`, `events`, `secrets`.
2. Add API methods as more `#[uniffi::export] impl CoreHandle { ... }` blocks, one file per area
   (`library.rs`, `history.rs`, `group.rs`, `sync.rs`), mirroring `LocalPocketCore` in
   LocalPocketKit. Long work: `pub async fn ...` that calls `self.rt.run(async move { ... })`
   (clone the `Arc`s you need into the future). Blocking SQLite work inside: `spawn_blocking`.
3. Records/enums crossing the boundary: `#[derive(uniffi::Record)]` / `#[derive(uniffi::Enum)]`
   in lp-ffi, converted from lp-model types with `From` (keep lp-model free of UniFFI).
4. Errors: return `Result<T, FfiError>`; `?` on `CoreError` converts automatically.
5. Events: give `self.events.clone()` (an `EventSink`) to the core; add `FfiEvent` cases when
   `CoreEvent` grows (the `From` match is exhaustive, so the compiler will tell you).
6. More platform interfaces (`Discovery`, `Thumbnailer`, `NetworkMonitor`, `Logger`): add
   `#[uniffi::export(foreign)] pub trait X: Send + Sync` in `platform.rs`, take
   `Arc<dyn X>` in the constructor or a setter. `NetworkMonitor` → `lp_net::NetworkGate::set_allowed`.
7. Delete `spike.rs`, `SpikeState` and the spike tests; keep `EventStream.swift`.
8. Rebuild with `scripts/build-core.sh`; the Swift wrapper `RustCore: LocalPocketCore` goes in
   LocalPocketKit (or a new package) and depends on product `LocalPocketCoreFFI`. Apps that
   depend on LocalPocketKit then get the binary target transitively.
