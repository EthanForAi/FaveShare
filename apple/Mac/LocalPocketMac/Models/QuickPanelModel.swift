import Foundation
import Observation
import LocalPocketKit

/// State of the quick panel (⌘⇧V): search, highlighted row, key handling.
@MainActor
@Observable
final class QuickPanelModel {
    @ObservationIgnored let core: any LocalPocketCore

    static let maxResults = 8

    var query = "" {
        didSet {
            guard oldValue != query else { return }
            index = 0
            scheduleSearch()
        }
    }
    private(set) var results: [FavoriteSummary] = []
    var index = 0
    /// Changes every time the panel opens; the view refocuses the search field on change.
    private(set) var presentation = 0
    @ObservationIgnored private var searchTask: Task<Void, Never>?

    enum Key: Equatable { case up, down, enter, escape }
    enum Outcome: Equatable { case none, moved, pick(FavoriteSummary), close }

    init(core: any LocalPocketCore) { self.core = core }

    var selected: FavoriteSummary? { results.indices.contains(index) ? results[index] : nil }

    /// ↑ ↓ move, Enter picks, Esc closes.
    func handle(_ key: Key) -> Outcome {
        switch key {
        case .up:
            guard !results.isEmpty else { return .none }
            index = max(0, index - 1)
            return .moved
        case .down:
            guard !results.isEmpty else { return .none }
            index = min(results.count - 1, index + 1)
            return .moved
        case .enter:
            guard let s = selected else { return .none }
            return .pick(s)
        case .escape:
            return .close
        }
    }

    /// Called right before the panel shows: clear the query, keep the cached first page.
    func prepare() {
        presentation += 1
        if !query.isEmpty { query = "" } else { index = 0 }
        scheduleSearch(delay: false)
    }

    func search() async {
        let q = query
        guard let page = try? await core.favorites(FavoriteQuery(text: q, limit: Self.maxResults)) else { return }
        guard q == query else { return }
        results = page
        index = min(index, max(0, page.count - 1))
    }

    private func scheduleSearch(delay: Bool = true) {
        searchTask?.cancel()
        searchTask = Task { [weak self] in
            if delay { try? await Task.sleep(for: .milliseconds(60)) }
            guard !Task.isCancelled else { return }
            await self?.search()
        }
    }
}
