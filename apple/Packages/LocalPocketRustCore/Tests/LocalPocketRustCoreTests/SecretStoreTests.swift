import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// A secret store for tests: a dictionary that can fail or hand back damaged values on purpose.
final class ScriptedSecretStore: FfiSecretStore, @unchecked Sendable {
    private let lock = NSLock()
    var map: [String: Data] = [:]
    var failGet = false
    var failSet = false
    var failDelete = false
    private(set) var log: [String] = []

    var keys: [String] { lock.withLock { map.keys.sorted() } }

    func get(key: String) throws -> Data? {
        try lock.withLock {
            log.append("get \(key)")
            if failGet { throw FfiError.Io(detail: "scripted get failure") }
            return map[key]
        }
    }

    func set(key: String, value: Data) throws {
        try lock.withLock {
            log.append("set \(key)")
            if failSet { throw FfiError.Io(detail: "scripted set failure") }
            map[key] = value
        }
    }

    func delete(key: String) throws {
        try lock.withLock {
            log.append("delete \(key)")
            if failDelete { throw FfiError.Io(detail: "scripted delete failure") }
            map.removeValue(forKey: key)
        }
    }

    func corruptAll(_ f: (Data) -> Data) { lock.withLock { for k in map.keys { map[k] = f(map[k]!) } } }
}

/// `InMemorySecretStore`, `KeychainSecretStore` construction (never touching the login Keychain)
/// and how `RustCore` behaves with missing, damaged, failing and reused secret stores.
final class SecretStoreTests: RustCoreTestCase {
    // MARK: InMemorySecretStore

    func testInMemoryMissingKeyIsNil() throws {
        // Case: get of a key that was never set.
        // Expected: nil, no throw.
        XCTAssertNil(try InMemorySecretStore().get(key: "lp.device"))
    }

    func testInMemoryRoundTripOverwriteAndDelete() throws {
        // Case: set [1,2,3], overwrite with [4], delete, delete again.
        // Expected: [1,2,3], then [4], then nil; deleting a missing key does not throw.
        let s = InMemorySecretStore()
        try s.set(key: "k", value: Data([1, 2, 3]))
        XCTAssertEqual(try s.get(key: "k"), Data([1, 2, 3]))
        try s.set(key: "k", value: Data([4]))
        XCTAssertEqual(try s.get(key: "k"), Data([4]))
        try s.delete(key: "k")
        XCTAssertNil(try s.get(key: "k"))
        XCTAssertNoThrow(try s.delete(key: "k"))
    }

    func testInMemoryEmptyValueIsKeptDistinctFromMissing() throws {
        // Case: set an empty Data value.
        // Expected: get returns empty Data (not nil).
        let s = InMemorySecretStore()
        try s.set(key: "k", value: Data())
        XCTAssertEqual(try s.get(key: "k"), Data())
    }

    func testInMemoryKeysAreIndependentAndCaseSensitive() throws {
        // Case: keys "a", "A", "" and a unicode key with different values; delete "a".
        // Expected: each key keeps its own value; only "a" is gone.
        let s = InMemorySecretStore()
        try s.set(key: "a", value: Data([1]))
        try s.set(key: "A", value: Data([2]))
        try s.set(key: "", value: Data([3]))
        try s.set(key: "钥匙🔑", value: Data([4]))
        try s.delete(key: "a")
        XCTAssertNil(try s.get(key: "a"))
        XCTAssertEqual(try s.get(key: "A"), Data([2]))
        XCTAssertEqual(try s.get(key: ""), Data([3]))
        XCTAssertEqual(try s.get(key: "钥匙🔑"), Data([4]))
    }

    func testInMemoryLargeValue() throws {
        // Case: a 1 MiB value.
        // Expected: returned byte for byte.
        let s = InMemorySecretStore()
        let v = Data((0..<1_048_576).map { UInt8($0 % 256) })
        try s.set(key: "big", value: v)
        XCTAssertEqual(try s.get(key: "big"), v)
    }

    func testInMemoryIsSafeUnderConcurrentUse() throws {
        // Case: 16 threads each set and read back 200 keys of their own.
        // Expected: every key holds exactly its thread's value afterwards (3200 keys checked).
        let s = InMemorySecretStore()
        DispatchQueue.concurrentPerform(iterations: 16) { t in
            for i in 0..<200 { try? s.set(key: "\(t)-\(i)", value: Data([UInt8(t), UInt8(i)])) }
        }
        for t in 0..<16 { for i in 0..<200 { XCTAssertEqual(try s.get(key: "\(t)-\(i)"), Data([UInt8(t), UInt8(i)])) } }
    }

    func testTwoInMemoryStoresAreSeparate() throws {
        // Case: set in one store, read in another.
        // Expected: nil in the other.
        let a = InMemorySecretStore(), b = InMemorySecretStore()
        try a.set(key: "k", value: Data([1]))
        XCTAssertNil(try b.get(key: "k"))
    }

    // MARK: KeychainSecretStore (construction only; no Keychain access)

    func testKeychainStoreDefaults() {
        // Case: default init and init with a service and access group.
        // Expected: service "com.localpocket.core", no access group; or exactly the given values.
        let d = KeychainSecretStore()
        XCTAssertEqual(KeychainSecretStore.defaultService, "com.localpocket.core")
        XCTAssertEqual(d.service, "com.localpocket.core")
        XCTAssertNil(d.accessGroup)
        let c = KeychainSecretStore(service: "svc.tests", accessGroup: "TEAM.group")
        XCTAssertEqual(c.service, "svc.tests")
        XCTAssertEqual(c.accessGroup, "TEAM.group")
    }

    // MARK: RustCore with secret stores

