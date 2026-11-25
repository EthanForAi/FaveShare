# mac-history-images — pictures in Mac History

Owner paths: `apple/Mac/**`, this file. No shared package, iOS or core file was edited.

Problem: copying a picture in WeChat or ChatGPT showed a file-name row with a generic icon and "Reference only · 0 bytes copied". The file sat in the other app's temporary or container folder and soon vanished, so the reference broke.

## 1. What changed

**Thumbnails** (`Services/HistoryThumbnails.swift`, `Views/HistoryScreen.swift`)
- `HistoryThumbnails.shared` gets the clip's file from `core.clipContent(id:)`. That is the cached copy in `history-cache/`, or the original through its bookmark, which RustCore resolves. Each read is wrapped in `startAccessingSecurityScopedResource`.
  - Images are decoded with ImageIO (`ImageLoader.decode`) on a detached task.
  - Videos, PDFs and other documents use `QLThumbnailGenerator` with `.thumbnail` only, so no generic icons.
  - Results and misses are cached in memory, keyed by size and clip id (`NSCache`, 400 entries). Duplicate requests that are in flight at the same time are merged.
  - Text, name-only and source-missing clips get no thumbnail.
- `HistoryRow` uses `HistoryThumb`: a 40 pt tile with 12 pt rounded corners (0.3 × size, matching KindTile). Images and videos fill the tile, and videos get a small ▶ badge. Documents are drawn whole on a card. Anything else falls back to the `KindTile`.
- A **Preview** card appears at the top of History's right column when exactly one clip with a picture is selected. It shows the image (640 px, fit, max 220 pt tall, 12 pt corners), the name and the stored-as line.
- Side effect: if the original of a reference is gone, `clipContent` marks the clip source-missing, so the row turns into "Original file is missing" as soon as it is shown.
- Quick panel: it lists Favorites, not History. Its rows now use the existing favorites `Thumb` (34 pt) instead of `KindTile`, so image favorites show their picture there too.

**Temporary copies of temporary images** (`Services/TemporaryImages.swift`, `ClipboardReader.clips(...)`, `ClipboardMonitor.capture`)
- When an **image file URL** is copied (by extension, then the bytes are checked with ImageIO), it is recorded as `NewClip.Content.imageData`. The core then stores it in `history-cache/` under the existing 500 MB / 7-day rules. This applies when the file lives in any of these places:
  - `NSTemporaryDirectory()`, `/private/var/folders/`, `/tmp`, any `…/Library/Caches/…`
  - **anywhere inside another app's sandbox container** (`…/Library/Containers/<app>/…`), or any `…/Library/Group Containers/…`
- Everything else stays a reference (0 bytes): Desktop, Documents, Downloads, Pictures, iCloud Drive (`Library/Mobile Documents`), `/Volumes`.
- Paths are classified with string logic only (`/var` and `/tmp` are mapped to `/private/...`). Nothing is checked on disk before deciding, so classifying never touches another app's private folder.
- Byte sources, in order:
  1. For files inside another app's container, image data that the pasteboard carries next to the URL (PNG, JPEG or TIFF→PNG) is used first. This avoids reading the other app's protected folder, which can raise macOS 14+'s "access data from other apps" prompt.
  2. Otherwise the file itself is read, off the main thread.
  3. If the file can't be read (sandbox, permissions), the pasteboard image data is used.
  4. If neither works, the old behaviour applies: a bookmark reference in the Direct build, name only in the App Store build.
  - The pasteboard data is read synchronously at capture time, and only for a single temporary image URL. The file read happens later on a detached task.
- **Size cap: 50 MB per image** (`TemporaryImages.maxCachedBytes`). A larger file keeps its reference. Reasons:
  - One huge image would crowd out the 500 MB cache.
  - A picture over 50 MB is not the chat-thumbnail case this fixes.
  - It bounds the memory the monitor holds.
  - The same cap applies to the pasteboard fallback.
- Image types the core can't name (`ext_for_mime`: png, jpeg, gif, heic, webp, tiff, bmp) are re-encoded to PNG. Bytes that don't decode keep the reference.
- **Source app**: if Finder or LocalPocket is frontmost (or nothing is) and the copied file sits in a temporary place, the app is taken from the path:
  - `Containers/<bundle id>`
  - `Group Containers/<TEAMID>.<id>` or `group.<id>`
  - any reverse-DNS folder name in a temp or cache path
  - It is resolved with `NSWorkspace.urlForApplication(withBundleIdentifier:)` and the app's display name ("微信"/"WeChat", "ChatGPT"). Names are cached. If nothing resolves, the frontmost app stays.
  - For the reported WeChat case this gives "WeChat" instead of "Finder" only if the file path names WeChat's container or a folder named after its bundle id. I couldn't check WeChat's real paths here.

**Wording**: cached images already show "Temporary copy · <size> · cleared after 7 days" (`CoreText.storedCachedCopy`, already in the catalog in all three languages). The only new string is **"Preview"** (预览 / 預覽), added to `Resources/Localizable.xcstrings`.

**Self-test**: new role `-LPSelfTestRole images` in `App/SelfTestRunner.swift` (Debug only).

