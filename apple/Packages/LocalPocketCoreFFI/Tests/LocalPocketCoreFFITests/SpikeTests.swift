import Foundation
import XCTest
@testable import LocalPocketCoreFFI

/// In-memory stand-in for the Keychain adapter. Records which thread called it.
final class MemorySecretStore: SecretStore, @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String: Data] = [:]
    var failNextGetWith: Error?
    private(set) var calls: [String] = []

    func get(key: String) throws -> Data? {
        try lock.withLock {
            calls.append("get \(key)")
            if let e = failNextGetWith { failNextGetWith = nil; throw e }
            return values[key]
        }
    }

    func set(key: String, value: Data) throws {
        lock.withLock { calls.append("set \(key)"); values[key] = value }
    }

    func delete(key: String) throws {
        lock.withLock { calls.append("delete \(key)"); values[key] = nil }
    }
}

struct NotAnFfiError: Error {}

final class SpikeTests: XCTestCase {
    var dir: URL!
    var secrets: MemorySecretStore!
    var core: CoreHandle!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("lp-ffi-\(UUID().uuidString)")
        secrets = MemorySecretStore()
        core = try CoreHandle(dataDir: dir.path, secrets: secrets)
    }

    override func tearDownWithError() throws {
        core = nil
        try? FileManager.default.removeItem(at: dir)
    }

    func testFreeFunctions() {
        XCTAssertEqual(coreVersion(), "0.1.0")
        XCTAssertEqual(protocolVersion(), 1)
    }

    func testConstructorCreatesDataDir() throws {
        var isDir: ObjCBool = false
        XCTAssertTrue(FileManager.default.fileExists(atPath: dir.path, isDirectory: &isDir))
        XCTAssertTrue(isDir.boolValue)
        XCTAssertEqual(core.dataDir(), dir.path)
    }

    func testSyncMethodReturnsRecords() throws {
        let items = core.listItems()
        XCTAssertEqual(items.map(\.title), ["Created in Rust", "Through UniFFI", "Into SwiftUI"])
        XCTAssertEqual(items[0].id.count, 32)
        XCTAssertGreaterThan(items[0].createdAtMs, 1_700_000_000_000)

        let added = try core.addItem(title: "From Swift 你好")
        XCTAssertEqual(try core.getItem(id: added.id), added)
        XCTAssertEqual(core.listItems().count, 4)
    }

    func testErrorsMapToFfiError() throws {
        XCTAssertThrowsError(try core.getItem(id: "missing")) { error in
            guard case FfiError.NotFound(let what) = error else { return XCTFail("\(error)") }
            XCTAssertTrue(what.contains("missing"))
        }
        XCTAssertThrowsError(try core.addItem(title: "   ")) { error in
            guard case FfiError.Invalid = error else { return XCTFail("\(error)") }
        }
        XCTAssertThrowsError(try CoreHandle(dataDir: "", secrets: secrets)) { error in
            guard case FfiError.Invalid = error else { return XCTFail("\(error)") }
        }
        // Errors carry a readable description for logs.
        XCTAssertTrue("\(FfiError.Timeout)".contains("Timeout"))
    }

    func testAsyncMethod() async throws {
        let start = Date()
        let echoed = try await core.echoAfter(text: "ping", delayMs: 50)
        XCTAssertEqual(echoed, "ping")
        XCTAssertGreaterThanOrEqual(Date().timeIntervalSince(start), 0.045)

        do {
            _ = try await core.echoAfter(text: "x", delayMs: 70_000)
            XCTFail("expected Invalid")
        } catch FfiError.Invalid {}
    }

    func testManyConcurrentAsyncCalls() async throws {
        let core = self.core!
        let results = try await withThrowingTaskGroup(of: String.self) { group in
            for i in 0..<50 {
                group.addTask { try await core.echoAfter(text: "\(i)", delayMs: UInt64(i % 7)) }
            }
            var out: [String] = []
            for try await r in group { out.append(r) }
            return out
        }
        XCTAssertEqual(Set(results), Set((0..<50).map(String.init)))
    }

    func testAsyncCancellationDoesNotCrash() async throws {
        let core = self.core!
        let task = Task { try await core.echoAfter(text: "slow", delayMs: 2_000) }
        try await Task.sleep(nanoseconds: 20_000_000)
        task.cancel()
        // UniFFI futures are not cancelled by Swift task cancellation; the call completes or
        // throws, but must not crash. Do not wait the full 2 s.
        _ = core.listItems()
    }

    func testRustTcpStackRunsInProcess() async throws {
        let rttEmpty = try await core.netLoopbackCheck(frameBytes: 0)
        let rttBig = try await core.netLoopbackCheck(frameBytes: 2 * 1024 * 1024)
        XCTAssertGreaterThan(rttBig, 0)
        _ = rttEmpty
        do {
            _ = try await core.netLoopbackCheck(frameBytes: 3 * 1024 * 1024)
            XCTFail("expected Invalid")
        } catch FfiError.Invalid {}
    }

    func testCallbackFromRustBackgroundThread() async throws {
        let (stream, listener) = CoreEventStream.make()
        let threads = ThreadRecorder()
        let recording = RecordingListener(inner: listener, threads: threads)
        core.setEventListener(listener: recording)
        core.startTicker(count: 3, intervalMs: 5)

        var it = stream.makeAsyncIterator()
        var events: [FfiEvent] = []
        while let e = await it.next() {
            events.append(e)
            if case .transferFinished = e { break }
        }
        XCTAssertEqual(events.count, 4)
        XCTAssertEqual(events[0], .transferProgress(hash: String(repeating: "5a", count: 32), done: 1, total: 3, incoming: true))
        XCTAssertEqual(events[3], .transferFinished(hash: String(repeating: "5a", count: 32), ok: true, incoming: true))
        XCTAssertFalse(threads.sawMainThread)
        XCTAssertEqual(threads.names, ["lp-spike-ticker"])

        // Synchronous calls emit on the calling thread.
        _ = try core.addItem(title: "x")
        let next = await it.next()
        XCTAssertEqual(next, .libraryChanged)

        // Removing the listener stops delivery.
        core.setEventListener(listener: nil)
        listener.finish()
    }

    func testForeignSecretStoreCalledFromRust() throws {
        let k1 = try core.deviceKey()
        XCTAssertEqual(k1.count, 32)
        XCTAssertEqual(try core.deviceKey(), k1)
        try core.forgetDeviceKey()
        let k2 = try core.deviceKey()
        XCTAssertNotEqual(k1, k2)
        XCTAssertEqual(secrets.calls, [
            "get device-key", "set device-key", "get device-key", "delete device-key",
            "get device-key", "set device-key",
        ])
    }

    func testSecretStoreErrorsPropagate() throws {
        // A typed FfiError thrown in Swift arrives in Rust as that case and comes back unchanged.
        secrets.failNextGetWith = FfiError.Io(detail: "keychain locked")
        XCTAssertThrowsError(try core.deviceKey()) { error in
            XCTAssertEqual(error as? FfiError, .Io(detail: "keychain locked"))
        }
        // Any other Swift error becomes FfiError.Internal.
        secrets.failNextGetWith = NotAnFfiError()
        XCTAssertThrowsError(try core.deviceKey()) { error in
            guard case FfiError.Internal = error else { return XCTFail("\(error)") }
        }
    }

    func testObjectIsUsableFromManyThreads() {
        let core = self.core!
        DispatchQueue.concurrentPerform(iterations: 64) { i in
            _ = try? core.addItem(title: "t\(i)")
            _ = core.listItems()
        }
        XCTAssertEqual(core.listItems().count, 3 + 64)
    }
}

final class ThreadRecorder: @unchecked Sendable {
    private let lock = NSLock()
    private var _names: Set<String> = []
    private var _main = false
    func record() {
        var buf = [CChar](repeating: 0, count: 64)
        pthread_getname_np(pthread_self(), &buf, buf.count)
        let name = String(cString: buf)
        let main = Thread.isMainThread
        lock.withLock { _names.insert(name); if main { _main = true } }
    }
    var names: [String] { lock.withLock { Array(_names) } }
    var sawMainThread: Bool { lock.withLock { _main } }
}

final class RecordingListener: EventListener, @unchecked Sendable {
    let inner: EventListener
    let threads: ThreadRecorder
    init(inner: EventListener, threads: ThreadRecorder) { self.inner = inner; self.threads = threads }
    func onEvent(event: FfiEvent) {
        if case .transferProgress = event { threads.record() }
        if case .transferFinished = event { threads.record() }
        inner.onEvent(event: event)
    }
}
