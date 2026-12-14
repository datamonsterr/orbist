import Foundation

public struct ActivityLine: Decodable, Sendable {
    public let kind: String
    public let taskKey: String?
    public let text: String
    public let at: Double
}

extension ActivityLine {
    private enum Keys: String, CodingKey { case kind, taskKey, text, at, said, saidHere }

    /// Its words in the phone's language from the fact beside them (`PhoneWords.line`).
    public init(from decoder: Decoder) throws {
        let line = try decoder.container(keyedBy: Keys.self)
        self.init(
            kind: try line.decode(String.self, forKey: .kind), taskKey: try line.decodeIfPresent(String.self, forKey: .taskKey),
            text: try PhoneWords.line(line, text: .text, said: .said, here: .saidHere, decoder: decoder),
            at: try line.decode(Double.self, forKey: .at))
    }
}
