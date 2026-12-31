#if DEBUG
import AppKit
import SwiftUI
import LocalPocketKit
import LocalPocketUI

/// Debug-only visual check without Screen Recording permission: renders the app's own windows to PNGs.
///
///     LocalPocketMac.app/Contents/MacOS/LocalPocketMac -LPSnapshotDir /path/to/dir
///
/// With `-LPMock YES`: turns on the simulated iPhone, walks through the main screens and the quick
/// panel, writes PNGs, quits. With the real core (a fresh temporary library unless `-LPDataDir`
/// is given) it captures the same screens as they are, without the mock-only steps.
@MainActor
enum SnapshotRunner {
    static func run(into dir: String, env: AppEnvironment) {
        let out = URL(fileURLWithPath: dir, isDirectory: true)
        try? FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        Task {
            try? await Task.sleep(for: .seconds(1.5))
            let mock = env.simulator.isAvailable
            if mock, !env.simulator.isOn { env.simulator.toggle() }
            try? await Task.sleep(for: .seconds(mock ? 2 : 0.5))
            if mock, !UserDefaults.standard.bool(forKey: "LPSnapshotNoTeam") {
                // One Team collection, so the snapshots show both audiences ("Only me" and "Team").
                // `-LPSnapshotNoTeam YES` keeps the Team section empty instead.
                try? await env.core.setCollectionTeam(id: "c0000000000000000000000000000002", team: true)
                await env.library.refreshCounts()
            }
            env.openMainWindow()
            guard let window = NSApp.windows.first(where: { $0.identifier?.rawValue == WindowID.main }) else { NSApp.terminate(nil); return }
            window.setContentSize(NSSize(width: 1180, height: 740))
            window.center()

            var screens: [(String, SidebarItem)] = [("favorites", .all), ("history", .history), ("devices", .devices),
                                                    ("trash", .trash), ("settings", .settings)]
            if mock { screens.append(("collection", .collection("c0000000000000000000000000000001"))) }
            for appearance in [NSAppearance.Name.aqua, .darkAqua] {
                NSApp.appearance = NSAppearance(named: appearance)
                let suffix = appearance == .aqua ? "light" : "dark"
                for (name, item) in screens {
                    env.library.sidebar = item
                    if name == "favorites" && mock {
                        try? await Task.sleep(for: .milliseconds(400))
                        // The sample conflict, or `-LPSnapshotSelect <favorite id>` (e.g. …0004, the sample image).
                        env.library.selection = [UserDefaults.standard.string(forKey: "LPSnapshotSelect") ?? "f0000000000000000000000000000005"]
                    }
                    try? await Task.sleep(for: .seconds(1.2))
                    await capture(window, env: env, to: out.appendingPathComponent("\(name)-\(suffix).png"))
                    if name == "favorites" && mock { await captureTextEditing(window, env: env, out: out, suffix: suffix) }
                    if name == "devices" {
                        // The end of Devices (Device name, Your name in the team, Stop syncing).
                        Self.scrollToEnd(window.contentView)
                        try? await Task.sleep(for: .milliseconds(500))
                        await capture(window, env: env, to: out.appendingPathComponent("devices-end-\(suffix).png"))
                    }
                    if name == "settings" {
                        // The end of Settings (Storage, Activity log).
                        Self.scrollToEnd(window.contentView)
                        try? await Task.sleep(for: .milliseconds(500))
                        await capture(window, env: env, to: out.appendingPathComponent("settings-end-\(suffix).png"))
                    }
                }
                // The step after Create group and the help under "Add my device": a new Mac with nothing nearby (the demo has a phone linked).
                let newMac = MockCore(deviceName: "Mac", kind: .mac, seed: false, hasGroup: false)
                newMac.demoNearby = []
                let fresh = AppEnvironment(core: newMac)
                _ = await fresh.devices.createGroup()
                for (name, view) in [("get-other", AnyView(DevicesScreen().frame(width: 760, height: 520))),
                                     ("get-help", AnyView(NearbyCard(intro: true, mine: true).padding(20).frame(width: 600))),
                                     ("get-app-link", AnyView(Card(padding: 14) { GetAppLink() }.padding(20).frame(width: 600)))] {
                    if let look = NSAppearance(named: appearance) {
                        await capture(view.environment(fresh).background(LP.bg), appearance: look, to: out.appendingPathComponent("\(name)-\(suffix).png"))
                    }
                }
                if mock {
                    // Nearby invites: the number while waiting, the answer, and an invitation here.
                    env.library.sidebar = .devices
                    let sheets: [(String, () -> Void)] = [
                        ("invite-waiting", { env.devices.outgoing = .init(invite: OutgoingInvite(id: 1, number: 47), model: "iPhone 17") }),
                        ("invite-joined", { env.devices.outgoing?.outcome = .joined; env.devices.outgoing?.answeredName = "Anna's iPhone" }),
                        ("invite-prompt-mine", {
                            env.devices.outgoing = nil
                            env.devices.incomingInvite = IncomingInvite(id: 3, fromName: "Wen's iPhone", fromKind: .iphone, personName: "Wen",
                                                                        people: ["Wen"], number: 47, mine: true)
                        }),
                        ("invite-prompt", {
                            env.devices.incomingInvite = nil
                            env.devices.outgoing = nil
                            env.devices.incomingInvite = IncomingInvite(id: 2, fromName: "Wen's iPhone", fromKind: .iphone, personName: "Wen",
                                                                        people: ["Wen", "Anna"], number: 47)
                        }),
                        ("askjoin-waiting", {
                            env.devices.incomingInvite = nil
                            env.devices.outgoingJoin = .init(request: OutgoingJoinRequest(id: 5, number: 58), model: "MacBook Air")
                        }),
                        ("askjoin-joined", { env.devices.outgoingJoin?.outcome = .joined }),
                        ("askjoin-prompt", {
                            env.devices.outgoingJoin = nil
                            env.devices.incomingJoin = IncomingJoinRequest(id: 6, fromName: "Anna", fromKind: .iphone, number: 58)
                        }),
                    ]
                    for (name, setUp) in sheets {
                        setUp()
                        try? await Task.sleep(for: .seconds(1.2))
                        if let sheet = window.attachedSheet, let v = sheet.contentView {
                            captureSheet(v, to: out.appendingPathComponent("\(name)-\(suffix).png"))
                        }
                    }
                    env.devices.incomingInvite = nil
                    env.devices.incomingJoin = nil
                    try? await Task.sleep(for: .milliseconds(600))
                    // Import from Apple Notes (demo folders): intro, folder choice, result.
                    let notesSteps: [(String, () async -> Void)] = [
                        ("notes-intro", { env.notesImport.begin() }),
                        ("notes-choose", { await env.notesImport.connect() }),
                        ("notes-done", { await env.notesImport.startImport() }),
                    ]
                    for (name, step) in notesSteps {
                        await step()
                        try? await Task.sleep(for: .seconds(1.2))
                        if let sheet = window.attachedSheet, let v = sheet.contentView {
                            captureSheet(v, to: out.appendingPathComponent("\(name)-\(suffix).png"))
                        }
                    }
                    env.notesImport.close()
                    try? await Task.sleep(for: .milliseconds(600))
                    // Import from Reminders (demo lists).
                    let reminderSteps: [(String, () async -> Void)] = [
                        ("reminders-intro", { env.remindersImport.begin() }),
                        ("reminders-choose", { await env.remindersImport.connect() }),
                        ("reminders-done", { await env.remindersImport.startImport() }),
                    ]
                    for (name, step) in reminderSteps {
                        await step()
                        try? await Task.sleep(for: .seconds(1.2))
                        if let sheet = window.attachedSheet, let v = sheet.contentView {
                            captureSheet(v, to: out.appendingPathComponent("\(name)-\(suffix).png"))
                        }
                    }
                    env.remindersImport.close()
                    try? await Task.sleep(for: .milliseconds(600))
                }
                env.library.sidebar = .all
                if mock {
                    env.simulator.phoneAddNote()
                    try? await Task.sleep(for: .milliseconds(1500))
                    await capture(window, env: env, to: out.appendingPathComponent("arrival-\(suffix).png"))
                }
                env.quickPanel?.show()
                env.quick.query = "price"
                try? await Task.sleep(for: .seconds(1))
                captureQuickPanel(to: out.appendingPathComponent("quickpanel-\(suffix).png"))
                env.quickPanel?.hide()
            }
            NSApp.terminate(nil)
        }
    }

