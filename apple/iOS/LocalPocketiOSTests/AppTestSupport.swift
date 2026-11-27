import XCTest
import LocalPocketKit
import LocalPocketInbox
import LocalPocketPlatform
@testable import LocalPocketiOS

/// Shared helpers for the app-model tests: a model on a MockCore with a private App Group
/// folder, fake discovery (Wi-Fi on unless told otherwise) and fresh launch options.
@MainActor
enum AppTest {
    /// Launch options from an empty private defaults suite (nothing from the real app's defaults).
    static func launch(_ edit: (inout LaunchOptions) -> Void = { _ in }) -> LaunchOptions {
        var l = LaunchOptions(defaults: UserDefaults(suiteName: "lp-launch-\(UUID().uuidString)")!)
        l.noClipboardCheck = true
        l.simulateMac = false
        edit(&l)
        return l
    }

    static func model(_ core: any LocalPocketCore, wifi: Bool = true, launch: LaunchOptions? = nil) -> AppModel {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("lp-app-\(UUID().uuidString)")
        let coordinator = SyncCoordinator(core: CoreAdapter(core), monitor: StubMonitor(allowed: wifi),
                                          advertiser: StubAdvertiser(), browser: StubBrowser())
        return AppModel(core: core, coordinator: coordinator, group: AppGroup(root: root), launch: launch ?? Self.launch())
    }

    /// Polls `check` on the main actor until it is true or the deadline passes.
    static func eventually(_ what: String, timeout: TimeInterval = 5, file: StaticString = #filePath, line: UInt = #line,
                           _ check: () async throws -> Bool) async {
        let end = Date().addingTimeInterval(timeout)
        while Date() < end {
            if (try? await check()) == true { return }
            try? await Task.sleep(for: .milliseconds(20))
        }
        XCTFail("timed out: \(what)", file: file, line: line)
    }

    /// Lets queued main-actor tasks (event handling, reloads) run.
    static func settle(_ ms: Int = 60) async { try? await Task.sleep(for: .milliseconds(ms)) }
}

@MainActor
final class StubMonitor: NetworkPathProviding {
    let isAllowed: Bool
    init(allowed: Bool) { isAllowed = allowed }
    func start(onChange: @escaping @MainActor (Bool) -> Void) { onChange(isAllowed) }
    func stop() {}
}

@MainActor
final class StubAdvertiser: ServiceAdvertising {
    func update(_ info: DiscoveryInfo?) {}
}

@MainActor
final class StubBrowser: ServiceBrowsing {
    var onResults: (([DiscoveredService]) -> Void)?
    var onStateChange: ((BrowserState) -> Void)?
    func start(serviceType: String) {}
    func stop() {}
}
