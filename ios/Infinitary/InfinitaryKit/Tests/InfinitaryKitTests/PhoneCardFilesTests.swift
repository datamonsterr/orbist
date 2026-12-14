import CryptoKit
import Foundation
import Testing
@testable import InfinitaryKit

/// INF-7850 part 2, as the captain approved it: Open reads a card's file from the computer a piece at a time, checks
/// each piece's offset, size and sha256 and the whole file's sha256, and keeps its copy in the app's temporary folder
/// only while the viewer shows it, removing it when the viewer closes and at each start.
struct PhoneCardFilesTests {
    /// A tide table a crewmate might hand the captain, long enough to arrive in two pieces.
    private static let tideTable: Data = {
        var table = "date,time,height_m,kind\n"
        var day = 0
        while table.utf8.count < 1_300_000 {
            let date = String(format: "2026-%02d-%02d", day / 28 % 12 + 1, day % 28 + 1)
            table += "\(date),04:12,4.31,high\n\(date),10:27,0.62,low\n\(date),16:40,4.18,high\n\(date),22:55,0.71,low\n"
            day += 1
        }
        return Data(table.utf8)
    }()

    private static func sha256(_ data: Data) -> String { SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined() }

    private static func reference(_ data: Data, name: String = "tide-table.csv") -> PhoneCardFile {
        let sha = sha256(data)
        return PhoneCardFile(id: "task-\(sha.prefix(32))", name: name, bytes: data.count, sha256: sha)
    }

    /// The computer's answer to `inf:cards:file` (`CardFileReads.piece`, src/core/files/cardFileReads.ts): the card's
    /// name, size and sha256, the offset asked and at most 1 MB from it, base64.
    private static func piece(_ file: PhoneCardFile, _ data: Data, at offset: Int) -> PhoneJSON {
        let end = min(data.count, offset + 1024 * 1024)
        return .object([
            "name": .string(file.name), "bytes": .number(Double(file.bytes)), "sha256": .string(file.sha256),
            "offset": .number(Double(offset)), "data": .string(data.subdata(in: offset..<end).base64EncodedString()),
        ])
    }

    private func scratchStore() -> PhoneCardFileStore {
        PhoneCardFileStore(root: FileManager.default.temporaryDirectory
            .appendingPathComponent("phone-card-files-tests-\(UUID().uuidString)", isDirectory: true))
    }

    private func leftovers(_ store: PhoneCardFileStore) -> [String] {
        (try? FileManager.default.contentsOfDirectory(atPath: store.root.path)) ?? []
    }

    private actor Heard {
        var values: [Int] = []
        func add(_ value: Int) { values.append(value) }
    }