    /// A long text in the panel, edited there, expanded, and edited expanded; then New favorite.
    private static func captureTextEditing(_ window: NSWindow, env: AppEnvironment, out: URL, suffix: String) async {
        let lib = env.library
        // The selected sample was edited on both devices: that stays in sight while editing.
        if let d = lib.detail, d.conflict != nil {
            lib.beginEditingBody(d)
            try? await Task.sleep(for: .milliseconds(700))
            await capture(window, env: env, to: out.appendingPathComponent("text-edit-conflict-\(suffix).png"))
            lib.setTextExpanded(true)
            try? await Task.sleep(for: .milliseconds(700))
            await capture(window, env: env, to: out.appendingPathComponent("text-edit-conflict-expanded-\(suffix).png"))
            lib.setTextExpanded(false)
            lib.cancelEditingBody(id: d.id)
        }
        let long = (1...40).map { "\($0). Preheat the oven, weigh the flour and slice the apples thinly." }.joined(separator: "\n")
        guard let id = await lib.createText(title: "Baking day, step by step", body: long, collectionId: nil) else { return }
        lib.selection = [id]
        let steps: [(String, () -> Void)] = [
            ("text-long", {}),
            ("text-edit", { if let d = lib.detail { lib.beginEditingBody(d) } }),
            ("text-edit-expanded", { lib.setTextExpanded(true) }),
            ("text-expanded", { lib.cancelEditingBody(id: id) }),
        ]
        for (name, step) in steps {
            try? await Task.sleep(for: .milliseconds(400))
            step()
            try? await Task.sleep(for: .seconds(1))
            await capture(window, env: env, to: out.appendingPathComponent("\(name)-\(suffix).png"))
        }
        lib.setTextExpanded(false)
        lib.showNewFavorite = true
        try? await Task.sleep(for: .seconds(1.2))
        if let v = window.attachedSheet?.contentView { captureSheet(v, to: out.appendingPathComponent("new-favorite-\(suffix).png")) }
        lib.showNewFavorite = false
        try? await env.core.delete(ids: [id])
        try? await Task.sleep(for: .milliseconds(600))
    }

