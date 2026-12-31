<p align="center">
  <a href="README.md">English</a> · <a href="README.zh-Hans.md">简体中文</a> · <b>繁體中文</b>
</p>

<p align="center">
  <a href="https://faveshare.wiseengage.ai/zh-hant/"><img src="website/assets/img/share-hant.jpg" alt="FaveShare：手機傳到電腦，直接貼上" width="860"></a>
</p>

<h1 align="center">FaveShare</h1>

<p align="center">
  照片、影片、檔案、文字，在 iPhone、Mac、Android 和 Windows 之間隨手傳。<br>
  還會用到的，收藏起來；需要一起用的，和家人、團隊共享。<br>
  <b>直接走你的 Wi-Fi，不用帳號，不經雲端。</b>
</p>

<p align="center">
  <a href="#下載"><b>下載</b></a> ·
  <a href="https://faveshare.wiseengage.ai/zh-hant/">官網</a> ·
  <a href="https://faveshare.wiseengage.ai/zh-hant/moments.html">影片</a> ·
  <a href="https://faveshare.wiseengage.ai/zh-hant/support.html">支援</a> ·
  <a href="docs/development.md">自己編譯（英文）</a>
</p>

## 看看效果

手機聊天裡收到一份合約和一張照片，可你正在電腦前工作。分享到電腦，直接貼上。

<p align="center">
  <img src="docs/images/send-hant.webp" alt="從 iPhone 的聊天裡把兩個檔案分享到 Windows 電腦，再按 Ctrl V 貼上" width="800">
</p>

## 三件事，一個 App

| | |
|---|---|
| **傳送** | 在手機上分享，到電腦上貼上；也可以在電腦上複製，到手機上貼上。照片、影片、檔案保持原畫質，檔名也不變。 |
| **收藏** | 地址、護照、報價單、總在用的提示詞，存一次就好。用收藏夾分類，一搜就有，你的每台裝置上都有，離線也能用。 |
| **共享** | 把收藏夾設為**團隊**，家人或同事就都有了。其他的都是**僅自己**。 |

還有這些：

- **剪貼簿歷史**，一個快速鍵就能打開：Mac 按 <kbd>⌘⇧V</kbd>，Windows 按 <kbd>Ctrl+Alt+V</kbd>。
- **刪錯了，30 天內可以復原**：刪掉的收藏先放在「最近刪除」裡。
- **改動不會遺失**：兩台裝置都改了同一條？兩個版本都留著，由你來選。
- **搬進來很方便**：可以匯入Apple 備忘錄（Mac）和提醒事項（Mac 和 iPhone）。
- **支援 21 種語言。**

## 大家用它做什麼

點圖片看影片，每段約 20 秒。

