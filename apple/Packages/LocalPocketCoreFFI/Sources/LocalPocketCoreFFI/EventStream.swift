import Foundation

/// Bridges the core's `FfiEventListener` callback (invoked on the core's `lp-events` thread) to an
/// `AsyncStream`.
///
///     let (stream, listener) = CoreEventStream.make()
///     let node = try LocalPocketNode.start(config: config, secrets: secrets, listener: listener)
///     for await event in stream { ... }
public final class CoreEventStream: FfiEventListener, @unchecked Sendable {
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
