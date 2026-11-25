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

    func testVersions() {
        XCTAssertFalse(coreVersion().isEmpty)
        XCTAssertGreaterThan(protocolVersion(), 0)
    }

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

    func testThrowingSecretStoreFailsStart() {
        XCTAssertThrowsError(try LocalPocketNode.start(config: config(), secrets: FailingSecrets(), listener: CoreEventStream.make().1)) { e in
            guard case FfiError.Io = e else { return XCTFail("\(e)") }
        }
    }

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
