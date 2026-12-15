import UIKit
import SwiftUI
import UniformTypeIdentifiers
import ImageIO
import LocalPocketInbox
import LocalPocketKit
import LocalPocketUI

/// Share Extension entry point. Copies shared items into the App Group inbox and finishes; the main
/// app imports them (architecture §10.2). No database, no core, no whole-file reads.
final class ShareViewController: UIViewController {
    private var model: ShareModel?

    override func viewDidLoad() {
        super.viewDidLoad()
        view.backgroundColor = .clear
        startShareActivityLog()
        ActivityLog.screen("Share Extension")
        let model = ShareModel(context: extensionContext, sender: makeShareSender())
        self.model = model
        let host = UIHostingController(rootView: ShareComposeView(model: model))
        host.view.backgroundColor = .clear
        addChild(host)
        host.view.translatesAutoresizingMaskIntoConstraints = false
        view.addSubview(host.view)
        NSLayoutConstraint.activate([
            host.view.leadingAnchor.constraint(equalTo: view.leadingAnchor),
            host.view.trailingAnchor.constraint(equalTo: view.trailingAnchor),
            host.view.topAnchor.constraint(equalTo: view.topAnchor),
            host.view.bottomAnchor.constraint(equalTo: view.bottomAnchor),
        ])
        host.didMove(toParent: self)
        Task { await model.load() }
    }
}

/// One shareable thing found in the extension input.
struct SharedItem: Identifiable {
    let id = UUID()
    let type: InboxItemType
    let provider: NSItemProvider
    /// The registered type identifier to load (keeps the original format).
    let typeIdentifier: String
    var title: String
    var detail: String

    var favoriteKind: FavoriteKind {
        switch type {
        case .text: return .text
        case .link: return .link
        case .image: return .image
        case .movie: return .video
        case .file: return .file
        }
    }
}

@MainActor
@Observable
final class ShareModel {
    enum Phase: Equatable {
        case loading, ready, saving, done, failed(String)
        /// Sending to a device (Send to …); `name` is the device's.
        case sending(name: String)
        case sent(name: String)
    }

    /// One "Send to" row's state.
    enum SendRow: Equatable {
        case idle
        /// `fraction` nil: indeterminate (text only, or before the first progress).
        case sending(fraction: Double?)
        /// The message under the row; the row can be tapped again.
        case failed(String)
    }

    var items: [SharedItem] = []
    var collections: [CollectionsSnapshot.Entry] = []
    var selectedCollection: String?
    var phase: Phase = .loading {
        didSet {
            guard phase != oldValue else { return }
            switch phase {
            case .failed(let m): ActivityLog.shownError(m)
            case .sending: ActivityLog.info("send", "Sending to a device")
            case .sent: ActivityLog.info("send", "Sent to a device")
            default: ActivityLog.info("send", "Share card: \(phase)")
            }
        }
    }
    var pageTitle: String?

    /// "Send to": my other devices from the kit (empty without one: the section is hidden).
    var targets: [SendTarget] = []
    var sendRows: [String: SendRow] = [:]

    private weak var context: NSExtensionContext?
    private let writer = InboxWriter(group: .shared())
    private let sender: ShareSending?
    /// The subscription check (tests replace it).
    var sendingAllowed: () async -> Bool = { await ShareModel.savingAllowed(group: .shared()) }
    /// How long the card stays after Done (tests shorten it).
    var closeDelay: Duration = .milliseconds(900)

    init(context: NSExtensionContext?, sender: ShareSending? = nil) {
        self.context = context
        self.sender = sender
        collections = CollectionsSnapshot.load(from: .shared()).collections
        targets = SendText.ordered(sender?.targets() ?? [])
    }

    /// The card's latest Bonjour browse (started by `load`, or by a send that came first).
    private var discovery: Task<Void, Never>?
    /// Instances the latest browse found.
    private var seenInstances: Set<String> = []
    /// A send already used the latest browse: the next tap looks again.
    private var browseUsed = false

    /// Browses Bonjour briefly and marks the targets that answer as "Nearby". The card opens with
    /// one browse: later calls wait for the same one.
    func discover() async {
        if discovery == nil { startBrowse(for: nil) }
        await discovery?.value
    }