    static func findSplit(_ v: NSView?) -> NSSplitView? {
        guard let v else { return nil }
        if let s = v as? NSSplitView { return s }
        for sub in v.subviews { if let s = findSplit(sub) { return s } }
        return nil
    }




    /// Renders the window. macOS 26 draws the sidebar on a glass panel through portal layers that
    /// offscreen rendering cannot see, so the same `SidebarView` is rendered in a plain offscreen
    /// window and drawn into the sidebar slot.
    static func capture(_ window: NSWindow, env: AppEnvironment, to url: URL) async {
        guard let view = window.contentView?.superview ?? window.contentView else { return }
        guard let base = render(view) else { return }
        var sidebar: CGImage?
        if env.library.expandedDetail == nil, let split = findSplit(window.contentView), let pane = split.arrangedSubviews.first, pane.frame.width > 40 {
            let size = NSSize(width: pane.frame.width - 8, height: pane.frame.height - 16)
            sidebar = await renderSidebar(env: env, size: size, appearance: NSApp.effectiveAppearance)
        }
        let scale = window.backingScaleFactor
        guard let ctx = CGContext(data: nil, width: base.width, height: base.height, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return }
        ctx.draw(base, in: CGRect(x: 0, y: 0, width: base.width, height: base.height))
        if let sidebar {
            let r = CGRect(x: 8 * scale, y: 8 * scale, width: CGFloat(sidebar.width), height: CGFloat(sidebar.height))
            ctx.saveGState()
            ctx.addPath(CGPath(roundedRect: r, cornerWidth: 18 * scale, cornerHeight: 18 * scale, transform: nil))
            ctx.clip()
            ctx.draw(sidebar, in: r)
            ctx.restoreGState()
        }
        guard let img = ctx.makeImage() else { return }
        try? NSBitmapImageRep(cgImage: img).representation(using: .png, properties: [:])?.write(to: url)
    }

