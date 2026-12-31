import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// Collects every event of one core so tests can wait for a specific one.
final class EventRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var events: [CoreEvent] = []
    private var task: Task<Void, Never>?

    init(_ core: RustCore) {
        let stream = core.events()
        task = Task { [weak self] in
            for await e in stream { self?.lock.withLock { self?.events.append(e) } }
        }
    }

    deinit { task?.cancel() }

    var all: [CoreEvent] { lock.withLock { events } }

    /// Waits until an event matching `match` was seen; fails the test after `timeout`. `after`: leave out the first that
    /// many events (`all.count` before the action), for a match that an earlier event could also give.
    @discardableResult
    func wait(_ what: String, timeout: TimeInterval = 5, after: Int = 0, file: StaticString = #filePath, line: UInt = #line,
              _ match: @escaping (CoreEvent) -> Bool) async -> CoreEvent? {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if let e = lock.withLock({ events.dropFirst(after).first(where: match) }) { return e }
            try? await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("timed out after \(timeout) s waiting for \(what)", file: file, line: line)
        return nil
    }
}

/// Polls `condition` until it holds; fails the test after `timeout`.
func eventually(_ what: String, timeout: TimeInterval = 5, file: StaticString = #filePath, line: UInt = #line,
                _ condition: () async throws -> Bool) async {
    let deadline = Date().addingTimeInterval(timeout)
    while Date() < deadline {
        if (try? await condition()) == true { return }
        try? await Task.sleep(for: .milliseconds(25))
    }
    XCTFail("timed out after \(timeout) s waiting for \(what)", file: file, line: line)
}

class RustCoreTestCase: XCTestCase {
    var dirs: [URL] = []
    var cores: [RustCore] = []

    func tempDir(_ name: String = "dir") -> URL {
        let d = FileManager.default.temporaryDirectory.appendingPathComponent("lp-rustcore-\(name)-\(UUID().uuidString)", isDirectory: true)
        try? FileManager.default.createDirectory(at: d, withIntermediateDirectories: true)
        dirs.append(d)
        return d
    }

    /// A core in a fresh temp dir with in-memory secrets (the Keychain may prompt under `swift test`).
    func makeCore(_ name: String, kind: DeviceKind = .mac, thumbnails: Bool = false, modelName: String? = nil) throws -> RustCore {
        let core = try RustCore.make(dataDirectory: tempDir(name.replacingOccurrences(of: "/", with: "-")), deviceName: name, kind: kind, secrets: InMemorySecretStore(),
                                     options: .init(networkAllowed: true, thumbnails: thumbnails, testMode: true, modelName: modelName))
        cores.append(core)
        return core
    }

    /// What `core` advertises. Its listener opens in the background, so right after a start there is nothing yet.
    func advertised(_ core: RustCore) async throws -> DiscoveryInfo {
        await eventually("\(core.deviceName) advertises", timeout: 15) { await core.discoveryInfo() != nil }
        return try unwrap(await core.discoveryInfo(), "\(core.deviceName) advertises")
    }

    override func tearDown() async throws {
        for c in cores { await c.shutdown() }
        cores = []
        dirs.forEach { try? FileManager.default.removeItem(at: $0) }
        dirs = []
        try await super.tearDown()
    }
}

struct Unwrapped: Error, CustomStringConvertible { let description: String }

/// `XCTUnwrap` without an autoclosure, so the value can come from an `await`.
func unwrap<T>(_ value: T?, _ message: String = "", file: StaticString = #filePath, line: UInt = #line) throws -> T {
    guard let value else {
        XCTFail("unexpected nil \(message)", file: file, line: line)
        throw Unwrapped(description: "nil \(message)")
    }
    return value
}

/// The CoreError `body` throws (nil when it succeeds), so it can be checked inside `XCTExpectFailure`.
func caught(_ body: () async throws -> Void) async -> CoreError? {
    do { try await body(); return nil } catch let e as CoreError { return e } catch { return .other("not a CoreError: \(error)") }
}
