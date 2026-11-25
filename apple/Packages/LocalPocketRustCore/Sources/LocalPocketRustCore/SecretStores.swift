import Foundation
import Security
import LocalPocketCoreFFI

/// The core's secrets (device keys, group secret, password key, typed password) in the Keychain
/// (architecture §8.1): generic passwords under service `com.localpocket.core`, accessible after
/// first unlock, this device only, never synchronized to iCloud.
///
/// On macOS the data-protection keychain is used when the app is signed with a keychain access
/// group; unsigned/dev builds fall back to the login keychain (which may prompt after the binary
/// changes). Called by the core from a background thread.
public final class KeychainSecretStore: FfiSecretStore, @unchecked Sendable {
    public static let defaultService = "com.localpocket.core"

    public let service: String
    public let accessGroup: String?
    private let lock = NSLock()
    #if os(macOS)
    /// macOS: the data-protection keychain only when the build is signed with a keychain access
    /// group. Probing it from an ad-hoc build is unreliable: a read can answer "not found" instead
    /// of "missing entitlement", which made the core create a new device key over the real one.
    private var useDataProtection: Bool
    #endif

    public init(service: String = KeychainSecretStore.defaultService, accessGroup: String? = nil) {
        self.service = service
        self.accessGroup = accessGroup
        #if os(macOS)
        self.useDataProtection = accessGroup != nil
        #endif
    }

    private func query(_ key: String) -> [String: Any] {
        var q: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: key,
            kSecAttrSynchronizable as String: kCFBooleanFalse as Any,
        ]
        if let accessGroup { q[kSecAttrAccessGroup as String] = accessGroup }
        #if os(macOS)
        if lock.withLock({ useDataProtection }) { q[kSecUseDataProtectionKeychain as String] = true }
        #endif
        return q
    }

    /// Runs `op`; on macOS retries once with the login keychain when the data-protection
    /// keychain is not available to this (unsigned) build.
    private func run(_ op: () -> OSStatus) -> OSStatus {
        let status = op()
        #if os(macOS)
        if status == errSecMissingEntitlement, lock.withLock({ useDataProtection }) {
            lock.withLock { useDataProtection = false }
            return op()
        }
        #endif
        return status
    }

    private static func fail(_ what: String, _ status: OSStatus) -> FfiError {
        let msg = (SecCopyErrorMessageString(status, nil) as String?) ?? "OSStatus \(status)"
        return FfiError.Io(detail: "keychain \(what): \(msg)")
    }

    public func get(key: String) throws -> Data? {
        var out: AnyObject?
        let status = run {
            var q = query(key)
            q[kSecReturnData as String] = true
            q[kSecMatchLimit as String] = kSecMatchLimitOne
            return SecItemCopyMatching(q as CFDictionary, &out)
        }
        switch status {
        case errSecSuccess: return out as? Data
        case errSecItemNotFound: return nil
        default: throw Self.fail("read", status)
        }
    }

    public func set(key: String, value: Data) throws {
        let attrs: [String: Any] = [
            kSecValueData as String: value,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        var status = run { SecItemUpdate(query(key) as CFDictionary, attrs as CFDictionary) }
        if status == errSecItemNotFound {
            status = run { SecItemAdd(query(key).merging(attrs) { $1 } as CFDictionary, nil) }
        }
        guard status == errSecSuccess else { throw Self.fail("write", status) }
    }

    public func delete(key: String) throws {
        let status = run { SecItemDelete(query(key) as CFDictionary) }
        guard status == errSecSuccess || status == errSecItemNotFound else { throw Self.fail("delete", status) }
    }
}

/// Secrets kept in memory only (tests, previews, demos). Everything is lost when released.
public final class InMemorySecretStore: FfiSecretStore, @unchecked Sendable {
    private let lock = NSLock()
    private var map: [String: Data] = [:]

    public init() {}

    public func get(key: String) throws -> Data? { lock.withLock { map[key] } }
    public func set(key: String, value: Data) throws { lock.withLock { map[key] = value } }
    public func delete(key: String) throws { _ = lock.withLock { map.removeValue(forKey: key) } }
}
