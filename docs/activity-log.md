# Activity log (all apps)

Every FaveShare app (iPhone, Mac, Android, Windows) keeps plain-text log files on the device that
record what the user did and what the app and core did. They are for reproducing a user's issue:
the user taps **Share activity log** (iPhone/Android) or **Export activity log…** (Mac/Windows) and
sends the file. Nothing is uploaded; there is no server.

## Writer (core, `lp-ffi/src/activity_log.rs`)

One writer for all platforms, exported over UniFFI:

| call | use |
|------|-----|
| `log_start(FfiLogConfig { dir, process, utc_offset_minutes, header })` | at launch, **before** `LocalPocketNode.start`, so start-up errors are logged |
| `log_event(level, area, message)` | every UI-side entry |
| `log_info()` | folder, files, total size (Settings shows the size) |
| `log_export(dest_dir, file_name, header)` | merges all files (all processes) by time into one `.txt`; returns its path |
| `log_clear()` | deletes the files |

- Line: `2026-12-02 16:01:02.123 +08:00 INFO  ui       Tapped Sync now` (local time + offset).
- Files: `<dir>/<process>-YYYY-MM-DD.log`, a new part (`-2`, `-3`…) past 2 MB, kept 14 days and
  20 MB in all. Each process has its own prefix; export merges them.
- The core's own `tracing` events (`lp_*` crates, debug and up) and Rust panics go to the same file.
- Every core call that changes something is logged by `lp-ffi` itself (area `op`) with its result,
  so the apps do **not** log "called core X" — they log what the user did and what only the app knows.

What the core writes on its own:

| area | lines |
|------|-------|
| `op` | `node.start kind=Mac … device=… name="…" code=0647 → ok`; every change: `favorite.create kind=Text bytes=17 collection=none → ok`, `favorite.delete count=1 ids=… → failed: NotFound (…)`, `group.join at=host:port as=MyDevice → ok`, `nearby.invite to=lp-… mine=true → ok`, `send.items to=… items=1 (text 16 B) → Sent { stored: 1, failed: 0 } in 40 ms`, `clip.batch asked=7 sent=true files=6 kinds=file:3,image:2,video:1 bytes=… unnamed=0 → ok` (sent=true: items just sent here, which may join a batch sent a moment ago; files then counts the whole batch), `clip.batch_replaced`, `settings.update history_enabled: true → false`, `net.allowed false`, `life.foreground true`, `sync.now`, `clip.desktop_pick clip=… kind=Image bytes=52000 → downloading` (a computer's clip for the phone clipboard: text / ready / downloading / too_big), `clip.desktop_applied clip=… → ok` |
| `bonjour` | each change of the Bonjour list the app passes in: `peers=2: lp-4838… iphone code=6075 i @192.168.3.9:61070; …` (flags `g` in my group, `s` shared group, `i` takes invites, `j` takes join requests) |
| `nearby` | each change of what "Add my device"/"Invite" can offer: `nearby=1: lp-a19e… Mac "MacBook Pro" code=0647` |
| `event` | events sent to the app: `PeerStatus peer=… online=true`, `InviteReceived …`, `TransferPaused … reason=…`, `VersionMismatch …`, WARN `PeerInOtherGroup at=host:port` (library/history refreshes at debug) |
| `conn` | `dialing a group device key=mdns:lp-… endpoints=[…]`, `stopped dialing (gone from Bonjour)`, `sync session started/ended … lasted_ms=… reason=…`, `outgoing sync connection refused error=…`, WARN `the device at this address is in another group at=host:port` (once per address entered by hand); the answering side: `incoming sync refused: not in a group here / this device was removed from My devices / the other device ended the handshake (it is likely in another group) / handshake timed out from=<ip> layer=…`, `incoming connection refused: unknown first message from=<ip>` |
| `diag` | `address=192.168.3.9 my_devices=3f0a91c2 (2 devices) shared=none` — this device's IPv4 address on the Bonjour network and an 8-digit fingerprint of each group (never the group id; `, removed` when no longer a member). Written at start, when sync may start again (network allowed, foreground) and after membership changes, each time only if it changed. Two devices can sync only when their `my_devices=` fingerprints match. |
| `panic` | Rust panics with thread and place |

## Folder and process names

| app | folder | process |
|-----|--------|---------|
| iPhone app | `<App Group container>/logs` | `app` |
| iPhone Share Extension | same folder | `share` |
| Mac (both editions) | `<data dir>/logs` | `app` |
| Android | `<filesDir>/logs` (inside the data dir the core uses is fine) | `app` |
| Windows | `<data dir>\logs` | `app` |

## Reading the iPhone log from a Mac (development builds)

`scripts/device-logs.sh` reads the log off a connected iPhone over USB or Wi-Fi, with no export on
the phone, for people and agents:

```sh
scripts/device-logs.sh              # pull: ./device-logs/merged.log (+ raw/ per-process files)
scripts/device-logs.sh tail -n 300  # pull and print the last 300 lines
scripts/device-logs.sh watch -i 5   # print new lines as they come
scripts/device-logs.sh exports      # newest file from Settings > Share activity log (any dev build)
scripts/device-logs.sh devices      # iPhones and how they are connected (USB / Wi-Fi)
```

- `devicectl` can read an app's own data container (development-signed builds only), but not its App
  Group container. So on development-signed builds (`get-task-allow`; never App Store, TestFlight or
  ad hoc) the app copies `<App Group>/logs` to `Library/Caches/DeviceLogs` every 3 s while it runs
  and when it goes to the background (`DeviceLogMirror.swift`; files are APFS clones, only changed
  ones are copied, pruned/cleared ones are removed). Lines written while the app is suspended (Share
  Extension) arrive at the next copy, the next time the app runs.
- Wi-Fi: pair once over USB, tick **Connect via network** in Xcode > Devices and Simulators, keep the
  iPhone on the Mac's network. `devicectl` picks USB or Wi-Fi itself; `devices` shows which.
- Pick a device with `--device <id|name>` or `FAVESHARE_DEVICE`; otherwise the first reachable iPhone.

## Logs sent to the Mac (every build, TestFlight and App Store too)

`devicectl` can't read a TestFlight or App Store build, so the iPhone can also send its log to one
of my computers over FaveShare's own link (Send to …, `docs/protocol-send.md`; the wire format is
unchanged):

