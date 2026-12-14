import Foundation

/// What the captain sent beside their words (docs/composer.md, "Pictures you sent" and "Files you sent";
/// `src/shared/attachments.ts`): each picture by the record that sent it and its number from 1, read whole with
/// `inf:pictures:sent`, and each text file by its name and size, never the preview the first mate read.
public struct PhoneSentPictures: Decodable, Sendable, Equatable {
    public struct Picture: Decodable, Sendable, Equatable {
        public let id: String
        public let name: String
        public let mimeType: String
        public let bytes: Int
    }

    /// The record to read from, as the computer named it (`SentPictureOwner`); handed back unread.
    public let owner: PhoneJSON
    public let pictures: [Picture]

    public init(owner: PhoneJSON, pictures: [Picture]) { self.owner = owner; self.pictures = pictures }

    /// From a card line's or a past card's `sent`, kept as the computer sent it; nil when it carries none.
    public init?(_ json: PhoneJSON) {
        guard json != .null, let data = try? JSONEncoder().encode(json),
              let sent = try? JSONDecoder().decode(Self.self, from: data), !sent.pictures.isEmpty else { return nil }
        self = sent
    }
}

public struct PhoneSentFile: Decodable, Sendable, Equatable {
    public let name: String
    public let bytes: Int
    /// Pasted into the message box rather than a file of the captain's: its name is the app's, not theirs.
    public let pasted: Bool

    private enum Keys: String, CodingKey { case name, bytes, pasted }

    public init(from decoder: Decoder) throws {
        let keys = try decoder.container(keyedBy: Keys.self)
        name = try keys.decode(String.self, forKey: .name)
        bytes = try keys.decode(Int.self, forKey: .bytes)
        pasted = try keys.decodeIfPresent(Bool.self, forKey: .pasted) ?? false
    }

    /// A card line's `files`; empty when it carries none.
    public static func list(_ json: PhoneJSON) -> [PhoneSentFile] {
        guard json != .null, let data = try? JSONEncoder().encode(json) else { return [] }
        return (try? JSONDecoder().decode([PhoneSentFile].self, from: data)) ?? []
    }

    /// The row's name: the app's own words for a paste, else the file's.
    public var shownName: String { pasted ? PhoneMessages.sentFilePasted() : name }
}

/// One picture's read: its bytes, or that its kept copy is gone or changed, which the row draws as gone.
public struct PhoneSentPictureRead: Decodable, Sendable, Equatable {
    public let state: String
    public let mimeType: String?
    public let data: String?

    /// The picture's bytes once it reads ready.
    public var image: Data? { state == "ready" ? data.flatMap { Data(base64Encoded: $0) } : nil }
}

extension ReadOnlySession {
    /// One picture the captain sent, by its record and number from 1; nil when the read failed, which the row reads again
    /// the next time it appears.
    public func sentPicture(_ sent: PhoneSentPictures, number: Int) async -> PhoneSentPictureRead? {
        guard let owner = try? sent.owner.foundation else { return nil }
        return try? await request(.sentPicture, args: [owner, number], as: PhoneSentPictureRead.self)
    }
}

/// A card line's words as the thread shows them: a captain's line that sent pictures or files shows their own words,
/// its pictures and files drawn apart, never the line naming them or a file's preview the first mate read.
public enum PhoneSentLine {
    public static func words(_ message: PhoneJSON) -> String {
        guard message["who"].text == "captain", let words = message["words"].text else { return message["text"].text ?? "" }
        return words
    }

    /// The collapsed thread's cue: the shown words, or for a line that sent only notes, pictures or files, what it sent.
    public static func cue(_ message: PhoneJSON) -> String {
        let shown = words(message)
        guard shown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return shown }
        for note in message["notes"].list {
            for key in ["comment", "excerpt"] {
                if let text = note[key].text, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return text }
            }
        }
        if PhoneSentPictures(message["sent"]) != nil { return PhoneMessages.shellLastTurnPictureOnly() }
        return PhoneSentFile.list(message["files"]).first?.shownName ?? shown
    }
}
