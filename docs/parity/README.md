# Feature parity check — FaveShare 1.1.0 (Apple 13, Android 15, Windows/Mac downloads), 2026-11-29

Branch `release-1.1.1` = `mac-history-thumbs` (History pictures) + `android-windows` (Windows CI fixes) +
the Share Extension subscription fix. Full tables with file:line evidence:

- [iPhone vs Android](parity-iphone-android.md)
- [Mac vs Windows](parity-mac-windows.md)

Both audits read the code of every area (onboarding, favorites, add, detail, collections Only me/Team,
Recently deleted, History incl. pictures from other devices, Devices and Team flows, sync, settings,
subscription, share in/out, imports, languages). The four apps run on the same Rust core, so sync
behaviour is shared; the gaps were all in the app layers.

## What was different and what we did

| # | Apps | Gap | Outcome |
|---|---|---|---|
| 1 | Android | Sync pill always said "Mac away" | Fixed: `PeerWording.awayLabel` (shared Kotlin) names the other devices' kind like the iPhone ("PC away", "Devices away") |
| 2 | Android | Shared "Title https://…" text became a Text favorite | Fixed: one link + one line of text → Link titled with the subject or the text; several links or multi-line text stay Text |
| 3 | Android | Delete confirmation not kind-aware | Fixed (user chose wording): "It leaves this phone and your %@." / "…all your devices." |
| 4 | iPhone + Android | "It syncs to your Mac…" and "Enter the Mac's address" although the other device can be any kind | Reworded on both phones (user decision): "your other devices", "the device's address" |
| 5 | iPhone | Share Extension refused to save for TestFlight/App Store subscribers when StoreKit answered empty inside the extension | Fixed: the app writes its subscription answer to the App Group; the extension accepts StoreKit's or the app's |
| 6 | Windows | Ctrl+3 opened Devices; no shortcut for Recently deleted | Fixed: Ctrl+1–4 = All, History, Recently deleted, Devices (as ⌘1–4) |
| 7 | Windows | No Ctrl+Shift+S (Save Clipboard to Favorites) | Fixed: works from every screen, same gate and messages as ⇧⌘S |
| 8 | Windows | Detail preview could not be dragged out | Fixed for downloaded images, videos and files (text previews stay selectable) |
| 9 | Windows | No attention for an incoming invitation / join request (Mac bounces the Dock) | Fixed: taskbar button flashes when the window isn't focused |
| 10 | Mac / Windows | Mac has Share, Windows has Save as… / Show in File Explorer | Kept (user decision): each follows its platform |

Platform-specific, no action: Apple Notes and Reminders import, Full Disk Access, Local Network prompt,
Quick Look, StoreKit vs Play Billing, Android reviewer code, Mac menu bar menus. Missing on both sides
alike (so not a parity gap): sort options, grid view, export, appearance override, widgets, deep links.