- **iPhone:** Settings › Activity log › **Send activity log to <Mac>** (a menu when there are
  several computers; hidden when there is none). It sends the merged export
  (`FaveShare-log-<device>-<YYYY-MM-DD-HHmm>.txt`, `text/plain`) with `send_items`. Same words as
  Send to … ("Sending to %@…", "Sent to %@", the failure lines). **Not gated by the subscription**:
  it is for fixing problems. `AppModel.sendActivityLog(to:)`.
- **Mac:** an arriving file with that export name is kept in
  `<data dir>/received-logs/<sender device name>/` (" 2", " 3"… when the name is taken; newest 20
  per device), removed from History, never put on the clipboard; toast "Activity log from %@
  saved"; a `log` line. Other items of the same send follow the usual rules. Settings › Activity
  log › **Logs from my devices › Show in Finder** once one has arrived. `ReceivedLogs.swift`.
- The name is what marks a log, so a log shared from any phone's share sheet with Send to … (an
  Android log, or the iPhone's "Share activity log" → FaveShare → Send to) lands there too. An
  older Mac shows it in History like any file.
- Data dir: direct download `~/Library/Application Support/LocalPocket`; App Store edition
  `~/Library/Containers/com.localpocket.ios/Data/Library/Application Support/LocalPocket`.
- Agents: `scripts/device-logs.sh received` prints the newest file's path (`-n 300` prints its last
  lines, `--from "iPhone 17"` picks a device). Both data dirs are searched.

## Header (passed to `log_start` and again to `log_export`)

`App <version> (<build>) <edition/channel>`, `<OS name> <OS version>`, `Device: <model> "<device name>"`,
`Locale: <locale>`, `Time zone: <id>`, and for Apple the subscription state (`Subscription: active/none/…`).

## Areas (short words)

`start`, `life` (foreground/background/terminate), `screen` (screen or sheet shown), `ui` (a tap or
choice by the user), `net` (Wi-Fi / network allowed changes), `bonjour` (browser and advertiser
states: ready, waiting, **permission denied**, failed; each peer list change as a count plus
`instance kind code g? s? i j` per peer), `clip` (clipboard watching on/off, a clip recorded — kind and
size only), `send` (share sheet / Send to), `purchase`, `perm` (a permission asked/granted/denied:
local network, notifications, photos, Full Disk Access…), `error` (any error shown to the user, with
the error text), plus the core's `op`, `node`, `sync`, `invite`, `ask`, `conn`, `send`.

Levels: `info` for user actions and state changes; `warn` for errors shown to the user and refused
permissions; `error` for failures that break a feature; `debug` for noisy detail.

## Never log user content

No favorite text, titles, notes, URLs, file names or paths inside the library, clipboard contents,
tags, collection names, search text, passwords, invite/device codes typed by the user, or keys.
Log ids (shortened is fine), kinds, counts, sizes, durations, device names and models, error texts.

## Settings UI

A "Activity log" row in Settings (Help/About area):
- footnote: "Records what you do in FaveShare and what it does, to help fix problems. Stays on this
  device until you share it. Never includes the content of your favorites."
- **Share activity log** (iPhone/Android: share sheet) / **Export activity log…** (Mac/Windows: Save
  dialog, default name `FaveShare-log-<device>-<YYYY-MM-DD-HHmm>.txt`), showing the current size.
- **Clear activity log** (asks to confirm).
