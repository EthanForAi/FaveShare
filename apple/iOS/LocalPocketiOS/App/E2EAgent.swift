#if LP_DEMO
import Foundation
import CryptoKit
import LocalPocketKit
import LocalPocketPlatform

/// Debug-only remote control for the cross-device end-to-end test (`-LPE2EDir <host folder>`).
///
/// The Mac app's self-test (`-LPSelfTestRole e2e`) writes `cmd-<n>.json` files into a folder on the
/// host (the simulator shares the Mac's file system); this agent runs each command on the app's own
/// model and core (the same calls the buttons make) and answers with `res-<n>.json`. Commands:
/// `state`, `find`, `detail`, `createText`, `importFile`, `download`, `file`, `delete`, `restore`,
/// `trash`, `network` (the coordinator's Wi-Fi override), `updateBody`, `resolve`, `recordClip`,
/// `history`, `ui`.
@MainActor
final class E2EAgent {
    private let dir: URL
    private unowned let model: AppModel
    private var task: Task<Void, Never>?
    private var done: Set<Int> = []
    /// favoriteId → when `itemArrived` was seen (ms since 1970), for latency measurements.
    private var arrivedAt: [String: Int64] = [:]
    private var eventsTask: Task<Void, Never>?

    static func startIfRequested(model: AppModel) -> E2EAgent? {
        guard let path = UserDefaults.standard.string(forKey: "LPE2EDir"), !path.isEmpty else { return nil }
        let agent = E2EAgent(dir: URL(fileURLWithPath: path, isDirectory: true), model: model)
        agent.start()
        return agent
    }

    private init(dir: URL, model: AppModel) {
        self.dir = dir
        self.model = model
    }

    private var core: any LocalPocketCore { model.core }

    private func start() {
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        write("phone-ready.json", ["t": Self.now(), "device": core.deviceName])
        let stream = core.events()
        eventsTask = Task { [weak self] in
            for await e in stream {
                if case .itemArrived(let id, _, _) = e { self?.arrivedAt[id] = Self.now() }
            }
        }
        task = Task { [weak self] in
            while !Task.isCancelled {
                await self?.poll()
                try? await Task.sleep(for: .milliseconds(120))
            }
        }
    }

    private func poll() async {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? []
        let cmds = names.filter { $0.hasPrefix("cmd-") && $0.hasSuffix(".json") }.sorted()
        for name in cmds {
            guard let data = try? Data(contentsOf: dir.appendingPathComponent(name)),
                  let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let id = obj["id"] as? Int, !done.contains(id) else { continue }
            done.insert(id)
            let op = obj["op"] as? String ?? ""
            let args = obj["args"] as? [String: Any] ?? [:]
            var res: [String: Any] = ["id": id]
            do {
                res["data"] = try await run(op, args)
                res["ok"] = true
            } catch {
                res["ok"] = false
                res["error"] = (error as? LocalizedError)?.errorDescription ?? "\(error)"
            }
            res["t"] = Self.now()
            write("res-\(id).json", res)
        }
    }

