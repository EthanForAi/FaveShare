import Foundation

/// Bridges the core's `EventListener` callback (invoked on Rust background threads) to an
/// `AsyncStream`, the shape `LocalPocketCore.events()` exposes to the apps.
///
///     let (stream, listener) = CoreEventStream.make()
///     core.setEventListener(listener: listener)
///     for await event in stream { ... }
public final class CoreEventStream: EventListener, @unchecked Sendable {
    // AsyncStream.Continuation is thread-safe; `yield` never blocks the Rust thread.
    private let continuation: AsyncStream<FfiEvent>.Continuation

    private init(continuation: AsyncStream<FfiEvent>.Continuation) {
        self.continuation = continuation
    }

    /// A new stream and the listener that feeds it. Buffers the newest `bufferLimit` events.
    public static func make(bufferLimit: Int = 256) -> (AsyncStream<FfiEvent>, CoreEventStream) {
        var cont: AsyncStream<FfiEvent>.Continuation!
        let stream = AsyncStream<FfiEvent>(bufferingPolicy: .bufferingNewest(bufferLimit)) { cont = $0 }
        return (stream, CoreEventStream(continuation: cont))
    }

    public func onEvent(event: FfiEvent) {
        continuation.yield(event)
    }

    /// Ends the stream (e.g. after `setEventListener(listener: nil)`).
    public func finish() {
        continuation.finish()
    }
}
