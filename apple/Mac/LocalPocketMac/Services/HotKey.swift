import AppKit
import Carbon.HIToolbox

/// A global keyboard shortcut (Carbon key code + Carbon modifier mask).
struct HotKeyShortcut: Codable, Equatable {
    var keyCode: UInt32
    var modifiers: UInt32
    /// The key's character as shown to the user ("V").
    var key: String

    static let quickPanelDefault = HotKeyShortcut(keyCode: UInt32(kVK_ANSI_V), modifiers: UInt32(cmdKey | shiftKey), key: "V")

    /// "⌘⇧V" style display string (macOS order: ⌃⌥⇧⌘).
    var display: String {
        var s = ""
        if modifiers & UInt32(controlKey) != 0 { s += "⌃" }
        if modifiers & UInt32(optionKey) != 0 { s += "⌥" }
        if modifiers & UInt32(shiftKey) != 0 { s += "⇧" }
        if modifiers & UInt32(cmdKey) != 0 { s += "⌘" }
        return s + key
    }

    /// Prototype order "⌘⇧V".
    var prototypeDisplay: String {
        var s = ""
        if modifiers & UInt32(cmdKey) != 0 { s += "⌘" }
        if modifiers & UInt32(shiftKey) != 0 { s += "⇧" }
        if modifiers & UInt32(optionKey) != 0 { s += "⌥" }
        if modifiers & UInt32(controlKey) != 0 { s += "⌃" }
        return s + key
    }

    static func carbonModifiers(_ flags: NSEvent.ModifierFlags) -> UInt32 {
        var m: UInt32 = 0
        if flags.contains(.command) { m |= UInt32(cmdKey) }
        if flags.contains(.shift) { m |= UInt32(shiftKey) }
        if flags.contains(.option) { m |= UInt32(optionKey) }
        if flags.contains(.control) { m |= UInt32(controlKey) }
        return m
    }

    /// Builds a shortcut from a key press; nil unless it has ⌘, ⌃ or ⌥ (plain keys would break typing).
    static func from(event: NSEvent) -> HotKeyShortcut? {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        guard flags.contains(.command) || flags.contains(.control) || flags.contains(.option) else { return nil }
        let chars = (event.charactersIgnoringModifiers ?? "").uppercased()
        let key: String
        switch Int(event.keyCode) {
        case kVK_Space: key = "Space"
        case kVK_Return: key = "↩"
        case kVK_Tab: key = "⇥"
        default: key = chars.isEmpty ? "?" : chars
        }
        return HotKeyShortcut(keyCode: UInt32(event.keyCode), modifiers: carbonModifiers(flags), key: key)
    }

    static let defaultsKey = "LPQuickPanelHotKey"

    static func load() -> HotKeyShortcut {
        guard let data = UserDefaults.standard.data(forKey: defaultsKey),
              let s = try? JSONDecoder().decode(HotKeyShortcut.self, from: data) else { return .quickPanelDefault }
        return s
    }

    func save() {
        if let data = try? JSONEncoder().encode(self) { UserDefaults.standard.set(data, forKey: Self.defaultsKey) }
    }
}

/// Registers one global hotkey with Carbon `RegisterEventHotKey` (works in the App Sandbox,
/// needs no Accessibility permission).
@MainActor
final class HotKeyCenter {
    private var hotKeyRef: EventHotKeyRef?
    private var handlerRef: EventHandlerRef?
    nonisolated(unsafe) private static var action: (() -> Void)?
    private(set) var current: HotKeyShortcut?

    init() {
        var spec = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        InstallEventHandler(GetApplicationEventTarget(), { _, _, _ in
            DispatchQueue.main.async { HotKeyCenter.action?() }
            return noErr
        }, 1, &spec, nil, &handlerRef)
    }

    /// Replaces the registered shortcut. Returns false if the system refused it (taken by another app).
    @discardableResult
    func register(_ shortcut: HotKeyShortcut, action: @escaping () -> Void) -> Bool {
        unregister()
        Self.action = action
        let id = EventHotKeyID(signature: OSType(0x4C50_4B54) /* 'LPKT' */, id: 1)
        let status = RegisterEventHotKey(shortcut.keyCode, shortcut.modifiers, id, GetApplicationEventTarget(), 0, &hotKeyRef)
        if status == noErr { current = shortcut; return true }
        hotKeyRef = nil
        return false
    }

    func unregister() {
        if let ref = hotKeyRef { UnregisterEventHotKey(ref) }
        hotKeyRef = nil
        current = nil
    }
}