    private func write(_ name: String, _ obj: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]) else { return }
        let tmp = dir.appendingPathComponent(".\(name).tmp")
        try? data.write(to: tmp)
        _ = try? FileManager.default.replaceItemAt(dir.appendingPathComponent(name), withItemAt: tmp)
        if !FileManager.default.fileExists(atPath: dir.appendingPathComponent(name).path) {
            try? FileManager.default.moveItem(at: tmp, to: dir.appendingPathComponent(name))
        }
    }

    static func now() -> Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    private struct AgentError: LocalizedError {
        var errorDescription: String?
        init(_ s: String) { errorDescription = s }
    }

    private func str(_ a: [String: Any], _ k: String) throws -> String {
        guard let v = a[k] as? String else { throw AgentError("missing \(k)") }
        return v
    }

    // MARK: Commands

    private func run(_ op: String, _ a: [String: Any]) async throws -> Any {
        switch op {
        case "state":
            await model.reloadAll()
            let g = model.groupState
            let onboarding: String = switch model.onboarding {
            case .welcome?: "welcome"
            case .removed?: "removed"
            case nil: "none"
            }
            return [
                "hasGroup": g?.hasGroup ?? false,
                "removed": g?.removedFromGroup ?? false,
                "onboarding": onboarding,
                "shortCode": g?.shortCode ?? "",
                "members": (g?.members ?? []).map { ["name": $0.name, "online": $0.online, "this": $0.isThisDevice, "line": Fmt.memberLine($0)] },
                "all": model.counts?.all ?? -1,
                "phase": "\(model.syncStatus.phase)",
                "networkAllowed": model.coordinator.networkAllowed,
                "discovered": model.coordinator.discovered.map { ["host": $0.host, "port": Int($0.port), "code": $0.shortCode ?? "", "name": $0.name] },
                "toast": model.toast?.message ?? "",
            ] as [String: Any]
        case "find":
            let items = try await core.favorites(FavoriteQuery(text: a["text"] as? String ?? "", limit: 200))
            return items.map(Self.summary)
        case "detail":
            let d = try await core.favorite(id: try str(a, "id"))
            var o: [String: Any] = Self.summary(d.summary)
            o["body"] = d.body ?? ""
            o["deliveries"] = d.deliveries.map { ["name": $0.deviceName, "code": $0.code.rawValue, "this": $0.isThisDevice] }
            if let c = d.conflict {
                o["conflict"] = ["field": c.field, "a": ["device": c.a.deviceName, "text": c.a.text], "b": ["device": c.b.deviceName, "text": c.b.text]]
            }
            return o
        case "createText":
            let id = try await core.createText(title: a["title"] as? String, body: try str(a, "body"), kind: .text, collectionId: nil)
            model.libraryVersion += 1
            return ["id": id, "t": Self.now()]
        case "importFile":
            let r = try await core.importFile(at: URL(fileURLWithPath: try str(a, "path")), title: a["title"] as? String, collectionId: nil)
            model.libraryVersion += 1
            return ["id": r.favoriteId, "t": Self.now()]
        case "arrived":
            return ["t": arrivedAt[try str(a, "id")] ?? 0]
        case "download":
            await model.download(try str(a, "id"))
            return ["requested": true]
        case "file":
            guard let url = try await core.fileURL(favoriteId: try str(a, "id")) else { return ["present": false] }
            let data = try Data(contentsOf: url, options: .mappedIfSafe)
            let hash = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
            return ["present": true, "name": url.lastPathComponent, "size": data.count, "sha256": hash]
        case "delete":
            await model.delete(id: try str(a, "id"), title: "")
            return [:] as [String: Any]
        case "restore":
            try await core.restore(ids: [try str(a, "id")])
            return [:] as [String: Any]
        case "trash":
            return try await core.trash().map { ["id": $0.id, "title": $0.title, "daysLeft": $0.daysLeft] }
        case "network":
            let allowed = a["allowed"] as? Bool ?? true
            model.coordinator.networkOverride = allowed ? nil : false
            // Let the coordinator apply it (gate, advertising) before answering.
            for _ in 0..<25 where model.coordinator.networkAllowed != allowed { try? await Task.sleep(for: .milliseconds(100)) }
            return ["networkAllowed": model.coordinator.networkAllowed]
        case "updateBody":
            try await core.update(id: try str(a, "id"), title: nil, body: try str(a, "body"), notes: nil)
            model.libraryVersion += 1
            return ["t": Self.now()]
        case "resolve":
            let choice: ConflictChoice = switch a["choice"] as? String {
            case "a": .a
            case "b": .b
            default: .keepBoth
            }
            try await core.resolveConflict(favoriteId: try str(a, "id"), choice: choice)
            model.libraryVersion += 1
            return [:] as [String: Any]
        case "recordClip":
            await model.recordPasted(.text(try str(a, "text")))
            return [:] as [String: Any]
        case "recordFile":
            // As the Paste button does for an image or file: recorded, then its preview attached.
            await model.recordPasted(.file(URL(fileURLWithPath: try str(a, "path"))))
            return [:] as [String: Any]
        case "history":
            let clips = try await core.history(search: try str(a, "text"))
            return ["count": clips.count, "fromOthers": clips.filter { $0.fromDevice != nil }.count]
        case "ui":
            if let tab = a["tab"] as? String, let t = AppTab(rawValue: tab) {
                model.favoritesPath = []
                model.tab = t
            }
            if let id = a["detail"] as? String {
                model.tab = .favorites
                model.favoritesPath = [id]
            }
            if a["dismissToast"] as? Bool == true { model.toast = nil }
            try? await Task.sleep(for: .milliseconds(900))
            return [:] as [String: Any]
        default:
            throw AgentError("unknown op \(op)")
        }
    }

    private static func summary(_ s: FavoriteSummary) -> [String: Any] {
        [
            "id": s.id, "title": s.title, "kind": s.kind.rawValue, "localState": s.localState.rawValue,
            "delivery": "\(s.delivery)", "hasThumb": s.thumbnailURL != nil, "size": s.byteSize ?? -1,
        ]
    }
}
#endif