    @Test func aFileArrivesWholeUnderItsOwnName() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        let heard = Heard()
        let copy = try await PhoneCardFileFetch.fetch(file, into: store, read: { offset in Self.piece(file, data, at: offset) },
                                                      progress: { await heard.add($0) })
        #expect(copy.lastPathComponent == "tide-table.csv")
        #expect(try Data(contentsOf: copy) == data)
        #expect(await heard.values == [1_048_576, data.count])
        store.remove(copy)
        #expect(leftovers(store).isEmpty)
    }

    @Test func refusesAPieceAtAnotherOffset() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        await #expect(throws: PhoneCardFileRefusal.mismatch) {
            _ = try await PhoneCardFileFetch.fetch(file, into: store, read: { _ in Self.piece(file, data, at: 0) }, progress: { _ in })
        }
        #expect(leftovers(store).isEmpty)
    }

    @Test func refusesAPieceOfAnotherFile() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        let other = Self.reference(Data("date,time,height_m,kind\n".utf8))
        await #expect(throws: PhoneCardFileRefusal.mismatch) {
            _ = try await PhoneCardFileFetch.fetch(file, into: store, read: { offset in
                var answer = Self.piece(file, data, at: offset)
                if case .object(var fields) = answer { fields["sha256"] = .string(other.sha256); answer = .object(fields) }
                return answer
            }, progress: { _ in })
        }
        #expect(leftovers(store).isEmpty)
    }

    @Test func refusesAPieceThatGivesTheFileAnotherSize() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        await #expect(throws: PhoneCardFileRefusal.mismatch) {
            _ = try await PhoneCardFileFetch.fetch(file, into: store, read: { offset in
                var answer = Self.piece(file, data, at: offset)
                if case .object(var fields) = answer { fields["bytes"] = .number(Double(data.count + 1)); answer = .object(fields) }
                return answer
            }, progress: { _ in })
        }
        #expect(leftovers(store).isEmpty)
    }

    @Test func refusesAFileWhoseBytesChangedOnTheWay() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        var bytes = data
        bytes[bytes.count - 2] = UInt8(ascii: "9")
        let changed = bytes
        await #expect(throws: PhoneCardFileRefusal.mismatch) {
            _ = try await PhoneCardFileFetch.fetch(file, into: store, read: { offset in Self.piece(file, changed, at: offset) },
                                                   progress: { _ in })
        }
        #expect(leftovers(store).isEmpty)
    }

    @Test func refusesAnEmptyOrOverlongPiece() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        for body in [Data(), data.prefix(1024 * 1024 + 1)] {
            await #expect(throws: PhoneCardFileRefusal.mismatch) {
                _ = try await PhoneCardFileFetch.fetch(file, into: store, read: { offset in
                    var answer = Self.piece(file, data, at: offset)
                    if case .object(var fields) = answer { fields["data"] = .string(body.base64EncodedString()); answer = .object(fields) }
                    return answer
                }, progress: { _ in })
            }
        }
        #expect(leftovers(store).isEmpty)
    }

    @Test func refusesAFileLargerThanACardCarriesWithoutReading() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let file = PhoneCardFile(id: "task-0123456789abcdef0123456789abcdef", name: "survey.mov",
                                 bytes: 1024 * 1024 * 1024 + 1, sha256: String(repeating: "0", count: 64))
        await #expect(throws: PhoneCardFileRefusal.tooLarge) {
            _ = try await PhoneCardFileFetch.fetch(file, into: store, read: { _ in
                Issue.record("A file over 1 GB was read")
                return .null
            }, progress: { _ in })
        }
    }

    @Test func cancelLeavesNothingBehind() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        let (asked, ask) = AsyncStream<Void>.makeStream()
        let open = Task {
            try await PhoneCardFileFetch.fetch(file, into: store, read: { offset in
                if offset > 0 {
                    // The second piece waits, as a slow computer's would, until Cancel.
                    ask.yield()
                    try await Task.sleep(for: .seconds(60))
                }
                return Self.piece(file, data, at: offset)
            }, progress: { _ in })
        }
        for await _ in asked { break }
        open.cancel()
        await #expect(throws: CancellationError.self) { _ = try await open.value }
        #expect(leftovers(store).isEmpty)
    }

    @Test func aStartRemovesEveryCopyLeftBehind() async throws {
        let store = scratchStore()
        let data = Self.tideTable, file = Self.reference(data)
        _ = try await PhoneCardFileFetch.fetch(file, into: store, read: { offset in Self.piece(file, data, at: offset) },
                                               progress: { _ in })
        #expect(leftovers(store).count == 1)
        store.sweep()
        #expect(!FileManager.default.fileExists(atPath: store.root.path))
    }

    @Test func removeNeverReachesOutsideTheStore() throws {
        let store = scratchStore()
        let outside = FileManager.default.temporaryDirectory
            .appendingPathComponent("phone-card-files-outside-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: outside, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: outside) }
        let kept = outside.appendingPathComponent("tide-table.csv")
        try Data("date,time,height_m,kind\n".utf8).write(to: kept)
        store.remove(kept)
        #expect(FileManager.default.fileExists(atPath: kept.path))
    }

    @Test func aCopyTakesOnlyTheLastPartOfItsName() {
        #expect(PhoneCardFileStore.copyName("../../Library/Preferences/tide-table.csv") == "tide-table.csv")
        #expect(PhoneCardFileStore.copyName("reports\\harbour.pdf") == "harbour.pdf")
        #expect(PhoneCardFileStore.copyName(".profile") == "profile")
        #expect(PhoneCardFileStore.copyName("tide\u{0007}-table.csv") == "tide-table.csv")
        #expect(PhoneCardFileStore.copyName("..") == "file")
        #expect(PhoneCardFileStore.copyName(" ..") == "file")
        #expect(PhoneCardFileStore.copyName(". ..") == "file")
        #expect(PhoneCardFileStore.copyName(". . tide-table.csv") == "tide-table.csv")
        #expect(PhoneCardFileStore.copyName(" . tide-table.csv") == "tide-table.csv")
    }

    @Test func readsTheCardsReferencesAndSkipsAnyItCannotUse() {
        let sha = String(repeating: "a", count: 64)
        let good: PhoneJSON = .object(["id": .string("task-\(sha.prefix(32))"), "name": .string("tide-table.csv"),
                                       "bytes": .number(6144), "sha256": .string(sha), "path": .string("/kept/x.file")])
        let noSize: PhoneJSON = .object(["id": .string("task-b"), "name": .string("notes.txt"), "sha256": .string(sha)])
        let files = PhoneCardFile.list(.array([good, noSize]))
        #expect(files == [PhoneCardFile(id: "task-\(sha.prefix(32))", name: "tide-table.csv", bytes: 6144, sha256: sha)])
    }

    @Test func sizesReadAsTheDesktopsDo() {
        #expect(PhoneFileSize.words(900) == "900 B")
        #expect(PhoneFileSize.words(6_144) == "6 KB")
        #expect(PhoneFileSize.words(184_320) == "180 KB")
        #expect(PhoneFileSize.words(1_300_000) == "1.2 MB")
        #expect(PhoneFileSize.words(1_610_612_736) == "1.5 GB")
    }

    // The open as the rows run it (`PhoneCardFileOpening`): its copy lives only while the viewer shows it.

    @Test @MainActor func theViewerClosingRemovesItsCopy() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        let opening = PhoneCardFileOpening(store: store)
        opening.start(file) { offset in Self.piece(file, data, at: offset) }
        #expect(opening.reading?.id == file.id)
        await opening.pending?.value
        let copy = try #require(opening.shown)
        #expect(try Data(contentsOf: copy) == data)
        #expect(opening.reading == nil)
        opening.shown = nil
        #expect(leftovers(store).isEmpty)
    }

    @Test @MainActor func rowsGoingAwayTakeTheCopyTheViewerShows() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        var opening: PhoneCardFileOpening? = PhoneCardFileOpening(store: store)
        opening?.start(file) { offset in Self.piece(file, data, at: offset) }
        await opening?.pending?.value
        #expect(opening?.shown != nil)
        #expect(leftovers(store).count == 1)
        opening = nil
        #expect(leftovers(store).isEmpty)
    }

    @Test @MainActor func rowsGoingAwayStopTheirRead() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        let (asked, ask) = AsyncStream<Void>.makeStream()
        let stopped = Heard()
        var opening: PhoneCardFileOpening? = PhoneCardFileOpening(store: store)
        opening?.start(file) { offset in
            if offset > 0 {
                ask.yield()
                do { try await Task.sleep(for: .seconds(60)) } catch { await stopped.add(offset); throw error }
            }
            return Self.piece(file, data, at: offset)
        }
        let read = try #require(opening?.pending)
        for await _ in asked { break }
        opening = nil
        await read.value
        #expect(await stopped.values == [1_048_576])
        #expect(leftovers(store).isEmpty)
    }

    @Test @MainActor func cancelWhileALaterPieceIsHeldLeavesNothing() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        let (asked, ask) = AsyncStream<Void>.makeStream()
        let opening = PhoneCardFileOpening(store: store)
        opening.start(file) { offset in
            if offset > 0 { ask.yield(); try await Task.sleep(for: .seconds(60)) }
            return Self.piece(file, data, at: offset)
        }
        let read = try #require(opening.pending)
        for await _ in asked { break }
        #expect(opening.reading?.received == 1_048_576)
        opening.cancel()
        #expect(opening.reading == nil)
        await read.value
        #expect(opening.shown == nil)
        #expect(opening.failures.isEmpty)
        #expect(leftovers(store).isEmpty)
    }

    @Test @MainActor func aRefusalReadsInTheComputersWords() async throws {
        let store = scratchStore()
        defer { store.sweep() }
        let data = Self.tideTable, file = Self.reference(data)
        let words = "The app no longer keeps tide-table.csv: its card copies were removed. Ask for the file again."
        let opening = PhoneCardFileOpening(store: store)
        opening.start(file) { _ in throw PhoneError.refused(words) }
        await opening.pending?.value
        #expect(opening.failures[file.id] == words)
        #expect(opening.reading == nil)
        #expect(opening.shown == nil)
        #expect(leftovers(store).isEmpty)
    }
}