    private func start(_ dir: URL, _ store: any FfiSecretStore, name: String = "Mac") throws -> RustCore {
        let c = try RustCore.make(dataDirectory: dir, deviceName: name, kind: .mac, secrets: store,
                                  options: .init(networkAllowed: false, thumbnails: false, testMode: true))
        cores.append(c)
        return c
    }

    private func stop(_ c: RustCore) async {
        await c.shutdown()
        cores.removeAll { $0 === c }
    }

    func testFirstStartWritesSecretsUnderValidKeys() async throws {
        // Case: a fresh data folder with an empty store.
        // Expected: start writes at least one secret; every key is non-empty printable ASCII.
        let store = ScriptedSecretStore()
        let c = try start(tempDir("sec"), store)
        XCTAssertFalse(store.keys.isEmpty)
        for k in store.keys {
            XCTAssertFalse(k.isEmpty)
            XCTAssertTrue(k.allSatisfy { $0.isASCII && !$0.isWhitespace }, k)
        }
        _ = c
    }

    func testRestartWithTheSameStoreKeepsIdentityNameAndData() async throws {
        // Case: start, create a note, shut down, start again with the same folder and store but a different name.
        // Expected: same deviceId, the stored name "Studio Mac" wins over "Other Name", the note is still there.
        let dir = tempDir("sec"), store = ScriptedSecretStore()
        let a = try start(dir, store, name: "Studio Mac")
        let id = a.deviceId
        let note = try await a.createText(title: "Keep", body: "me", kind: .text, collectionId: nil)
        await stop(a)
        let b = try start(dir, store, name: "Other Name")
        XCTAssertEqual(b.deviceId, id)
        XCTAssertEqual(b.deviceName, "Studio Mac")
        let body = try await b.favorite(id: note).body
        XCTAssertEqual(body, "me")
    }

    func testRestartAfterGroupKeepsThePassword() async throws {
        // Case: create a group, shut down, restart with the same store.
        // Expected: still in the group and revealPassword returns the typed password.
        let dir = tempDir("sec"), store = ScriptedSecretStore()
        let a = try start(dir, store)
        try await a.createGroup(password: "correct horse battery")
        await stop(a)
        let b = try start(dir, store)
        let g = try await b.groupState()
        XCTAssertTrue(g.hasGroup)
        let pw = try await b.revealPassword()
        XCTAssertEqual(pw, "correct horse battery")
    }

    func testStartFailsWhenTheStoreCannotBeRead() throws {
        // Case: every get throws Io("scripted get failure").
        // Expected: RustCore.make throws CoreError.other whose text names that failure; nothing is started.
        let store = ScriptedSecretStore()
        store.failGet = true
        XCTAssertThrowsError(try start(tempDir("sec"), store)) { e in
            guard case .other(let m)? = e as? CoreError else { return XCTFail("\(e)") }
            XCTAssertTrue(m.contains("scripted get failure"), m)
        }
    }

    func testStartFailsWhenTheStoreCannotBeWritten() throws {
        // Case: a fresh folder (secrets must be created) and every set throws.
        // Expected: RustCore.make throws CoreError.other naming the set failure.
        let store = ScriptedSecretStore()
        store.failSet = true
        XCTAssertThrowsError(try start(tempDir("sec"), store)) { e in
            guard case .other(let m)? = e as? CoreError else { return XCTFail("\(e)") }
            XCTAssertTrue(m.contains("scripted set failure"), m)
        }
    }

    func testRestartWithDamagedSecretsFailsInsteadOfMakingANewIdentity() async throws {
        // Case: start, shut down, every stored secret truncated to 3 bytes, start again.
        // Expected: start throws CoreError.corrupt (it must not silently replace the device key).
        let dir = tempDir("sec"), store = ScriptedSecretStore()
        let a = try start(dir, store)
        await stop(a)
        let before = store.map
        store.corruptAll { $0.prefix(3) }
        XCTAssertThrowsError(try start(dir, store)) { e in
            XCTAssertEqual(e as? CoreError, .corrupt)
        }
        XCTAssertEqual(store.keys, before.keys.sorted(), "no secret was added or removed")
        XCTAssertTrue(store.map.values.allSatisfy { $0.count <= 3 }, "the damaged secrets were not overwritten")
    }

    func testRestartWithAnEmptyStoreOverExistingData() async throws {
        // Case: start (secrets written), shut down, start the same folder with a new empty store
        // (Keychain wiped while the library survived).
        // Expected: same device id (it lives in the database), the library is kept, and new keys
        // are written to the empty store (lp-crypto `DeviceIdentity::load_or_create`).
        let dir = tempDir("sec")
        let a = try start(dir, ScriptedSecretStore())
        let oldId = a.deviceId
        let note = try await a.createText(title: nil, body: "survives", kind: .text, collectionId: nil)
        await stop(a)
        let fresh = ScriptedSecretStore()
        let b = try start(dir, fresh)
        XCTAssertEqual(b.deviceId, oldId)
        let body = try await b.favorite(id: note).body
        XCTAssertEqual(body, "survives")
        XCTAssertFalse(fresh.keys.isEmpty)
    }

    func testTwoCoresWithSeparateStoresHaveDifferentIdentities() throws {
        // Case: two folders, two stores.
        // Expected: two different 32-character device ids.
        let a = try start(tempDir("s1"), ScriptedSecretStore())
        let b = try start(tempDir("s2"), ScriptedSecretStore())
        XCTAssertEqual(a.deviceId.count, 32)
        XCTAssertEqual(b.deviceId.count, 32)
        XCTAssertNotEqual(a.deviceId, b.deviceId)
    }
}
