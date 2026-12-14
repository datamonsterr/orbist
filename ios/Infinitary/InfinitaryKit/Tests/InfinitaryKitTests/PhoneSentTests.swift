import Foundation
import Testing
@testable import InfinitaryKit

/// INF-7521's approved plan, part 3: the phone shows what the captain sent as the Mac does - each picture by the record
/// that sent it, each text file by its name and size - and never the preview, pointer or hint the first mate read (the
/// captain's words on the cut-file hint: "there's no need to show the user what we told first mate behind the scenes").
/// Each test replays the core's own readings (`scripts/generate-phone-conversation.ts`, `sent`).
struct PhoneSentTests {
    private struct Sent: Decodable {
        let lastTurn: PhoneLastTurn
        let strip: PhoneConversationPage
        let thread: [PhoneJSON]
        let crew: [PhoneCrew.Line]
    }

    private struct Reading: Decodable { let sent: Sent }

    private static let sent: Sent = {
        let url = Bundle.module.url(forResource: "PhoneConversation.generated", withExtension: "json", subdirectory: "Fixtures")!
        return try! JSONDecoder().decode(Reading.self, from: Data(contentsOf: url)).sent
    }()

    private var sent: Sent { Self.sent }

    @Test func aMessageWithAPasteShowsItsWordsAndItsFiles() throws {
        let round = try #require(sent.strip.rounds.first)
        #expect(round.shown == "why is the build slow?")
        #expect(round.files.map(\.shownName) == [PhoneMessages.sentFilePasted(), "vite.config.ts"])
        #expect(round.files.map(\.bytes) == [2869, 19])
        // `you`, which an older phone shows, names the files after the words and holds no preview either.
        #expect(round.you == "why is the build slow?\n[attached pasted-text.txt, vite.config.ts]")
        #expect(!round.shown.contains("full text:"))
    }

    @Test func theStripsLastTurnCarriesTheSameWordsAndFiles() throws {
        let round = try #require(PhoneConversation.strip(turn: sent.lastTurn, page: sent.strip.rounds, readAt: sent.lastTurn).first)
        #expect(round.shown == "why is the build slow?")
        #expect(round.files.count == 2)
        #expect(round.cue == "why is the build slow?")
    }

    @Test func aThreadLineShowsTheCaptainsWordsWithItsPicturesAndFilesApart() throws {
        let pictures = try #require(sent.thread.first)
        #expect(PhoneSentLine.words(pictures) == "like this one")
        let read = try #require(PhoneSentPictures(pictures["sent"]))
        #expect(read.pictures.map(\.name) == ["IMG_2041.png", "png"])
        #expect(read.owner["kind"].text == "card-message")
        let paste = try #require(sent.thread.last)
        #expect(PhoneSentLine.words(paste) == "here is the build log")
        #expect(PhoneSentFile.list(paste["files"]).map(\.shownName) == [PhoneMessages.sentFilePasted()])
        #expect(PhoneSentPictures(paste["sent"]) == nil)
    }

    @Test func aLineThatSentOnlyPicturesCuesThemOnTheCollapsedThread() throws {
        var line = try #require(sent.thread.first)
        guard case .object(var fields) = line else { Issue.record("a thread line is an object"); return }
        fields["words"] = .string("")
        line = .object(fields)
        #expect(PhoneSentLine.cue(line) == PhoneMessages.shellLastTurnPictureOnly())
    }

    @Test func aCrewmateTabLineShowsTheCaptainsWordsAndItsFileRows() throws {
        let line = try #require(sent.crew.first)
        #expect(line.words == "here is the build log")
        #expect(line.files?.map(\.shownName) == [PhoneMessages.sentFilePasted()])
        // An older phone reads `text`: the words and the file's name, never the preview.
        #expect(line.text == "here is the build log\n[attached pasted-text.txt]")
    }

    @Test func aCrewmateTabLineThatSentOnlyAFileIsNeverBlankForAnOlderPhone() throws {
        let line = try #require(sent.crew.last)
        #expect(line.words == "")
        #expect(line.files?.count == 1)
        #expect(line.text == "[attached pasted-text.txt]")
    }

    @Test func anOlderComputersLineShowsItsTextAsBefore() throws {
        let paste = try #require(sent.thread.last)
        guard case .object(var fields) = paste else { Issue.record("a thread line is an object"); return }
        fields["words"] = nil
        fields["files"] = nil
        #expect(PhoneSentLine.words(.object(fields)) == paste["text"].text)
    }
}
