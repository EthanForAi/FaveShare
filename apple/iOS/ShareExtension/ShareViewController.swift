import UIKit
import SwiftUI
import UniformTypeIdentifiers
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
        let model = ShareModel(context: extensionContext)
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
    enum Phase: Equatable { case loading, ready, saving, done, failed(String) }

    var items: [SharedItem] = []
    var collections: [CollectionsSnapshot.Entry] = []
    var selectedCollection: String?
    var phase: Phase = .loading
    var pageTitle: String?

    private weak var context: NSExtensionContext?
    private let writer = InboxWriter(group: .shared())

    init(context: NSExtensionContext?) {
        self.context = context
        collections = CollectionsSnapshot.load(from: .shared()).collections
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
        phase = found.isEmpty ? .failed(String(localized: "FaveShare can't save this kind of item.")) : .ready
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
        if let t = registered(conformingTo: .plainText) { return await textItem(p, t) }
        // A file URL conforms to public.data too; an item that offers only the URL is handled below.
        if let t = registered(conformingTo: .content) ?? (fileURLType == nil ? registered(conformingTo: .data) : nil) {
            return SharedItem(type: .file, provider: p, typeIdentifier: t, title: name ?? String(localized: "File"),
                              detail: UTType(t)?.localizedDescription ?? String(localized: "File"))
        }
        if let t = fileURLType {
            // Only a file URL: `write` copies from the URL under its security scope.
            let url = await loadURL(p, t)
            return SharedItem(type: .link, provider: p, typeIdentifier: t, title: url?.lastPathComponent ?? String(localized: "File"),
                              detail: String(localized: "File"))
        }
        return nil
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
                else if let d = item as? Data { c.resume(returning: URL(dataRepresentation: d, relativeTo: nil)) }
                else if let s = item as? String { c.resume(returning: URL(string: s)) }
                else { c.resume(returning: nil) }
            }
        }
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
        let p = item.provider, type = item.type, t = item.typeIdentifier, suggested = p.suggestedName
        try await withCheckedThrowingContinuation { (c: CheckedContinuation<Void, Error>) in
            _ = p.loadFileRepresentation(forTypeIdentifier: t) { url, error in
                guard let url else { c.resume(throwing: error ?? CocoaError(.fileReadUnknown)); return }
                var name = url.lastPathComponent
                if let suggested, !suggested.isEmpty {
                    let ext = url.pathExtension
                    name = (suggested as NSString).pathExtension.isEmpty && !ext.isEmpty ? "\(suggested).\(ext)" : suggested
                }
                do {
                    try writer.writeFile(copying: url, type: type, originalFilename: name, collectionId: collection)
                    c.resume()
                } catch { c.resume(throwing: error) }
            }
        }
    }
}
