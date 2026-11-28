#if DEBUG
import Foundation
import CryptoKit

/// Debug-only remote control for the cross-platform test (`scripts/xp/run.sh`, docs/agents/cross-platform-qa.md).
///
/// The conductor (`scripts/xp/conductor.py`) writes `cmd-<n>.json` (`{"id": n, "op": "...", "args": {...}}`)
/// into a folder; the agent runs the command on the app's own core instance (the one its models
/// use) and answers with `res-<n>.json` (`{"id", "ok", "data" | "error", "t"}`). The same protocol is
/// implemented in Kotlin (`com.localpocket.shared.xp.XpAgent`) for the Android and Windows apps,
/// so one conductor drives all four. Ops: see `run(_:_:)`; `extra` adds app-specific ones.
@MainActor
public final class XPAgent {
    public typealias Extra = @MainActor (_ op: String, _ args: [String: Any]) async throws -> Any?

    private let dir: URL
    private let core: any LocalPocketCore
    private let platform: String
    private let onChange: @MainActor () async -> Void
    private let extra: Extra?
    private var done: Set<Int> = []
    private var arrivedAt: [String: Int64] = [:]
    /// Outcomes of invitations / join requests this device sent, by id (InviteAnswered, JoinRequestAnswered).
    private var inviteOutcomes: [UInt64: String] = [:]
    private var joinOutcomes: [UInt64: String] = [:]
    private var loop: Task<Void, Never>?
    private var events: Task<Void, Never>?
    /// Called after a `quit` command (the Mac app terminates; the iPhone app ignores it).
    public var onQuit: (@MainActor () -> Void)?

    public init(dir: URL, core: any LocalPocketCore, platform: String,
                onChange: @escaping @MainActor () async -> Void, extra: Extra? = nil) {
        self.dir = dir
        self.core = core
        self.platform = platform
        self.onChange = onChange
        self.extra = extra
    }

    public func start() {
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try? FileManager.default.createDirectory(at: filesDir, withIntermediateDirectories: true)
        // Commands from an earlier run must not run again (the done-set starts empty).
        for n in (try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? [] where n.hasPrefix("cmd-") || n.hasPrefix("res-") {
            try? FileManager.default.removeItem(at: dir.appendingPathComponent(n))
        }
        let stream = core.events()
        events = Task { [weak self] in
            for await e in stream {
                switch e {
                case .itemArrived(let id, _, _): self?.arrivedAt[id] = Self.now()
                case .inviteAnswered(let id, let o, _): self?.inviteOutcomes[id] = o.rawValue
                case .joinRequestAnswered(let id, let o): self?.joinOutcomes[id] = o.rawValue
                default: break
                }
            }
        }
        write("ready.json", ["t": Self.now(), "device": core.deviceName, "platform": platform])
        loop = Task { [weak self] in
            while !Task.isCancelled {
                await self?.poll()
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
    }

    public func stop() { loop?.cancel(); events?.cancel() }

    private var filesDir: URL { dir.appendingPathComponent("files", isDirectory: true) }

    private func poll() async {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: dir.path)) ?? []
        for name in names.filter({ $0.hasPrefix("cmd-") && $0.hasSuffix(".json") }).sorted() {
            guard let data = try? Data(contentsOf: dir.appendingPathComponent(name)),
                  let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  let id = obj["id"] as? Int, !done.contains(id) else { continue }
            done.insert(id)
            let op = obj["op"] as? String ?? ""
            var res: [String: Any] = ["id": id]
            do {
                res["data"] = try await run(op, obj["args"] as? [String: Any] ?? [:]) ?? NSNull()
                res["ok"] = true
            } catch {
                res["ok"] = false
                res["error"] = (error as? LocalizedError)?.errorDescription ?? "\(error)"
            }
            res["t"] = Self.now()
            write("res-\(id).json", res)
            if op == "quit" { onQuit?() }
        }
    }

    private func write(_ name: String, _ obj: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: obj, options: [.sortedKeys]) else { return }
        let tmp = dir.appendingPathComponent(".\(name).tmp")
        let dst = dir.appendingPathComponent(name)
        try? data.write(to: tmp)
        try? FileManager.default.removeItem(at: dst)
        try? FileManager.default.moveItem(at: tmp, to: dst)
    }

