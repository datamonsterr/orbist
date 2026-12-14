import Foundation

extension ReadOnlySession {
    /// The one change a reading-only phone still sends: a message to the first mate as one plain string, the shape
    /// the computer's `READ_ONLY_ASKS` lets through (src/shared/contractFeatures.ts).
    static func plainWords(_ channel: String, _ args: [Any]) -> Bool {
        guard channel == PhoneRequest.converse.rawValue, args.count == 1, let words = args[0] as? String else { return false }
        return !words.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Update and Update later of the computer's own update, with no arguments: the other changes a reading-only phone
    /// sends, the shape the computer's `READ_ONLY_ASKS` lets through (src/shared/contractFeatures.ts).
    static func homeUpdateAsk(_ channel: String, _ args: [Any]) -> Bool {
        args.isEmpty && (channel == PhoneRequest.homeUpdateInstall.rawValue || channel == PhoneRequest.homeUpdateLater.rawValue)
    }
}