    /// What a send to `target` waits for: the card's browse, and a new one that looks for the
    /// target when that browse missed it or an earlier try already used it. One browse for the
    /// card's whole life made every later tap fail too: the message says to check the Wi-Fi, but
    /// after joining the right one the next tap still sent to what the first browse had (not)
    /// found (2026-12-15).
    private func discover(for target: SendTarget) async {
        await discover()
        let missed = target.instance.map { !seenInstances.contains($0) } ?? false
        if browseUsed || missed {
            startBrowse(for: target)
            await discovery?.value
        }
        browseUsed = true
    }

    private func startBrowse(for target: SendTarget?) {
        guard let sender, !targets.isEmpty else { return }
        browseUsed = false
        discovery = Task { @MainActor in
            let seen = await sender.browse(for: target)
            seenInstances = seen.instances
            // Only what this browse saw: a device that is gone is not "Nearby" any more.
            targets = SendText.markNearby(targets.map { t in var t = t; t.online = false; return t }, seenInstances: seen.instances)
            ActivityLog.info("bonjour", "Share browse\(target == nil ? "" : " again"): \(seen.instances.count) instances, \(seen.endpoints.count) addresses; \(targets.filter(\.online).count) of \(targets.count) targets nearby")
        }
    }

    // MARK: Reading input

    func load() async {
        let inputs = (context?.inputItems as? [NSExtensionItem]) ?? []
        pageTitle = inputs.compactMap { $0.attributedContentText?.string }.first { !$0.isEmpty }
        var found: [SharedItem] = []
        for input in inputs {
            for p in input.attachments ?? [] {
                if let item = await Self.classify(p) { found.append(item) }
            }
        }
        // Safari shares a URL plus the page text; keep the link only.
        if found.contains(where: { $0.type == .link }) { found.removeAll { $0.type == .text } }
        items = found
        ActivityLog.info("send", "Share input: \(found.count) items (\(found.map { "\($0.type)" }.joined(separator: ",")))\(pageTitle == nil ? "" : ", page title"); \(targets.count) send targets")
        phase = found.isEmpty ? .failed(String(localized: "FaveShare can't save this kind of item.")) : .ready
        if !found.isEmpty { await discover() }
    }

    static func classify(_ p: NSItemProvider) async -> SharedItem? {
        func registered(conformingTo t: UTType) -> String? {
            p.registeredTypeIdentifiers.first { UTType($0)?.conforms(to: t) == true }
        }
        let name = p.suggestedName
        if let t = registered(conformingTo: .movie) {
            return SharedItem(type: .movie, provider: p, typeIdentifier: t, title: name ?? String(localized: "Video"), detail: String(localized: "Video"))
        }
        if let t = registered(conformingTo: .image) {
            return SharedItem(type: .image, provider: p, typeIdentifier: t, title: name ?? String(localized: "Photo"), detail: String(localized: "Image · original quality"))
        }
        let fileURLType = registered(conformingTo: .fileURL)
        if fileURLType == nil, let t = registered(conformingTo: .url) {
            let url = await loadURL(p, t)
            return SharedItem(type: .link, provider: p, typeIdentifier: t, title: url?.host() ?? String(localized: "Link"), detail: url?.absoluteString ?? "")
        }
        // Text only when it is text: a .txt, .md, .csv or code file offers public.plain-text too,
        // and stays a file (the Mac then puts the file itself on the clipboard, not its contents).
        if let t = registered(conformingTo: .plainText), await !isFile(p, textType: t) { return await textItem(p, t) }
        // A file URL conforms to public.data too (its bytes are the URL, not the file): a zip or
        // another plain-data file is its own type; an item that offers only the URL is handled below.
        let dataType = p.registeredTypeIdentifiers.first { UTType($0).map { $0.conforms(to: .data) && !$0.conforms(to: .url) } ?? false }
        if let t = registered(conformingTo: .content) ?? dataType {
            var title = name
            if title == nil { title = await fileName(p) }
            return SharedItem(type: .file, provider: p, typeIdentifier: t, title: title ?? String(localized: "File"),
                              detail: UTType(t)?.localizedDescription ?? String(localized: "File"))
        }
        if let t = fileURLType {
            // Only a file URL: `write` copies from the URL under its security scope.
            let url = await loadURL(p, t)
            // WeChat shares a picture this way, as "64.pic_hd": a picture or video is still one
            // (2026-12-13: it was saved as an unknown file and never showed as a picture).
            if let url, url.isFileURL, let media = mediaType(ofFile: url) {
                let title = name ?? namedForContent(url.lastPathComponent, file: url)
                return media == .movie
                    ? SharedItem(type: .movie, provider: p, typeIdentifier: t, title: title, detail: String(localized: "Video"))
                    : SharedItem(type: .image, provider: p, typeIdentifier: t, title: title, detail: String(localized: "Image · original quality"))
            }
            return SharedItem(type: .link, provider: p, typeIdentifier: t, title: url?.lastPathComponent ?? String(localized: "File"),
                              detail: String(localized: "File"))
        }
        return nil
    }

