import Foundation

/// The connection's socket: a WebSocket to the computer, or the sample's on this phone (`PhoneSampleHome`). Each
/// member is the WebSocket's own, so the session reads both the same way.
public protocol PhoneSocket: AnyObject, Sendable {
    func send(_ message: URLSessionWebSocketTask.Message) async throws
    func receive() async throws -> URLSessionWebSocketTask.Message
    func sendPing(pongReceiveHandler: @escaping @Sendable (Error?) -> Void)
    func cancel(with closeCode: URLSessionWebSocketTask.CloseCode, reason: Data?)
    var closeCode: URLSessionWebSocketTask.CloseCode { get }
}

extension URLSessionWebSocketTask: PhoneSocket {}