## 2. How to build and run

```sh
source scripts/env.sh
cd apple/Mac && xcodegen generate
DD=<scratch>/hist-dd
xcodebuild -project LocalPocketMac.xcodeproj -scheme LocalPocketMac-Direct   -configuration Debug -derivedDataPath $DD build
xcodebuild -project LocalPocketMac.xcodeproj -scheme LocalPocketMac-AppStore -configuration Debug -derivedDataPath $DD build
APP=$DD/Build/Products/Debug/LocalPocketMac.app/Contents/MacOS/LocalPocketMac
# -LPUserFolder must be outside temp places (the scratchpad is under /private/tmp), e.g. apple/Mac/build/hist-userfolder
$APP -LPDataDir <scratch>/lp-img -LPSelfTest <scratch>/out-img -LPSelfTestRole images \
     -LPDeviceName "Img Test" -LPUserFolder <non-temp dir> -AppleLanguages "(en)"
```
Do not run `xcodebuild test` for the Mac app (rule). Never quit test instances by bundle id; the user's real app has the same id. Kill them by PID.

## 3. Results (26 Nov 2026)

- **Both schemes build** with 0 errors and no warnings in app sources.
- **`images` self-test: 25/25 PASS** (real core, isolated folder, through the live `ClipboardMonitor` on the general pasteboard):
  - Path rules: temp, container, group-container, Caches and `/tmp` paths count as temporary. Desktop, Documents, Downloads, Pictures, iCloud Drive, `/Volumes` and the user test folder do not. The group-container prefix is stripped.
  - Temp-folder PNG → image clip, "Temporary copy · 907 KB · cleared after 7 days". It is stored in `history-cache/` with identical bytes, with a 120×80 row thumbnail and a 640×427 preview.
  - JPEG in a fake `…/Library/Containers/com.apple.Preview/Data/tmp/` → temporary copy, source app "Preview" (预览 in Chinese), with a thumbnail.
  - PNG in a user folder → "Reference only · 0 bytes copied", with a thumbnail.
  - Raw PNG data (screenshot-style) → temporary copy, with a thumbnail.
  - Temp file made unreadable (mode 000) with PNG data alongside → the pasteboard's bytes are cached.
  - 57.6 MB temp TIFF → stays a reference.
  - Temp source deleted → the cached clip is still available. Starring it creates a favorite whose file has the original image's SHA-256.
- **Copies from another process** (a small Swift `NSPasteboard` writer, app left running with `-LPStayOpen YES`):
  - temp PNG → cached, 156,857 bytes = file size
  - Desktop-like PNG → reference (`cache_name` empty)
  - raw PNG → cached
  - The source app was the frontmost app (Chrome), as expected.
- Screenshots: `apple/Mac/screenshots/history-images/history-images-light.png` and `-dark.png`. They show row thumbnails, the selected clip's Preview card, the reference row, and the over-cap TIFF whose original the test deleted ("Original file is missing").
- Cleanup: the scratch data folders, test images, derived data and the user-folder stand-in were removed. Test instances were quit by PID, and the general pasteboard was cleared afterwards. `/Applications/LocalPocket.app`, its data folder and Keychain items were not touched.

## 4. Deviations

- **All of another app's container counts as temporary**, not only its `Data/tmp` and `Data/Library/Caches`. WeChat keeps message pictures under `Data/Library/Application Support/…`. Files in another app's private container are managed by that app, not the user, and can vanish at any time. Containers' `Desktop`/`Downloads` symlinks don't matter, because copied paths are the real ones under `~`. LocalPocket's own container is excluded.
- Only **images** get temporary copies. A temporary PDF or video from a chat app is still a reference, because the core's pathless cache takes images only (`NewClip.Content.imageData`).
- A cached image's title is **"Image"**: `imageData` has no file name, so `msg_picture_….jpg` is not kept and can't be searched for. That name was meaningless in the reported cases, but see the contract request below.

## 5. Contract requests

1. `NewClip.Content.imageData(Data, mime: String, name: String? = nil)`, plus storing the name in `clip.file_name` in `lp-store` history, so cached images keep their file name for the title and search.
2. Optional: a general "temporary file copy" clip (any type, under the same cache rules), so temporary PDFs and videos from chat apps could be kept too.

## 6. Not verified / gaps

- Not run against real WeChat or ChatGPT copies. Their real paths, and whether they put image data next to the URL, were not observed. The rules cover the documented and typical locations.
- The App Store (sandboxed) build was **built but not run** for this flow. By design it either reads the file (if the pasteboard URL carries a sandbox extension) or falls back to pasteboard image data, then name only.
- Whether reading a file inside another app's container prompts on macOS 14+ for the Direct build was not observed. Pasteboard data is preferred there to avoid it.
- The quick panel doesn't list History, so there are no History thumbnails there. Its favorite rows now show favorite thumbnails.
- `LocalPocketMacTests` were not run (rule). The existing `testClipsPerBuildFlavor` uses a temp `.pdf`, which is not an image, so it is unaffected. The new parameter has a default value, so existing calls still compile.