    /// The picture type of a file's bytes (ImageIO reads only the start), or nil if it isn't one.
    nonisolated static func sniffedImageType(_ url: URL) -> UTType? {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        guard let src = CGImageSourceCreateWithURL(url as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary),
              let id = CGImageSourceGetType(src) as String?, let t = UTType(id), t.conforms(to: .image),
              CGImageSourceGetCount(src) > 0 else { return nil }
        return t
    }

    /// Whether the name's extension leaves room for the bytes to decide: none, one no app knows
    /// ("pic_hd"), or a picture's (WeChat's ".pic" reads as Apple's old PICT format).
    nonisolated private static func extensionMayBeWrong(_ name: String) -> Bool {
        let ext = (name as NSString).pathExtension
        guard !ext.isEmpty, let t = UTType(filenameExtension: ext) else { return true }
        return t.isDynamic || t.conforms(to: .image)
    }

    /// Image or movie for a shared file (nil: anything else). The bytes decide for a picture
    /// whose name doesn't say it or says it wrongly ("64.pic_hd", "12.pic"); a known movie or
    /// picture extension is trusted when the bytes can't be read.
    nonisolated static func mediaType(ofFile url: URL) -> InboxItemType? {
        let ext = url.pathExtension
        let byName = ext.isEmpty ? nil : UTType(filenameExtension: ext)
        if let byName, !byName.isDynamic, byName.conforms(to: .movie) { return .movie }
        if extensionMayBeWrong(url.lastPathComponent), sniffedImageType(url) != nil { return .image }
        if let byName, !byName.isDynamic, byName.conforms(to: .image) { return .image }
        return nil
    }

    /// `name` with the extension of the picture `file` holds, when its own doesn't match
    /// ("64.pic_hd" → "64.png", "12.pic" → "12.jpg"); otherwise `name` unchanged. The Mac and
    /// other apps then see a picture with the right type.
    nonisolated static func namedForContent(_ name: String, file: URL) -> String {
        guard extensionMayBeWrong(name), let sniffed = sniffedImageType(file),
              let ext = sniffed.preferredFilenameExtension else { return name }
        let current = (name as NSString).pathExtension
        if let own = UTType(filenameExtension: current), !own.isDynamic, own == sniffed || own.conforms(to: sniffed) || sniffed.conforms(to: own) {
            return name
        }
        let stem = current.isEmpty ? name : (name as NSString).deletingPathExtension
        // "jpg", as the core names a JPEG (iOS prefers "jpeg").
        return (stem.isEmpty ? String(localized: "Photo") : stem) + "." + (sniffed == .jpeg ? "jpg" : ext)
    }

    /// Documents that may also offer their text (a PDF's or a Word file's): the document is what was shared.
    nonisolated private static let documentTypes: [UTType] =
        [.pdf, .archive, .spreadsheet, .presentation, .epub] + ["doc", "pages", "key", "numbers"].compactMap { UTType(filenameExtension: $0) }

    /// Whether a provider offering plain text (`t`) is really a file: a .txt, .md, .csv, .log or
    /// code file from Files, Mail or another app offers the same type as a text selection. It is a
    /// file when the provider also offers its file URL (Files does), its first and richest type is
    /// a document (a PDF that also offers its text), its suggested name is a text file's name, or
    /// the text type itself hands over a file (a file URL, or bytes with a file name). Rich text
    /// (Notes, Mail) stays text.
    nonisolated static func isFile(_ p: NSItemProvider, textType t: String) async -> Bool {
        let types = p.registeredTypeIdentifiers.compactMap { UTType($0) }
        if types.contains(where: { $0.conforms(to: .fileURL) }) { return true }
        if let first = types.first, !first.conforms(to: .text), documentTypes.contains(where: { first.conforms(to: $0) }) { return true }
        if let name = p.suggestedName, !(name as NSString).pathExtension.isEmpty,
           UTType(filenameExtension: (name as NSString).pathExtension)?.conforms(to: .text) == true { return true }
        return await withCheckedContinuation { c in
            let named = !(p.suggestedName ?? "").isEmpty
            p.loadItem(forTypeIdentifier: t, options: nil) { item, _ in
                if let u = item as? URL { c.resume(returning: u.isFileURL) } else { c.resume(returning: named && item is Data) }
            }
        }
    }

