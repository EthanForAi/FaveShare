import XCTest
import AppKit
import LocalPocketKit
@testable import LocalPocketMac

/// Polls `condition` on the main actor until it holds; fails the test after `timeout` seconds.
@MainActor
@discardableResult
func waitUntil(_ what: String, timeout: TimeInterval = 5, file: StaticString = #filePath, line: UInt = #line,
               _ condition: () async throws -> Bool) async -> Bool {
    let deadline = Date().addingTimeInterval(timeout)
    while Date() < deadline {
        if (try? await condition()) == true { return true }
        try? await Task.sleep(for: .milliseconds(20))
    }
    XCTFail("timed out after \(timeout) s waiting for \(what)", file: file, line: line)
    return false
}

/// Lets queued main-actor tasks (event routing, debounced reloads) run for `ms` milliseconds.
@MainActor
func settle(_ ms: Int = 150) async {
    try? await Task.sleep(for: .milliseconds(ms))
}

/// A private pasteboard: never the general one, never a privacy prompt.
func privatePasteboard() -> NSPasteboard {
    NSPasteboard(name: NSPasteboard.Name("lp-mac-test-\(UUID().uuidString)"))
}

/// A member line for hand-built group states.
func member(_ name: String, _ kind: DeviceKind = .iphone, this: Bool = false, online: Bool = true,
            person: String? = nil, personName: String? = nil, code: MemberStatusCode? = nil) -> DeviceInfo {
    DeviceInfo(id: "id-\(name)", name: name, kind: kind, isThisDevice: this, online: online, status: "", favoriteCount: nil,
               statusCode: code, personId: person, personName: personName)
}

/// A History clip built by hand (received clips, previews).
func clip(id: String = "c1", kind: FavoriteKind = .image, text: String = "Photo.png", app: String? = nil, at: Date = Date(),
          bytes: Int64? = nil, storedAs: String = "Temporary copy · 1 MB", pinned: Bool = false, missing: Bool = false,
          favorited: Bool = false, nameOnly: Bool = false, from: String? = nil, received: ReceivedFile? = nil) -> HistoryClip {
    HistoryClip(id: id, kind: kind, text: text, sourceApp: app, copiedAt: at, byteSize: bytes, storedAs: storedAs, pinned: pinned,
                sourceMissing: missing, favorited: favorited, nameOnly: nameOnly, fromDevice: from, receivedFile: received)
}

/// A 2×2 (or `w`×`h`) PNG.
func pngData(_ w: Int = 2, _ h: Int = 2) -> Data {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: w, pixelsHigh: h, bitsPerSample: 8, samplesPerPixel: 4,
                               hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
    return rep.representation(using: .png, properties: [:])!
}

/// The user-facing text of a core error, as the app shows it.
func text(_ e: CoreError) -> String { e.errorDescription ?? "" }

/// An AppEnvironment on a MockCore with a private pasteboard, started (events routed).
@MainActor
func startedEnv(_ core: MockCore, subscription: Subscription? = nil) -> AppEnvironment {
    let env = AppEnvironment(core: core, subscription: subscription, pasteboard: privatePasteboard())
    env.start()
    return env
}
