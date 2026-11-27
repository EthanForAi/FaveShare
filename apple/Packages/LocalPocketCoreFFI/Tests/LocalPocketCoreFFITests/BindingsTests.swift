import XCTest
import LocalPocketCoreFFI

/// Smoke tests of the generated bindings: constructor, records, async calls, errors, callbacks
/// from the core's event thread and the foreign secret store. The full `LocalPocketCore`
/// behaviour is tested in the `LocalPocketRustCore` package.
final class BindingsTests: XCTestCase {
    final class MemSecrets: FfiSecretStore, @unchecked Sendable {
        private let lock = NSLock()
        private var map: [String: Data] = [:]
        private(set) var calls: [String] = []
        func get(key: String) throws -> Data? { lock.withLock { calls.append("get"); return map[key] } }
        func set(key: String, value: Data) throws { lock.withLock { calls.append("set"); map[key] = value } }
        func delete(key: String) throws { lock.withLock { calls.append("delete"); map[key] = nil } }
    }

    final class FailingSecrets: FfiSecretStore, @unchecked Sendable {
        struct Boom: Error {}
        func get(key: String) throws -> Data? { throw Boom() }
        func set(key: String, value: Data) throws { throw Boom() }
        func delete(key: String) throws { throw Boom() }
    }

    private var dirs: [URL] = []

    override func tearDown() {
        dirs.forEach { try? FileManager.default.removeItem(at: $0) }
        super.tearDown()
    }

    private func config(_ name: String = "Test Mac") -> FfiNodeConfig {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-ffi-\(UUID().uuidString)")
        dirs.append(dir)
        return FfiNodeConfig(dataDir: dir.path, deviceName: name, deviceKind: .mac, profile: .desktop,
                             listenPort: nil, networkAllowed: false, testMode: true)
    }

    /// One line of a core source file, found by its prefix, with the prefix and `suffix` removed.
    private func coreSource(_ path: String, line prefix: String, suffix: String) throws -> String {
        // #filePath: <repo>/apple/Packages/LocalPocketCoreFFI/Tests/LocalPocketCoreFFITests/BindingsTests.swift
        var repo = URL(fileURLWithPath: #filePath)
        for _ in 0..<6 { repo.deleteLastPathComponent() }
        let text = try String(contentsOf: repo.appendingPathComponent("core").appendingPathComponent(path), encoding: .utf8)
        let line = try XCTUnwrap(text.split(separator: "\n").first { $0.hasPrefix(prefix) }, "\(prefix) in core/\(path)")
        return String(line.dropFirst(prefix.count).dropLast(suffix.count))
    }

    // Case: read coreVersion() and protocolVersion() through the bindings, and the constants they
    // come from in the core's sources (`[workspace.package] version` in core/Cargo.toml,
    // `PROTOCOL_VERSION` in lp-model).
    // Expected: coreVersion() equals the workspace version string exactly ("0.1.0" today) and
    // protocolVersion() equals PROTOCOL_VERSION exactly (2 today); a core binary built from other
    // sources fails.
    func testVersions() throws {
        let version = try coreSource("Cargo.toml", line: "version = \"", suffix: "\"")
        XCTAssertFalse(version.isEmpty)
        XCTAssertEqual(coreVersion(), version)
        let proto = try coreSource("crates/lp-model/src/lib.rs", line: "pub const PROTOCOL_VERSION: u32 = ", suffix: ";")
        XCTAssertEqual(protocolVersion(), try XCTUnwrap(UInt32(proto)))
    }

    // Case: start a node named "Test Mac" with an in-memory secret store, create text "Hello", list favorites, read the event stream.
    // Expected: deviceName "Test Mac", a 32-char device id, the store received a "set" call; the list is exactly [id]
    // with delivery .onlyHere; the first event is .libraryChanged.
    func testStartCreateListAndEvents() async throws {
        let (stream, listener) = CoreEventStream.make()
        let secrets = MemSecrets()
        let node = try LocalPocketNode.start(config: config(), secrets: secrets, listener: listener)
        XCTAssertEqual(node.deviceName(), "Test Mac")
        XCTAssertEqual(node.deviceId().count, 32)
        XCTAssertTrue(secrets.calls.contains("set"), "device keys stored through the foreign store")

        let id = try await node.createText(kind: .text, title: nil, body: "Hello", collectionId: nil)
        let rows = try await node.favorites(query: FfiFavoriteQuery(text: "", collectionId: nil, unsortedOnly: false, kind: .all, offset: 0, limit: 10))
        XCTAssertEqual(rows.map(\.id), [id])
        XCTAssertEqual(rows.first?.delivery, .onlyHere)

        var it = stream.makeAsyncIterator()
        let first = await it.next()
        XCTAssertEqual(first, .libraryChanged)
        await node.shutdown()
    }

    // Case: fetch a favorite with an unknown id, create a whitespace-only text, then call counts() after shutdown.
    // Expected: FfiError.NotFound, FfiError.Invalid, and FfiError.Closed respectively.
    func testErrorsAreTyped() async throws {
        let node = try LocalPocketNode.start(config: config(), secrets: MemSecrets(), listener: CoreEventStream.make().1)
        do {
            _ = try await node.favorite(id: String(repeating: "0", count: 32))
            XCTFail("expected NotFound")
        } catch FfiError.NotFound {
        }
        do {
            _ = try await node.createText(kind: .text, title: nil, body: " ", collectionId: nil)
            XCTFail("expected Invalid")
        } catch FfiError.Invalid {
        }
        await node.shutdown()
        do {
            _ = try await node.counts()
            XCTFail("expected Closed")
        } catch FfiError.Closed {
        }
    }

    // Case: start a node with a secret store whose get/set/delete all throw.
    // Expected: start throws FfiError.Io.
    func testThrowingSecretStoreFailsStart() {
        XCTAssertThrowsError(try LocalPocketNode.start(config: config(), secrets: FailingSecrets(), listener: CoreEventStream.make().1)) { e in
            guard case FfiError.Io = e else { return XCTFail("\(e)") }
        }
    }

    // Case: 40 createText calls run concurrently on one node.
    // Expected: all 40 return, and counts().all is 40.
    func testConcurrentCalls() async throws {
        let node = try LocalPocketNode.start(config: config(), secrets: MemSecrets(), listener: CoreEventStream.make().1)
        try await withThrowingTaskGroup(of: String.self) { g in
            for i in 0..<40 { g.addTask { try await node.createText(kind: .text, title: nil, body: "n\(i)", collectionId: nil) } }
            var n = 0
            for try await _ in g { n += 1 }
            XCTAssertEqual(n, 40)
        }
        let c = try await node.counts()
        XCTAssertEqual(c.all, 40)
        await node.shutdown()
    }
}
