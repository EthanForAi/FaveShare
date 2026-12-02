import Foundation
import Observation
import LocalPocketKit

/// One short message at the bottom of the main window, optionally with Undo.
@MainActor
@Observable
final class ToastCenter {
    enum Style: Equatable { case info, success, warning, error }

    struct Toast: Identifiable, Equatable {
        let id = UUID()
        let message: String
        let style: Style
        let hasUndo: Bool
    }

    private(set) var current: Toast?
    /// How long a toast stays; toasts with Undo stay a little longer.
    @ObservationIgnored var duration: Duration = .milliseconds(3600)
    @ObservationIgnored var undoDuration: Duration = .milliseconds(6000)
    @ObservationIgnored private var undoAction: (@MainActor () async -> Void)?
    @ObservationIgnored private var dismissTask: Task<Void, Never>?

    /// Shows a message. A newer toast replaces the current one (and its Undo).
    func show(_ message: String, style: Style = .info, undo: (@MainActor () async -> Void)? = nil) {
        let toast = Toast(message: message, style: style, hasUndo: undo != nil)
        // Warnings and errors are logged with their text; other toasts can name the user's items.
        if style == .warning || style == .error { ActivityLog.shownError(message) }
        current = toast
        undoAction = undo
        dismissTask?.cancel()
        let wait = undo == nil ? duration : undoDuration
        dismissTask = Task { [weak self] in
            try? await Task.sleep(for: wait)
            guard !Task.isCancelled else { return }
            self?.dismiss(id: toast.id)
        }
    }

    /// Shows a core error with its user-facing wording (PRD §14).
    func show(error: Error) {
        let text = (error as? LocalizedError)?.errorDescription ?? String(localized: "Something went wrong. Try again.")
        show(text, style: .error)
    }

    func dismiss(id: UUID? = nil) {
        if let id, current?.id != id { return }
        current = nil
        undoAction = nil
        dismissTask?.cancel()
        dismissTask = nil
    }

    /// Runs the current toast's Undo once and hides the toast.
    func performUndo() async {
        guard let action = undoAction else { return }
        dismiss()
        await action()
    }
}
