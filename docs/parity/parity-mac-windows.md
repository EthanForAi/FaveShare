# FaveShare parity audit: Mac vs Windows (release-1.1.1, worktree `parity`)

Read-only audit. Paths are relative to the worktree. `M` = `apple/Mac/LocalPocketMac`, `W` = `kotlin/windows/src/main/kotlin/com/localpocket/windows`.

## Feature table

| Area | Mac | Windows | Gap? | Evidence |
|---|---|---|---|---|
| Onboarding / welcome | Welcome with Add my device / Invite / Ask to join / This is my first device; removed-from-group banner | Same flows and strings | No | M/Views/MacWelcome.swift:19-58; W/ui/DevicesScreen.kt:431-502 |
| Sidebar | All, Only me, Unsorted, Team, collections, History, Recently deleted, Devices, Settings | Same | No | M/Views/SidebarView.swift:50-54; W/ui/MainWindow.kt:114-143 |
| Collection context menu | Rename, Make Only me / Share with team, Delete | Same | No | M/Views/SidebarView.swift:102-108; W/ui/MainWindow.kt:166-170 |
| Collection header Team toggle | Yes | Yes | No | M/Views/PanelLayout.swift:162-177; W/ui/FavoritesScreen.kt:128-146 |
| Favorites list, search, type chips | Yes (kindFilter chips, search, Cmd+F) | Yes (chips, search) | No | M/Views/FavoritesScreen.swift:27-28; W/ui/FavoritesScreen.kt:104,114 |
| Sort | None (pinned first) | None | No | — |
| Grid view | None | None | No | — |
| List keyboard (arrows, Delete, Enter copy, Select all) | Native List | Implemented by hand | No | W/ui/FavoritesScreen.kt:224-232 |
| Favorite context menu | Copy, Pin, Move to, Delete | Copy, Pin, **Save as…**, **Show in File Explorer**, Move to, Delete | Mac lacks Save as / Show in Finder in the menu | M/Views/FavoritesScreen.swift:236-253; W/ui/FavoritesScreen.kt:319-336 |
| Bulk selection panel | Copy, **Share**, Delete, Move to | Copy, Delete, Move to | Windows has no Share | M/Views/FavoritesScreen.swift:271-276; W/ui/FavoritesScreen.kt:364-372 |
| Add: drop files on window | Yes | Yes | No | M/Views/MainWindow.swift:57; W/Main.kt:151-166 |
| Add: file picker | Cmd+O and "Add files" | Ctrl+O and "Add files" | No | M/App/LocalPocketMacApp.swift:136; W/Main.kt:213 |
| Add: new text/link sheet | Cmd+N | Ctrl+N | No | M/App/LocalPocketMacApp.swift:134; W/Main.kt:212 |
| Add: save clipboard | Menu item, Shift+Cmd+S; no Cmd+V | Ctrl+V in Favorites; no Ctrl+Shift+S | Shortcut differs both ways | M/App/LocalPocketMacApp.swift:138-139; W/Main.kt:219-221 |
| Drag out of list | Text and files | Text and files | No | M/Views/FavoritesScreen.swift:85; W/ui/FavoritesScreen.kt:262-265 |
| Drag out of detail preview | Yes (`.onDrag`) | No drag source in DetailPanel | Windows missing | M/Views/DetailPanel.swift:54; W/ui/DetailPanel.kt (no dragAndDropSource) |
| Detail: title, tags, notes, collection, Where it lives, conflict | Yes | Yes | No | M/Views/DetailPanel.swift:35-224,483-499; W/ui/DetailPanel.kt:75-137,279-294 |
| Detail actions | Copy, **Share**, Pin, Open in its app, Delete | Copy, **Save as…**, Pin, Open in its app, **Show in File Explorer**, Delete | Windows no Share; Mac no Save as / reveal in detail | M/Views/DetailPanel.swift:127-141; W/ui/DetailPanel.kt:175-185 |
| Text edit | Yes: fills the panel, Expand over the whole window, unsaved text kept until Save or Cancel | Yes, the same | No | M/Views/TextEditing.swift; W/ui/TextEditing.kt |
| File preview | Quick Look inline (PDF, docs), AVKit video | Image preview, "Open", video play | Platform-specific | M/Views/DetailPanel.swift:357-376,447; W/ui/DetailPanel.kt:231-266 |
| Recently deleted | Restore, Delete now, Empty, context menu | Same | No | M/Views/TrashScreen.swift:39-54; W/ui/FavoritesScreen.kt:451-471 |
| History list, chips, search, pause, clear, pin, remove, star | Yes | Yes | No | M/Views/HistoryScreen.swift:47-135; W/ui/HistoryScreen.kt:76-174 |
| History pictures from other devices, before/after download | Yes | Yes (preview JPEGs, Download pill, progress) | No | W/ui/HistoryScreen.kt:193-213,268-276 |
| History clipboard-permission banners | macOS pasteboard privacy | n/a | Platform-specific | M/Views/HistoryScreen.swift:80-90 |
| History drag out | Text only | Text only | No | M/Views/HistoryScreen.swift:114; W/ui/HistoryScreen.kt:148-151 |
| Menu bar extra / tray | Status, changes sending, Pause/Resume, Sync Now, Quick Panel, Open, History, Settings, Quit | Same items | No | M/Views/MenuBarContent.swift:10-35; W/Main.kt:116-129 |
| Close window keeps app running | Menu bar app (LSUIElement) | Hides to tray, one-time notification | No | W/Main.kt:133-141 |
| Quick panel + global hotkey, recorder, reset | Yes | Yes | No | M/Views/SettingsView.swift:276-284; W/ui/SettingsScreen.kt:153-157; W/platform/HotKey.kt |
| Devices: nearby, Add my device, Invite, Ask to join, number check, cancel | Yes | Yes | No | M/Views/NearbyInvite.swift; W/ui/DevicesScreen.kt:207-415 |
| Devices: connect by address | Yes | Yes | No | M/Views/InviteViews.swift:15-24; W/ui/DevicesScreen.kt:323-330 |
| Devices: remove device, remove person, leave shared group, stop syncing, team name | Yes | Yes | No | M/Views/DevicesScreen.swift:59-376; W/ui/MainWindow.kt:238-255; W/ui/DevicesScreen.kt:174-196 |
| Devices: Local Network permission button, Subscribe | Mac only | n/a | Platform-specific | M/Views/DevicesScreen.swift:92-98 |
| Incoming invite / join request | Opens window + `requestUserAttention` (Dock bounce) | Opens window only, no taskbar flash | Minor Windows gap | M/App/AppEnvironment.swift:245-259; W/AppEnv.kt:182,189 |
| Sync status / pause | Settings toggle, menu, toasts | Same | No | W/AppEnv.kt:214-218 |
| Settings: History group, excluded apps, retention, cache, skip concealed | Yes | Yes | No | M/Views/SettingsView.swift:68-107,248-260; W/ui/SettingsScreen.kt:52-73,139-146 |
| Settings: language + restart | Yes | Yes | No | M/Views/SettingsView.swift:228-237; W/ui/SettingsScreen.kt:91-97 |
| Settings: launch at login | SMAppService + Login Items hint | HKCU Run key | No | M/Views/SettingsView.swift:32-38; W/platform/StartAtLogin.kt:8-18 |
| Settings: storage report + cleanup | Yes | Yes | No | M/Views/SettingsView.swift:317-345; W/ui/SettingsScreen.kt:180-210 |
| Settings: appearance | Follows system | Follows system (`isSystemInDarkTheme`) | No | kotlin/shared/.../theme/FaveTheme.kt:138 |
| Settings: storage location, export all | None | None | No (neither) | — |
| Settings: version / about | Version + flavor | Version + "Windows" | No | W/ui/SettingsScreen.kt:100 |
| Subscription / paywall | App Store build only | Free, always unlocked | Platform-specific (by decision) | M/Views/PaywallView.swift |
| Keyboard: Go shortcuts | Cmd+1 All, Cmd+2 History, **Cmd+3 Recently deleted, Cmd+4 Devices** | Ctrl+1 All, Ctrl+2 History, **Ctrl+3 Devices**, no Recently deleted | Windows differs | M/App/LocalPocketMacApp.swift:146-152; W/Main.kt:215-217 |
| Keyboard: New collection, Settings, Quit | Shift+Cmd+N, Cmd+,, Cmd+Q | Same with Ctrl | No | W/Main.kt:211,214,218 |
| Menus (File/Go) | Menu bar commands, incl. Import items | No menu bar (shortcuts and buttons only) | Platform convention | M/App/LocalPocketMacApp.swift:133-152 |
| Apple Notes / Reminders import | Yes | None | Platform-specific | M/Views/NotesImportSheet.swift, RemindersImportSheet.swift |
| Localisation | 21 languages | Mac catalog + Windows.xcstrings; Mac→PC wording via pcKeys; every literal `t()`/`f()` key in W is in a catalog (checked by script) | No | W/WinText.kt:17-60,124-141 |
| Auto-update | None in code (no Sparkle) | None | No (neither) | — |
| Notifications | None besides Dock bounce | One tray balloon on first close | No | W/Main.kt:139 |