    static func renderSidebar(env: AppEnvironment, size: NSSize, appearance: NSAppearance) async -> CGImage? {
        let w = NSWindow(contentRect: NSRect(origin: NSPoint(x: -6000, y: -6000), size: size), styleMask: [.borderless], backing: .buffered, defer: false)
        w.appearance = appearance
        w.isReleasedWhenClosed = false
        let host = NSHostingView(rootView: SidebarView().environment(env).frame(width: size.width, height: size.height))
        w.contentView = host
        w.orderFrontRegardless()
        try? await Task.sleep(for: .milliseconds(600))
        let img = render(host, flip: true)
        w.orderOut(nil)
        return img
    }

    /// Renders a view at its own size in a plain offscreen window (for sheet content).
    static func capture<V: View>(_ content: V, appearance: NSAppearance, to url: URL) async {
        let host = NSHostingView(rootView: content)
        let size = host.fittingSize
        let w = NSWindow(contentRect: NSRect(origin: NSPoint(x: -6000, y: -6000), size: size), styleMask: [.borderless], backing: .buffered, defer: false)
        w.appearance = appearance
        w.isReleasedWhenClosed = false
        w.contentView = host
        w.orderFrontRegardless()
        try? await Task.sleep(for: .milliseconds(600))
        if let img = render(host, flip: true) {
            try? NSBitmapImageRep(cgImage: img).representation(using: .png, properties: [:])?.write(to: url)
        }
        w.orderOut(nil)
    }

    /// Scrolls every vertical scroll view under `view` to its end.
    static func scrollToEnd(_ view: NSView?) {
        guard let view else { return }
        if let sv = view as? NSScrollView, let doc = sv.documentView, doc.frame.height > sv.contentSize.height {
            let y = doc.isFlipped ? doc.frame.height - sv.contentSize.height : 0
            sv.contentView.scroll(to: NSPoint(x: 0, y: y))
            sv.reflectScrolledClipView(sv.contentView)
        }
        view.subviews.forEach { scrollToEnd($0) }
    }

    static func render(_ view: NSView, flip: Bool = false) -> CGImage? {
        let scale = view.window?.backingScaleFactor ?? 2
        let size = view.bounds.size
        guard size.width > 0, size.height > 0, let layer = view.layer,
              let ctx = CGContext(data: nil, width: Int(size.width * scale), height: Int(size.height * scale), bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        if flip { ctx.translateBy(x: 0, y: size.height * scale); ctx.scaleBy(x: 1, y: -1) }
        ctx.scaleBy(x: scale, y: scale)
        layer.render(in: ctx)
        return ctx.makeImage()
    }

    static func captureQuickPanel(to url: URL) {
        if let panel = NSApp.windows.first(where: { $0 is QuickPanel }), let v = panel.contentView { captureView(v, to: url) }
    }

    /// A sheet's content (SwiftUI host, flipped, no background of its own) on the window colour.
    static func captureSheet(_ view: NSView, to url: URL) {
        guard let img = render(view, flip: true),
              let ctx = CGContext(data: nil, width: img.width, height: img.height, bitsPerComponent: 8, bytesPerRow: 0,
                                  space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return }
        var bg = NSColor.windowBackgroundColor.cgColor
        view.effectiveAppearance.performAsCurrentDrawingAppearance { bg = NSColor.windowBackgroundColor.cgColor }
        ctx.setFillColor(bg)
        ctx.fill(CGRect(x: 0, y: 0, width: img.width, height: img.height))
        ctx.draw(img, in: CGRect(x: 0, y: 0, width: img.width, height: img.height))
        guard let out = ctx.makeImage() else { return }
        try? NSBitmapImageRep(cgImage: out).representation(using: .png, properties: [:])?.write(to: url)
    }

    static func captureView(_ view: NSView, to url: URL) {
        guard let img = render(view) else { return }
        try? NSBitmapImageRep(cgImage: img).representation(using: .png, properties: [:])?.write(to: url)
    }
}
#endif
