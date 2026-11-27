import XCTest
import LocalPocketKit
import LocalPocketCoreFFI
@testable import LocalPocketRustCore

/// `EventHub` on its own: fan-out, ordering, buffering, termination.
final class EventHubTests: XCTestCase {
    /// Reads exactly `n` events from a stream (fails after `timeout`).
    private func take(_ n: Int, from stream: AsyncStream<CoreEvent>, timeout: TimeInterval = 5) async -> [CoreEvent] {
        await withTaskGroup(of: [CoreEvent]?.self) { group in
            group.addTask {
                var out: [CoreEvent] = []
                for await e in stream {
                    out.append(e)
                    if out.count == n { break }
                }
                return out
            }
            group.addTask {
                try? await Task.sleep(for: .seconds(timeout))
                return nil
            }
            let first = await group.next() ?? nil
            group.cancelAll()
            return first ?? []
        }
    }

    /// Collects everything until the stream finishes.
    private func drain(_ stream: AsyncStream<CoreEvent>) async -> [CoreEvent] {
        var out: [CoreEvent] = []
        for await e in stream { out.append(e) }
        return out
    }

    func testOneFfiEventBecomesItsCoreEventsInOrder() async {
        // Case: onEvent(.deliveryChanged) then onEvent(.removedFromGroup).
        // Expected: exactly [libraryChanged, syncStatusChanged, removedFromGroup, membersChanged, syncStatusChanged].
        let hub = EventHub()
        let s = hub.stream()
        hub.onEvent(event: .deliveryChanged(peer: "p"))
        hub.onEvent(event: .removedFromGroup)
        let got = await take(5, from: s)
        XCTAssertEqual(got, [.libraryChanged, .syncStatusChanged, .removedFromGroup, .membersChanged, .syncStatusChanged])
    }

    func testEveryStreamGetsEveryEvent() async {
        // Case: three streams, then two yields.
        // Expected: each stream sees [historyChanged, membersChanged].
        let hub = EventHub()
        let streams = [hub.stream(), hub.stream(), hub.stream()]
        hub.yield([.historyChanged])
        hub.yield([.membersChanged])
        for (i, s) in streams.enumerated() {
            let got = await take(2, from: s)
            XCTAssertEqual(got, [.historyChanged, .membersChanged], "stream \(i)")
        }
    }

    func testStreamMadeAfterAnEventDoesNotSeeIt() async {
        // Case: yield libraryChanged, then make a stream, then yield historyChanged, then finishAll.
        // Expected: the late stream sees only [historyChanged].
        let hub = EventHub()
        hub.yield([.libraryChanged])
        let s = hub.stream()
        hub.yield([.historyChanged])
        hub.finishAll()
        let got = await drain(s)
        XCTAssertEqual(got, [.historyChanged])
    }

    func testEmptyYieldAndSilentEventsAddNothing() async {
        // Case: yield([]), a thumbnail progress event (maps to []), then finishAll.
        // Expected: the stream finishes with no events.
        let hub = EventHub()
        let s = hub.stream()
        hub.yield([])
        hub.onEvent(event: .transferProgress(hash: "h", favoriteId: "f", isThumbnail: true, done: 1, total: 2, incoming: true))
        hub.finishAll()
        let got = await drain(s)
        XCTAssertEqual(got, [])
    }

    func testFinishAllEndsEveryStreamAndLaterEventsGoNowhere() async {
        // Case: two streams with one event each, finishAll, then another yield.
        // Expected: both streams end with exactly [libraryChanged]; a stream made after finishAll still works.
        let hub = EventHub()
        let a = hub.stream(), b = hub.stream()
        hub.yield([.libraryChanged])
        hub.finishAll()
        hub.yield([.historyChanged])
        let ga = await drain(a)
        let gb = await drain(b)
        XCTAssertEqual(ga, [.libraryChanged])
        XCTAssertEqual(gb, [.libraryChanged])
        let c = hub.stream()
        hub.yield([.membersChanged])
        hub.finishAll()
        let gc = await drain(c)
        XCTAssertEqual(gc, [.membersChanged])
    }

    func testCancelledListenerIsDroppedAndOthersKeepReceiving() async {
        // Case: two streams; the task reading the first is cancelled (its stream terminates); then an event.
        // Expected: the second stream still receives [syncStatusChanged]; the cancelled task ended with no events.
        let hub = EventHub()
        let a = hub.stream(), b = hub.stream()
        let reader = Task { () -> [CoreEvent] in
            var out: [CoreEvent] = []
            for await e in a { out.append(e) }
            return out
        }
        reader.cancel()
        let fromA = await reader.value
        XCTAssertEqual(fromA, [])
        hub.yield([.syncStatusChanged])
        let got = await take(1, from: b)
        XCTAssertEqual(got, [.syncStatusChanged])
    }

    func testBufferKeepsTheNewest1024Events() async {
        // Case: 1100 itemArrived events yielded before anyone reads, then finishAll.
        // Expected: the stream delivers exactly the last 1024 (ids 76…1099), oldest dropped, order kept.
        let hub = EventHub()
        let s = hub.stream()
        for i in 0..<1100 { hub.yield([.itemArrived(id: "\(i)", title: "", fromDevice: "")]) }
        hub.finishAll()
        let got = await drain(s)
        XCTAssertEqual(got.count, 1024)
        XCTAssertEqual(got.first, .itemArrived(id: "76", title: "", fromDevice: ""))
        XCTAssertEqual(got.last, .itemArrived(id: "1099", title: "", fromDevice: ""))
    }

    func testConcurrentYieldsFromManyThreadsAllArrive() async {
        // Case: 8 threads each yield 100 events at once.
        // Expected: the stream gets 800 events, 100 from each thread, each thread's in its own order.
        let hub = EventHub()
        let s = hub.stream()
        DispatchQueue.concurrentPerform(iterations: 8) { t in
            for i in 0..<100 { hub.yield([.transferProgress(favoriteId: "\(t)", done: Int64(i), total: 100)]) }
        }
        hub.finishAll()
        let got = await drain(s)
        XCTAssertEqual(got.count, 800)
        for t in 0..<8 {
            let mine = got.compactMap { e -> Int64? in
                if case .transferProgress(let f, let done, _) = e, f == "\(t)" { return done }
                return nil
            }
            XCTAssertEqual(mine, (0..<100).map(Int64.init), "thread \(t)")
        }
    }
}