| | |
|:---:|:---:|
| [![AI 程式開發](website/assets/video/hant/ai-coding.jpg)](https://faveshare.wiseengage.ai/zh-hant/moments.html#ai-coding)<br>**AI 程式開發和測試**<br>手機上的 bug，直接貼給 AI | [![原圖傳輸](website/assets/video/hant/original.jpg)](https://faveshare.wiseengage.ai/zh-hant/moments.html#original)<br>**原圖傳輸**<br>照片、影片、大檔案，原樣傳到電腦 |
| [![重要資料](website/assets/video/hant/forms.jpg)](https://faveshare.wiseengage.ai/zh-hant/moments.html#forms)<br>**重要資料**<br>證件、照片、證書，填表時直接用 | [![夫妻和家人](website/assets/video/hant/family.jpg)](https://faveshare.wiseengage.ai/zh-hant/moments.html#family)<br>**夫妻和家人**<br>兩個人都要用的資料，放在一起 |

[看看全部八個場景 →](https://faveshare.wiseengage.ai/zh-hant/moments.html)

## 四個平台都能用

<p align="center">
  <img src="docs/images/apps-hant.webp" alt="FaveShare 在 Mac、Windows 電腦、iPhone 和 Android 手機上的畫面，內容均為範例" width="900">
</p>

## 下載

| | 系統需求 | 下載 | 價格 |
|---|---|---|---|
| **iPhone** | iOS 17 或更高版本 | [App Store](https://apps.apple.com/app/id6839469756) | 首月免費，之後每月 0.99 美元。<br>一份訂閱，iPhone 和 Mac 都能用。 |
| **Mac** | macOS 14 或更高版本，Apple 晶片或 Intel | [Mac App Store](https://apps.apple.com/app/id6839469756?platform=mac) | 和 iPhone 共用一份訂閱 |
| **Android** | Android 8.0 或更高版本，64 位元 | [Google Play](https://play.google.com/store/apps/details?id=com.localpocket.android) 或 [APK](https://faveshare.wiseengage.ai/zh-hant/download.html) | 免費 |
| **Windows** | Windows 10（1809）或 11，64 位元 | [安裝程式](https://faveshare.wiseengage.ai/zh-hant/download.html) | 免費 |

這是美國的價格，其他地區以當地 App Store 顯示為準。

### 一分鐘完成設定

1. **兩台都裝上。** 連同一個 Wi-Fi，並都打開 FaveShare。
2. **先從一台開始。** 選擇「這是我的第一台裝置」。
3. **再加入另一台。** 打開「裝置」，點它旁邊的「加入」。兩邊數字一樣，就點「接受」。

要加家人或同事？改點「邀請」，對方只會看到你的團隊收藏夾。

找不到另一台裝置？[看看要檢查什麼。](https://faveshare.wiseengage.ai/zh-hant/support.html)

## 隱私，從設計開始

```mermaid
flowchart LR
    phone["📱 你的手機"] <-- "端對端加密，走你自己的 Wi-Fi" --> computer["💻 你的電腦"]
    computer <-- "只有團隊收藏夾" --> family["👪 家人或團隊"]
```

- **沒有伺服器。** 你的裝置只和彼此通訊，沒有網際網路也能用。
- **沒有帳號，也不收集使用資料。** 什麼都不用註冊。
- **裝置之間加密傳輸**，金鑰由每台裝置自己產生，也只留在自己那裡。
- **剪貼簿只會到你自己的裝置**，絕不會傳給團隊裡的其他人，也可以關掉。
- **原始碼開放**，以上每一條你都可以自己查證（以下文件為英文）：[安全協定](docs/protocol.md)、[同步協定](docs/protocol-sync.md)、
  [傳送協定](docs/protocol-send.md)。

相應的取捨是：裝置要連在同一個 Wi-Fi 或區域網路裡才會同步，不能透過網際網路同步。

## 技術架構

儲存、加密和同步都由同一個 Rust 核心完成，每個平台的 App 都是在它之上的原生應用程式。

| 目錄 | 內容 |
|---|---|
| [`core/`](core) | Rust 核心：收藏資料庫、搜尋、加密、同步、網路 |
| [`apple/`](apple) | iPhone 和 Mac App（SwiftUI） |
| [`kotlin/`](kotlin) | Android 和 Windows App（Compose） |
| [`website/`](website) | 官網 |
| [`docs/`](docs) | [架構](docs/architecture.md)、協定和設計說明（英文） |

想自己編譯、測試和執行，請看 **[docs/development.md](docs/development.md)**（英文）：

```sh
scripts/dev doctor    # 檢查目前環境能不能編譯
scripts/dev setup     # 只需一次：編譯 Rust 核心，產生 Xcode 專案
scripts/dev check     # 只跑和你的改動有關的測試
```

發現了問題，或者想要新功能？[提一個 issue。](https://github.com/EthanForAi/FaveShare/issues) issue 是公開的，請不要寫個人資訊。

## 授權

Copyright (C) 2026 OPENIM CORPORATION LIMITED

FaveShare 是自由軟體，僅以 [GNU Affero 通用公眾授權條款第 3 版](LICENSE)（`AGPL-3.0-only`）授權，不提供任何擔保。
