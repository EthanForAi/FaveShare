import Foundation
import LocalPocketKit

/// The slice of `LocalPocketCore` the sync coordinator drives. Narrow so tests can spy on it.
public protocol SyncControllable: AnyObject, Sendable {
    func events() -> AsyncStream<CoreEvent>
    func setNetworkAllowed(_ allowed: Bool) async
    func discoveryInfo() async -> DiscoveryInfo?
    func peersChanged(_ endpoints: [PeerEndpoint]) async
    func setForeground(_ foreground: Bool) async
    func syncNow() async
}

/// The slice of `LocalPocketCore` the inbox ingestor needs.
public protocol InboxImporting: AnyObject, Sendable {
    func createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?) async throws -> String
    func importFile(at url: URL, title: String?, collectionId: String?) async throws -> SaveResult
}

/// Forwards the narrow platform protocols to any `LocalPocketCore` (MockCore today, RustCore later).
public final class CoreAdapter: SyncControllable, InboxImporting, @unchecked Sendable {
    public let core: any LocalPocketCore
    public init(_ core: any LocalPocketCore) { self.core = core }

    public func events() -> AsyncStream<CoreEvent> { core.events() }
    public func setNetworkAllowed(_ allowed: Bool) async { await core.setNetworkAllowed(allowed) }
    public func discoveryInfo() async -> DiscoveryInfo? { await core.discoveryInfo() }
    public func peersChanged(_ endpoints: [PeerEndpoint]) async { await core.peersChanged(endpoints) }
    public func setForeground(_ foreground: Bool) async { await core.setForeground(foreground) }
    public func syncNow() async { await core.syncNow() }

    public func createText(title: String?, body: String, kind: FavoriteKind, collectionId: String?) async throws -> String {
        try await core.createText(title: title, body: body, kind: kind, collectionId: collectionId)
    }
    public func importFile(at url: URL, title: String?, collectionId: String?) async throws -> SaveResult {
        try await core.importFile(at: url, title: title, collectionId: collectionId)
    }
}