## Prioritized gaps

1. **[fix-code] Windows Ctrl+3 / Ctrl+4 do not match the Mac.** Mac: Cmd+3 = Recently deleted, Cmd+4 = Devices. Windows: Ctrl+3 = Devices, and there is no shortcut for Recently deleted (W/Main.kt:217). Fix: map Ctrl+3 to `SidebarItem.Trash` and add Ctrl+4 for Devices.
2. **[fix-code] Windows has no Ctrl+Shift+S "Save Clipboard to Favorites".** The Mac has Shift+Cmd+S (M/App/LocalPocketMacApp.swift:138). Windows has only Ctrl+V while Favorites shows (W/Main.kt:219). Fix: add Ctrl+Shift+S in `shortcuts()` that works from any screen, like the Mac. The Mac has no Cmd+V paste-to-save, so whether to add one there is optional.
3. **[fix-code] Windows detail preview cannot be dragged out.** The Mac detail preview has `.onDrag` (M/Views/DetailPanel.swift:54). Fix: put the same `dragAndDropSource` that FavoritesScreen.kt:262 uses on the Windows detail preview.
4. **[fix-code] Windows does not ask for attention when an invitation or join request arrives.** The Mac bounces the Dock (M/App/AppEnvironment.swift:249,259). Windows only calls `openMainWindow()` (W/AppEnv.kt:182,189), and Windows often won't steal focus, so a two-minute prompt can be missed. Fix: flash the taskbar button (JNA `FlashWindowEx`) or send a tray notification. A notification would need new wording ([needs-user]); flashing would not.
5. **[needs-user] Share vs Save as.** The Mac has Share in the detail and bulk panels (share sheet). Windows has Save as… and Show in File Explorer instead, and no Share. The Mac has no Save as… or Show in Finder for favorites. Decide whether to add the Windows Share UI (DataTransferManager) or keep the current split.
6. **[platform-specific]** Quick Look and inline previews of PDFs/documents, Apple Notes and Reminders import, Full Disk Access and Local Network permission prompts, macOS clipboard-privacy banners, App Store subscription and paywall, the Mac menu bar Commands (Windows has no app menu bar).
7. **No gap on either side (noted for completeness):** neither app has sort options, a grid view, export-all, a custom storage location, an appearance override or auto-update.