    public static func now() -> Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    public struct AgentError: LocalizedError {
        public var errorDescription: String?
        public init(_ s: String) { errorDescription = s }
    }

    private func str(_ a: [String: Any], _ k: String) throws -> String {
        guard let v = a[k] as? String else { throw AgentError("missing \(k)") }
        return v
    }

    private func ids(_ a: [String: Any]) throws -> [String] {
        if let v = a["ids"] as? [String] { return v }
        return [try str(a, "id")]
    }

    private func port(_ a: [String: Any]) throws -> UInt16 {
        guard let p = a["port"] as? Int, let v = UInt16(exactly: p) else { throw AgentError("missing port") }
        return v
    }

    private func endpoint(_ a: [String: Any]) throws -> PeerEndpoint {
        PeerEndpoint(host: try str(a, "host"), port: try port(a), name: a["name"] as? String ?? "", kind: .other, shortCode: nil, groupTag: nil)
    }

    // MARK: Commands (same names, arguments and answers as XpAgent.kt)

    private func run(_ op: String, _ a: [String: Any]) async throws -> Any? {
        switch op {
        case "ping":
            return ["platform": platform, "device": core.deviceName, "deviceId": core.deviceId]
        case "state":
            let g = try await core.groupState()
            let counts = try? await core.counts()
            let info = await core.discoveryInfo()
            return [
                "platform": platform, "deviceId": core.deviceId, "deviceName": core.deviceName,
                "hasGroup": g.hasGroup, "removed": g.removedFromGroup, "isTeam": g.isTeam,
                "personId": g.myPersonId ?? "", "personName": g.myPersonName ?? "", "shortCode": g.shortCode ?? "",
                "passwordChangeRecommended": g.passwordChangeRecommended,
                "port": Int(info?.port ?? 0), "txt": info?.txt ?? [:],
                "members": g.members.map { m in
                    ["id": m.id, "name": m.name, "kind": m.kind.rawValue, "this": m.isThisDevice, "online": m.online,
                     "personId": m.personId ?? "", "personName": m.personName ?? "", "status": m.statusCode.map { "\($0)" } ?? m.status]
                },
                "all": counts?.all ?? -1, "trash": counts?.trash ?? -1, "history": counts?.history ?? -1,
            ] as [String: Any]
        case "createGroup":
            // No password in the apps since 28 Nov 2026: a random internal one unless the conductor gives one.
            let pw = a["password"] as? String ?? (UUID().uuidString + UUID().uuidString)
            try await core.createGroup(password: pw, personName: a["person"] as? String)
            await onChange()
            return nil
        case "deviceCode":
            return ["code": try await core.newDeviceCode()]
        case "invite":
            let inv = try await core.newInvite(myDevice: a["mine"] as? Bool ?? false)
            return ["code": inv.code, "port": Int(inv.port ?? 0)]
        case "join":
            let joinAs: JoinAs = if let code = a["code"] as? String { .myDevice(code: code) } else { .newPerson(name: a["person"] as? String) }
            try await core.join(endpoint: try endpoint(a), password: try str(a, "password"), as: joinAs)
            await onChange()
            return nil
        case "joinInvite":
            try await core.joinWithInvite(endpoint: try endpoint(a), code: try str(a, "code"), name: a["name"] as? String)
            await onChange()
            return nil
        case "addPeer":
            try await core.addPeer(host: try str(a, "host"), port: try port(a))
            return nil
        case "syncNow":
            await core.syncNow()
            return nil
        case "network":
            await core.setNetworkAllowed(a["allowed"] as? Bool ?? true)
            return nil
        // Joining by invitation and "Ask to join" (same names and answers as XpAgent.kt).
        case "info":
            guard let i = await core.discoveryInfo() else { return NSNull() }
            return ["port": Int(i.port), "instance": i.instanceName, "txt": i.txt] as [String: Any]
        case "see":
            // What DNS-SD would report for another agent's `info` (static, for loopback runs).
            let t = a["txt"] as? [String: String] ?? [:]
            let e = PeerEndpoint(host: try str(a, "host"), port: try port(a), name: t["n"] ?? "", kind: DeviceKind(rawValue: t["k"] ?? "") ?? .other,
                                 shortCode: t["c"], groupTag: t["g"], instanceName: a["instance"] as? String,
                                 acceptsInvites: t["i"] == "1", sharedTag: t["s"], acceptsJoinRequests: t["j"] == "1")
            await core.peersChanged([e])
            return nil
        case "nearby":
            return await core.nearbyDevices().map { ["id": $0.id, "model": $0.model, "kind": $0.kind.rawValue, "inOtherGroup": $0.inOtherGroup, "canAskToJoin": $0.canAskToJoin] as [String: Any] }
        case "inviteNearby":
            let o = try await core.invite(nearbyId: try str(a, "id"), mine: a["mine"] as? Bool ?? false)
            return ["id": Int(o.id), "number": o.number]
        case "inviteOutcome":
            return ["outcome": Self.nul(inviteOutcomes[UInt64(a["id"] as? Int ?? -1)])]
        case "pendingInvite":
            guard let i = await core.pendingInvite() else { return NSNull() }
            return ["id": Int(i.id), "number": i.number, "mine": i.mine, "fromName": i.fromName] as [String: Any]
        case "answerInvite":
            try await core.answerInvite(id: UInt64(a["id"] as? Int ?? -1), accept: a["accept"] as? Bool ?? true, name: a["name"] as? String)
            await onChange()
            return nil
        case "askToJoin":
            let o = try await core.askToJoin(nearbyId: try str(a, "id"), name: a["name"] as? String)
            return ["id": Int(o.id), "number": o.number]
        case "joinOutcome":
            return ["outcome": Self.nul(joinOutcomes[UInt64(a["id"] as? Int ?? -1)])]
        case "cancelJoin":
            await core.cancelJoinRequest(id: UInt64(a["id"] as? Int ?? -1))
            return nil
        case "pendingJoin":
            guard let r = await core.pendingJoinRequest() else { return NSNull() }
            return ["id": Int(r.id), "number": r.number, "fromName": r.fromName] as [String: Any]
        case "answerJoin":
            try await core.answerJoinRequest(id: UInt64(a["id"] as? Int ?? -1), accept: a["accept"] as? Bool ?? true)
            await onChange()
            return nil
        case "removePerson":
            try await core.removePerson(personId: try str(a, "personId"))
            await onChange()
            return nil
        case "removeMember":
            try await core.removeMember(deviceId: try str(a, "deviceId"))
            await onChange()
            return nil
        case "setPersonName":
            try await core.setPersonName(try str(a, "name"))
            return nil
        case "createText":
            let id = try await core.createText(title: a["title"] as? String, body: try str(a, "body"), kind: .text, collectionId: a["collection"] as? String)
            await onChange()
            return ["id": id, "t": Self.now()]
        case "find":
            let items = try await core.favorites(FavoriteQuery(text: a["text"] as? String ?? "", limit: 500))
            return items.map(Self.summary)
        case "detail":
            let d = try await core.favorite(id: try str(a, "id"))
            var o = Self.summary(d.summary)
            o["body"] = Self.nul(d.body)
            o["notes"] = d.notes
            o["tags"] = d.tags
            o["filename"] = Self.nul(d.filename)
            o["mime"] = Self.nul(d.mime)
            o["team"] = d.team
            o["origin"] = d.originDeviceName
            o["addedBy"] = Self.nul(d.addedBy)
            if let c = d.conflict {
                o["conflict"] = ["field": c.field, "a": ["device": c.a.deviceName, "text": c.a.text], "b": ["device": c.b.deviceName, "text": c.b.text]]
            }
            return o
        case "update":
            try await core.update(id: try str(a, "id"), title: a["title"] as? String, body: a["body"] as? String, notes: a["notes"] as? String)
            await onChange()
            return ["t": Self.now()]
        case "tags":
            try await core.setTags(id: try str(a, "id"), tags: a["tags"] as? [String] ?? [])
            return nil
        case "resolve":
            let choice: ConflictChoice = switch a["choice"] as? String { case "a": .a; case "b": .b; default: .keepBoth }
            try await core.resolveConflict(favoriteId: try str(a, "id"), choice: choice)
            await onChange()
            return nil
        case "writeFile":
            // Deterministic bytes, so the conductor never moves large files between devices.
            let name = try str(a, "name")
            let size = a["size"] as? Int ?? 0
            let seed = a["seed"] as? Int ?? 0
            let folder = filesDir.appendingPathComponent(UUID().uuidString, isDirectory: true)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let url = folder.appendingPathComponent(name)
            var data = Data(count: size)
            data.withUnsafeMutableBytes { (buf: UnsafeMutableRawBufferPointer) in
                let p = buf.bindMemory(to: UInt8.self)
                for i in 0..<size { p[i] = UInt8(truncatingIfNeeded: i &* 31 &+ (i >> 12) &* 17 &+ seed) }
            }
            if let text = a["text"] as? String { data = Data(text.utf8) }
            try data.write(to: url)
            return ["path": url.path, "size": data.count, "sha256": Self.sha256(data)]
        case "importFile":
            let r = try await core.importFile(at: URL(fileURLWithPath: try str(a, "path")), title: a["title"] as? String, collectionId: a["collection"] as? String)
            await onChange()
            return ["id": r.favoriteId, "alreadyIn": Self.nul(r.alreadyIn), "t": Self.now()]
        case "ensureLocal":
            let s = try await core.ensureLocal(favoriteId: try str(a, "id"))
            return ["state": s.rawValue]
        case "keepOffline":
            try await core.setKeepOffline(favoriteId: try str(a, "id"), keep: a["keep"] as? Bool ?? true)
            return nil
        case "file":
            guard let url = try await core.fileURL(favoriteId: try str(a, "id")),
                  let data = try? Data(contentsOf: url, options: .mappedIfSafe) else { return ["present": false] }
            return ["present": true, "name": url.lastPathComponent, "size": data.count, "sha256": Self.sha256(data)]
        case "arrived":
            return ["t": arrivedAt[try str(a, "id")] ?? 0]
        case "delete":
            try await core.delete(ids: try ids(a))
            await onChange()
            return nil
        case "restore":
            try await core.restore(ids: try ids(a))
            await onChange()
            return nil
        case "trash":
            return try await core.trash().map { ["id": $0.id, "title": $0.title, "daysLeft": $0.daysLeft] }
        case "collections":
            return try await core.collections().map { ["id": $0.id, "name": $0.name, "team": $0.team, "count": $0.count, "parentId": Self.nul($0.parentId)] as [String: Any] }
        case "createCollection":
            let id = try await core.createCollection(name: try str(a, "name"), parentId: a["parentId"] as? String)
            if let team = a["team"] as? Bool { try await core.setCollectionTeam(id: id, team: team) }
            await onChange()
            return ["id": id]
        case "setTeam":
            try await core.setCollectionTeam(id: try str(a, "id"), team: a["team"] as? Bool ?? true)
            await onChange()
            return nil
        case "move":
            try await core.move(ids: try ids(a), toCollection: a["collection"] as? String)
            await onChange()
            return nil
        case "recordClip":
            let id = try await core.recordClip(NewClip(content: .text(try str(a, "text")), sourceApp: "xp"))
            return ["id": Self.nul(id)]
        case "history":
            return try await core.history(search: a["text"] as? String ?? "").map { ["id": $0.id, "text": $0.text, "kind": $0.kind.rawValue] }
        case "quit":
            return nil
        default:
            if let extra, let r = try await extra(op, a) { return r }
            throw AgentError("unknown op \(op)")
        }
    }

    private static func summary(_ s: FavoriteSummary) -> [String: Any] {
        [
            "id": s.id, "title": s.title, "kind": s.kind.rawValue, "localState": s.localState.rawValue,
            "delivery": "\(s.delivery)", "size": s.byteSize ?? -1, "collectionId": Self.nul(s.collectionId),
            "hasThumb": s.thumbnailURL != nil,
        ]
    }

    nonisolated private static func nul(_ v: Any?) -> Any { v ?? NSNull() }

    static func sha256(_ data: Data) -> String { SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined() }
}
#endif