    private static func textItem(_ p: NSItemProvider, _ t: String) async -> SharedItem? {
        let text = await loadText(p, t) ?? ""
        let first = text.split(whereSeparator: \.isNewline).first.map(String.init) ?? ""
        return SharedItem(type: .text, provider: p, typeIdentifier: t, title: String(first.prefix(60)), detail: String(localized: "Text · \(text.count) characters"))
    }

    nonisolated static func loadURL(_ p: NSItemProvider, _ t: String) async -> URL? {
        await withCheckedContinuation { c in
            p.loadItem(forTypeIdentifier: t, options: nil) { item, _ in
                if let u = item as? URL { c.resume(returning: u) }
                else if let d = item as? Data { c.resume(returning: url(from: d, t)) }
                else if let s = item as? String { c.resume(returning: URL(string: s)) }
                else { c.resume(returning: nil) }
            }
        }
    }

    /// A URL handed over as data: archived by `NSURL` (an app sharing a URL object, and the system's
    /// own file-URL provider), or the URL's bytes.
    nonisolated static func url(from d: Data, _ t: String) -> URL? {
        if let u = try? NSURL.object(withItemProviderData: d, typeIdentifier: t) as URL, u.scheme != nil { return u }
        return URL(dataRepresentation: d, relativeTo: nil)
    }

    /// The name of the file a provider shares, from its file URL (Files offers one), when it has no suggested name.
    nonisolated static func fileName(_ p: NSItemProvider) async -> String? {
        guard let t = p.registeredTypeIdentifiers.first(where: { UTType($0)?.conforms(to: .fileURL) == true }),
              let url = await loadURL(p, t), url.isFileURL, !url.lastPathComponent.isEmpty else { return nil }
        return url.lastPathComponent
    }

    nonisolated static func loadText(_ p: NSItemProvider, _ t: String) async -> String? {
        await withCheckedContinuation { c in
            p.loadItem(forTypeIdentifier: t, options: nil) { item, _ in
                if let s = item as? String { c.resume(returning: s) }
                else if let d = item as? Data { c.resume(returning: String(data: d, encoding: .utf8)) }
                else if let a = item as? NSAttributedString { c.resume(returning: a.string) }
                else if let u = item as? URL, u.isFileURL, let s = try? String(contentsOf: u, encoding: .utf8) { c.resume(returning: s) }
                else { c.resume(returning: nil) }
            }
        }
    }

    // MARK: Saving

    func save() async {
        guard phase == .ready else { return }
        ActivityLog.ui("Tapped Save (share sheet, \(items.count) items, \(selectedCollection == nil ? "no collection" : "collection \(ActivityLog.short(selectedCollection!))"))")
        phase = .saving
        // Saving needs the subscription (the free month counts).
        guard await Self.savingAllowed(group: .shared()) else {
            phase = .failed(String(localized: "Saving needs a FaveShare subscription. Open FaveShare to start your free month."))
            return
        }
        let collection = selectedCollection
        let title = items.count == 1 ? pageTitle : nil
        var failures = 0
        for item in items {
            do {
                try await write(item, collection: collection, title: title)
            } catch {
                ActivityLog.warn("send", "Inbox write failed (\(item.type)): \(error.localizedDescription)")
                failures += 1
            }
        }
        if failures == items.count {
            phase = .failed(String(localized: "Couldn't save. Free up some space and try again."))
            return
        }
        InboxSignal.post()
        phase = .done
        try? await Task.sleep(for: .milliseconds(900))
        context?.completeRequest(returningItems: [], completionHandler: nil)
    }

    // MARK: Sending (Send to …)

