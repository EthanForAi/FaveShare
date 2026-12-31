<p align="center">
  <b>English</b> · <a href="README.zh-Hans.md">简体中文</a> · <a href="README.zh-Hant.md">繁體中文</a>
</p>

<p align="center">
  <a href="https://faveshare.wiseengage.ai/"><img src="website/assets/img/share-en.jpg" alt="FaveShare: from your phone to your computer, ready to paste" width="860"></a>
</p>

<h1 align="center">FaveShare</h1>

<p align="center">
  Send photos, videos, files and text between your iPhone, Mac, Android and Windows devices.<br>
  Save what you’ll need again. Share it with your family and team.<br>
  <b>Straight over your Wi-Fi. No account, no cloud.</b>
</p>

<p align="center">
  <a href="#download"><b>Download</b></a> ·
  <a href="https://faveshare.wiseengage.ai/">Website</a> ·
  <a href="https://faveshare.wiseengage.ai/moments.html">Videos</a> ·
  <a href="https://faveshare.wiseengage.ai/support.html">Support</a> ·
  <a href="docs/development.md">Build it yourself</a>
</p>

## See it work

A contract and a photo arrive in a chat on your phone, but you work on a computer. Share them to your PC, then paste.

<p align="center">
  <img src="docs/images/send-en.webp" alt="Two files are shared from a chat on an iPhone to a Windows PC and pasted there with Ctrl V" width="800">
</p>

## Three jobs, one app

| | |
|---|---|
| **Send** | Share on your phone, paste on your computer. Or copy on your computer and paste on your phone. Photos, videos and files keep their original quality and their names. |
| **Save** | Keep the address, the passport scan, the price list, the prompt you always reuse. Sorted in collections, found by search, on all your devices, even offline. |
| **Share** | Mark a collection **Team** and everyone in your family or team has it. Everything else stays **Only me**. |

You also get:

- **Clipboard history**, one shortcut away: <kbd>⌘⇧V</kbd> on the Mac, <kbd>Ctrl+Alt+V</kbd> on Windows.
- **30 days to undo**: deleted favorites wait in *Recently deleted*.
- **No lost edits**: changed the same thing on two devices? Both versions are kept until you choose.
- **Import** from Apple Notes (Mac) and Reminders (Mac and iPhone).
- **21 languages.**

## What people use it for

Click a picture to watch the video (about 20 seconds each).

| | |
|:---:|:---:|
| [![AI coding](website/assets/video/en/ai-coding.jpg)](https://faveshare.wiseengage.ai/moments.html#ai-coding)<br>**AI coding**<br>Bugs from your phone, pasted into your AI tool | [![Original quality](website/assets/video/en/original.jpg)](https://faveshare.wiseengage.ai/moments.html#original)<br>**Original quality**<br>Full-size photos, videos and files |
| [![Forms](website/assets/video/en/forms.jpg)](https://faveshare.wiseengage.ai/moments.html#forms)<br>**Important information**<br>IDs, photos and certificates, ready for any form | [![Family](website/assets/video/en/family.jpg)](https://faveshare.wiseengage.ai/moments.html#family)<br>**Couples and families**<br>One library for the papers you both need |

[See all eight →](https://faveshare.wiseengage.ai/moments.html)

## One app on all four

<p align="center">
  <img src="docs/images/apps-en.webp" alt="FaveShare on a Mac, a Windows PC, an iPhone and an Android phone, with sample data" width="900">
</p>

## Download

| | Needs | Get it | Price |
|---|---|---|---|
| **iPhone** | iOS 17 or later | [App Store](https://apps.apple.com/app/id6839469756) | First month free, then $0.99 a month.<br>One subscription covers iPhone and Mac. |
| **Mac** | macOS 14 or later, Apple silicon or Intel | [Mac App Store](https://apps.apple.com/app/id6839469756?platform=mac) | The same subscription |
| **Android** | Android 8.0 or later, 64-bit | [Google Play](https://play.google.com/store/apps/details?id=com.localpocket.android) or [APK](https://faveshare.wiseengage.ai/download.html) | Free |
| **Windows** | Windows 10 (1809) or 11, 64-bit | [Installer](https://faveshare.wiseengage.ai/download.html) | Free |

US price; your App Store shows your local price.

### Set up in a minute

1. **Install it on both.** Keep them on the same Wi-Fi and open FaveShare on each.
2. **Start on one.** Choose *This is my first device*.
3. **Add the other.** Open *Devices* and choose *Add* next to it. Both show the same number? Tap *Accept*.

Adding family or a teammate? Choose *Invite* instead. They see only your Team collections.

Can’t see the other device? [Here’s what to check.](https://faveshare.wiseengage.ai/support.html)

## Private by design

```mermaid
flowchart LR
    phone["📱 Your phone"] <-- "end-to-end encrypted, over your own Wi-Fi" --> computer["💻 Your computer"]
    computer <-- "Team collections only" --> family["👪 Family or team"]
```

- **No server.** Your devices talk only to each other, and it works without internet.
- **No account, no analytics.** There is nothing to sign up for.
- **Encrypted between devices**, with keys that each device makes and keeps for itself.
- **Your clipboard goes only to your own devices**, never to your team. You can turn that off.
- **Open source**, so you can check all of this: [security protocol](docs/protocol.md), [sync protocol](docs/protocol-sync.md),
  [sending](docs/protocol-send.md).

The trade-off: devices sync only while they are on the same Wi-Fi or network, not over the internet.

## How it is built

One core written in Rust does the storage, encryption and sync. Each app is native on top of it.

| Path | What |
|---|---|
| [`core/`](core) | Rust core: library, search, encryption, sync, networking |
| [`apple/`](apple) | iPhone and Mac apps (SwiftUI) |
| [`kotlin/`](kotlin) | Android and Windows apps (Compose) |
| [`website/`](website) | The website |
| [`docs/`](docs) | [Architecture](docs/architecture.md), protocols and design notes |

To build, test and run the apps, start with **[docs/development.md](docs/development.md)**:

```sh
scripts/dev doctor    # is this checkout able to build
scripts/dev setup     # once: Rust core and Xcode projects
scripts/dev check     # the tests your changes need
```

Found a bug or missing something? [Open an issue.](https://github.com/EthanForAi/FaveShare/issues) Please leave out
personal data: issues are public.

## License

Copyright (C) 2026 OPENIM CORPORATION LIMITED

FaveShare is free software under the [GNU Affero General Public License, version 3](LICENSE) only
(`AGPL-3.0-only`). It comes without any warranty.
