import Foundation
import Testing
@testable import InfinitaryKit

/// A home lists the names every older build may know in `changes` and each name added since in `laterChanges`; the
/// phone finds a name it waits for in either, and a welcome from before the second list still reads whole.
struct PhoneChangeNamesTests {
    private func welcome(_ json: String) throws -> [String: Any] {
        try #require(try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any])
    }

    @Test func readsBothListsAsOne() throws {
        let frame = try welcome(#"{"t":"welcome","changes":["card-drafts","phone-push"],"laterChanges":["later-changes"]}"#)
        #expect(PhoneChangeNames.listed(inWelcome: frame) == ["card-drafts", "phone-push", "later-changes"])
    }

    @Test func readsAWelcomeFromBeforeTheSecondList() throws {
        #expect(PhoneChangeNames.listed(inWelcome: try welcome(#"{"t":"welcome","changes":["card-drafts"]}"#)) == ["card-drafts"])
        #expect(PhoneChangeNames.listed(inWelcome: try welcome(#"{"t":"welcome"}"#)).isEmpty)
    }
}