    /// Sends everything on the card to `target`. Failures stay under the row; it can be tapped again.
    func send(to target: SendTarget) async {
        guard let sender, phase == .ready else { return }
        if case .sending = sendRows[target.id] ?? .idle { return }
        ActivityLog.ui("Tapped Send to \(target.kind.rawValue) \(ActivityLog.short(target.id)) (\(items.count) items)")
        // Sending from here on, before anything is awaited: a second tap during the
        // subscription check started a second send of the same photo (2026-12-03: one came
        // back "busy", the other and a third tap both arrived).
        phase = .sending(name: target.name)
        sendRows[target.id] = .sending(fraction: nil)
        guard await sendingAllowed() else {
            sendRows[target.id] = .failed(SendText.needsSubscription)
            phase = .ready
            return
        }
        let tmp = FileManager.default.temporaryDirectory.appendingPathComponent("send-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: tmp) }
        let outcome: SendOutcome
        do {
            var prepared: [SendItem] = []
            for item in items { prepared.append(try await Self.sendItem(item, tempDir: tmp)) }
            // The browse has the device's current address; the kit only its last-known ones,
            // which can be stale. A tap before the browse ended sent without it and timed out
            // although the device was right there (2026-12-03, photos; a text worked only
            // because the subscription check happened to take longer than the browse).
            let waitStart = Date()
            await discover(for: target)
            let waited = Date().timeIntervalSince(waitStart)
            if waited > 0.05 { ActivityLog.info("send", "Waited \(Int(waited * 1000)) ms for the browse") }
            let id = target.id
            let progress: SendProgressHandler = { [weak self] done, total in
                guard total > 0 else { return }
                let f = min(1, Double(done) / Double(total))
                Task { @MainActor in
                    if case .sending = self?.sendRows[id] ?? .idle { self?.sendRows[id] = .sending(fraction: f) }
                }
            }
            outcome = try await sender.send(to: target, items: prepared, progress: progress)
        } catch {
            ActivityLog.warn("send", "Send failed: \(error.localizedDescription)")
            sendRows[target.id] = .failed(SendText.message(for: error, target: target.name))
            phase = .ready
            return
        }
        if let message = SendText.message(for: outcome, itemCount: items.count, target: target.name) {
            ActivityLog.shownError(message)
            sendRows[target.id] = .failed(message)
            phase = .ready
            return
        }
        sendRows[target.id] = .idle
        phase = .sent(name: target.name)
        try? await Task.sleep(for: closeDelay)
        context?.completeRequest(returningItems: [], completionHandler: nil)
    }

    /// What to send for one shared item: text inline; files streamed into `tempDir` (never read
    /// into memory, videos included). A file that can't be read throws `.sourceMissing`.
    nonisolated static func sendItem(_ item: SharedItem, tempDir: URL) async throws -> SendItem {
        switch item.type {
        case .text:
            guard let text = await loadText(item.provider, item.typeIdentifier) else { throw CoreError.sourceMissing }
            return SendItem(kind: .text, text: text)
        case .link:
            guard let url = await loadURL(item.provider, item.typeIdentifier) else { throw CoreError.sourceMissing }
            guard url.isFileURL else { return SendItem(kind: .link, text: url.absoluteString) }
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            let dest = try copy(url, name: url.lastPathComponent, into: tempDir)
            return SendItem(kind: Self.kind(forFile: dest), name: dest.lastPathComponent, mime: mime(dest), fileURL: dest)
        case .image, .movie, .file:
            let t = item.typeIdentifier
            let dest: URL
            do {
                dest = try await withFile(item.provider, t) { url, name in try copy(url, name: name, into: tempDir) }
            } catch { throw CoreError.sourceMissing }
            return SendItem(kind: item.favoriteKind, name: dest.lastPathComponent, mime: mime(dest) ?? UTType(t)?.preferredMIMEType, fileURL: dest)
        }
    }

    /// Calls `body` with the provider's file for `t` and the name to keep: its file
    /// representation (only valid inside the callback, so `body` copies it at once, streamed), or,
    /// when the provider hands over only a file URL (a text file from some apps), that file under
    /// its security scope. The name is the suggested one, or the shared file's own, given the
    /// file's extension when it has none.
    nonisolated static func withFile<T: Sendable>(_ p: NSItemProvider, _ t: String,
                                                  _ body: @escaping @Sendable (URL, String) throws -> T) async throws -> T {
        // The file's own name: the system's copy is named after its type ("text.txt", "PDF document.pdf").
        let suggested = p.suggestedName?.isEmpty == false ? p.suggestedName : await fileName(p)
        func name(for url: URL) -> String {
            guard let suggested, !suggested.isEmpty else { return url.lastPathComponent }
            let ext = url.pathExtension
            return (suggested as NSString).pathExtension.isEmpty && !ext.isEmpty ? "\(suggested).\(ext)" : suggested
        }
        // nil: the provider has no file representation for `t` (or `t` is the file URL itself:
        // its "file" would be the URL's bytes).
        let got: Result<T, Error>?
        if UTType(t)?.conforms(to: .fileURL) == true {
            got = nil
        } else {
            got = await withCheckedContinuation { c in
                _ = p.loadFileRepresentation(forTypeIdentifier: t) { url, _ in
                    guard let url else { c.resume(returning: nil); return }
                    c.resume(returning: Result { try body(url, namedForContent(name(for: url), file: url)) })
                }
            }
        }
        switch got {
        case .some(let r): return try r.get()
        case .none:
            let urlType = p.registeredTypeIdentifiers.first { UTType($0)?.conforms(to: .fileURL) == true } ?? t
            guard let url = await loadURL(p, urlType), url.isFileURL else { throw CocoaError(.fileReadUnknown) }
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            return try body(url, namedForContent(name(for: url), file: url))
        }
    }

    nonisolated private static func copy(_ url: URL, name: String, into dir: URL) throws -> URL {
        let sub = dir.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: sub, withIntermediateDirectories: true)
        let safe = name.replacingOccurrences(of: "/", with: "-")
        let dest = sub.appendingPathComponent(safe.isEmpty ? "File" : safe)
        do { try FileManager.default.linkItem(at: url, to: dest) } catch { try FileManager.default.copyItem(at: url, to: dest) }
        return dest
    }

