import AppKit
import SwiftUI
import LocalPocketKit

/// A floating panel that can take keyboard focus without activating the app,
/// so the app the user was in stays frontmost and Enter-then-⌘V works.
final class QuickPanel: NSPanel {
    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }
}

/// Owns the pre-created quick panel (target: on screen in ≤ 300 ms, architecture §11.5).
@MainActor
final class QuickPanelController: NSObject, NSWindowDelegate {
    static let size = NSSize(width: 560, height: 440)

    private let panel: QuickPanel
    private unowned let env: AppEnvironment
    private var keyMonitor: Any?

    init(env: AppEnvironment) {
        self.env = env
        panel = QuickPanel(contentRect: NSRect(origin: .zero, size: Self.size),
                           styleMask: [.nonactivatingPanel, .borderless, .fullSizeContentView],
                           backing: .buffered, defer: false)
        super.init()
        panel.isFloatingPanel = true
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .transient, .ignoresCycle]
        panel.hidesOnDeactivate = false
        panel.isMovableByWindowBackground = true
        panel.backgroundColor = .clear
        panel.isOpaque = false
        panel.hasShadow = true
        panel.isReleasedWhenClosed = false
        panel.animationBehavior = .utilityWindow
        panel.delegate = self
        panel.setAccessibilityLabel(String(localized: "Quick panel"))
        let root = QuickPanelView(onPick: { [weak self] item in self?.pick(item) },
                                  onClose: { [weak self] in self?.hide() },
                                  onOpenApp: { [weak self] in self?.hide(); self?.env.openMainWindow() },
                                  // The card is as tall as its results: redraw the shadow around its new shape.
                                  onResize: { [weak self] in DispatchQueue.main.async { self?.panel.invalidateShadow() } })
            .environment(env)
        let host = NSHostingView(rootView: root)
        host.frame = NSRect(origin: .zero, size: Self.size)
        panel.contentView = host
    }

    var isVisible: Bool { panel.isVisible }

    func toggle() { isVisible ? hide() : show() }

    /// Shows the panel near the mouse pointer, on the screen that has the pointer.
    func show() {
        env.quick.prepare()
        let mouse = NSEvent.mouseLocation
        let screen = NSScreen.screens.first { NSMouseInRect(mouse, $0.frame, false) } ?? NSScreen.main
        let visible = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)
        var origin = NSPoint(x: mouse.x - Self.size.width / 2, y: mouse.y - Self.size.height - 14)
        origin.x = min(max(origin.x, visible.minX + 8), visible.maxX - Self.size.width - 8)
        if origin.y < visible.minY + 8 { origin.y = min(mouse.y + 14, visible.maxY - Self.size.height - 8) }
        origin.y = max(origin.y, visible.minY + 8)
        panel.setFrameOrigin(origin)
        panel.makeKeyAndOrderFront(nil)
        installKeyMonitor()
    }

    func hide() {
        removeKeyMonitor()
        panel.orderOut(nil)
    }

    func pick(_ item: FavoriteSummary) {
        hide()
        Task { await env.library.copy(ids: [item.id]) }
    }

    /// ↑ ↓ Enter Esc are handled here so the search field keeps focus.
    private func installKeyMonitor() {
        guard keyMonitor == nil else { return }
        keyMonitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, event.window === self.panel else { return event }
            guard let key = Self.key(for: event) else { return event }
            switch self.env.quick.handle(key) {
            case .pick(let item): self.pick(item)
            case .close: self.hide()
            case .moved, .none: break
            }
            return nil
        }
    }

    private func removeKeyMonitor() {
        if let m = keyMonitor { NSEvent.removeMonitor(m) }
        keyMonitor = nil
    }

    /// Maps a key event to a panel key (arrows, Return/Enter, Esc, ⌃N/⌃P).
    nonisolated static func key(keyCode: UInt16, control: Bool, characters: String?) -> QuickPanelModel.Key? {
        switch keyCode {
        case 125: return .down
        case 126: return .up
        case 36, 76: return .enter
        case 53: return .escape
        default:
            if control, characters == "n" { return .down }
            if control, characters == "p" { return .up }
            return nil
        }
    }

    private static func key(for event: NSEvent) -> QuickPanelModel.Key? {
        key(keyCode: event.keyCode, control: event.modifierFlags.contains(.control), characters: event.charactersIgnoringModifiers)
    }

    func windowDidResignKey(_ notification: Notification) { if !keepOpenForTesting { hide() } }

    /// Debug self-test: keep the panel up while the app is not active (it runs in the background).
    var keepOpenForTesting = false

    /// The panel window (debug self-test sends key events to it).
    var window: NSPanel { panel }
}
