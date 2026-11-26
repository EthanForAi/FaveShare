#if DEBUG
import AppKit
import SwiftUI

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
                        env.library.selection = ["f0000000000000000000000000000005"]   // the sample conflict
                    }
                    try? await Task.sleep(for: .seconds(1.2))
                    await capture(window, env: env, to: out.appendingPathComponent("\(name)-\(suffix).png"))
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
                if mock {
                    // Sheets and popovers are separate windows: render their content on its own.
                    await env.devices.makeInvite(myDevice: false)
                    await capture(InviteSheet().environment(env), appearance: NSApp.effectiveAppearance,
                                  to: out.appendingPathComponent("invite-\(suffix).png"))
                    env.devices.invite = nil
                }
            }
            NSApp.terminate(nil)
        }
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
        if let split = findSplit(window.contentView), let pane = split.arrangedSubviews.first, pane.frame.width > 40 {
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

    static func captureView(_ view: NSView, to url: URL) {
        guard let img = render(view) else { return }
        try? NSBitmapImageRep(cgImage: img).representation(using: .png, properties: [:])?.write(to: url)
    }
}
#endif