    nonisolated static func mime(_ url: URL) -> String? { UTType(filenameExtension: url.pathExtension)?.preferredMIMEType }

    nonisolated static func kind(forFile url: URL) -> FavoriteKind {
        guard let t = UTType(filenameExtension: url.pathExtension) else { return .file }
        if t.conforms(to: .image) { return .image }
        if t.conforms(to: .movie) { return .video }
        return .file
    }

    /// Personal installs (`LP_UNLOCKED`) are always unlocked, like the app. Otherwise StoreKit's
    /// answer here, or the app's last answer in the App Group (StoreKit can come back empty
    /// inside an extension even when the app sees the subscription).
    static func savingAllowed(group: AppGroup) async -> Bool {
        #if LP_UNLOCKED
        return true
        #else
        let subscription = Subscription(alwaysUnlocked: false)
        await subscription.refresh()
        if subscription.allowsPaidFeatures { return true }
        return group.readEntitlement()?.allows() ?? false
        #endif
    }

    func cancel() {
        ActivityLog.ui("Tapped Cancel (share sheet)")
        context?.cancelRequest(withError: NSError(domain: NSCocoaErrorDomain, code: NSUserCancelledError))
    }

    private func write(_ item: SharedItem, collection: String?, title: String?) async throws {
        let writer = self.writer
        switch item.type {
        case .text:
            guard let text = await Self.loadText(item.provider, item.typeIdentifier) else { throw CocoaError(.fileReadUnknown) }
            try writer.writeText(text, title: title, collectionId: collection)
        case .link:
            guard let url = await Self.loadURL(item.provider, item.typeIdentifier) else { throw CocoaError(.fileReadUnknown) }
            if url.isFileURL {
                try writer.writeFile(copying: url, type: .file, collectionId: collection)
            } else {
                try writer.writeLink(url, title: title, collectionId: collection)
            }
        case .image, .movie, .file:
            try await Self.copyFile(item, writer: writer, collection: collection)
        }
    }

    /// Streams the provider's file into the inbox inside the provider callback (the temporary file
    /// is only valid there). Memory stays flat even for a 500 MB video.
    nonisolated static func copyFile(_ item: SharedItem, writer: InboxWriter, collection: String?) async throws {
        let type = item.type
        try await withFile(item.provider, item.typeIdentifier) { url, name in
            try writer.writeFile(copying: url, type: type, originalFilename: name, collectionId: collection)
        }
    }
}

/// What the share card needs to send (the real one is built from the app's kit in
/// `KitShareSender.swift`, extension only; tests use a fake).
@MainActor
protocol ShareSending: AnyObject {
    /// My other devices from the kit, computers first.
    func targets() -> [SendTarget]
    /// A Bonjour browse: instances seen and their "host:port" addresses. Short for the card
    /// (`target` nil); for a `target` the last browse missed, longer, ending when it is found.
    func browse(for target: SendTarget?) async -> (instances: Set<String>, endpoints: [String])
    func send(to target: SendTarget, items: [SendItem], progress: @escaping SendProgressHandler) async throws -> SendOutcome
}
