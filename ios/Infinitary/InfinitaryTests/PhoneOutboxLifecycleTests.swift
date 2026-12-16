import Foundation
import Security
import XCTest
@testable import Infinitary
@testable import InfinitaryKit

/// ADR 0007: "On removal, forget, leave or a fresh join, purge the old pairing's entries, history and drafts. A late
/// read or completion may never restore them." These app-hosted checks cover the purge `PhoneModel` must run for a
/// paired home whose outbox coordinator was never loaded in this launch. At fa46557f the purge reaches only
/// `outboxCoordinators[pin]`, which only `connect` fills, so each check below fails there:
/// - forgetting a kept home that was not shown this launch leaves its sealed outbox and Keychain key;
/// - a fresh join with the same pin reopens the same per-install file, so the old pairing's queued ask, history and
///   projects come back, and the new pairing ID then blocks queueing for good (`identityMismatch` every time);
/// - an app ended before the purge `Task` ran never purges, because nothing purges at launch.
/// Run on the disposable simulator only, as `RecoveryTests` does. The fresh-join check also needs `PHONE_TEST_HOME`.
@MainActor final class PhoneOutboxLifecycleTests: XCTestCase {
    private static let staleAsk = "Stale ask from the previous pairing"
    private static let staleRoundID = "stale-round-previous-pairing"

    private var appSupport: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
    }
    /// `PhoneModel.init` keeps its outbox here.
    private var outboxFolder: URL { appSupport.appendingPathComponent("outbox", isDirectory: true) }
    private var seeded: [PhoneOutboxStore] = []
    private var model: PhoneModel?

    override func setUpWithError() throws {
        #if !targetEnvironment(simulator)
        throw PhoneError.refused("Outbox lifecycle tests require a disposable simulator.")
        #endif
    }

    override func tearDown() async throws {
        #if targetEnvironment(simulator)
        model = nil
        for store in seeded { try? store.erase() }
        seeded = []
        try? PhoneKeptMacsFiles(folder: appSupport).save(PhoneKeptMacs())
        #endif
        try await super.tearDown()
    }

    // MARK: - Helpers

    private func home(_ command: String) async throws -> [String: Any] {
        let control = try XCTUnwrap(ProcessInfo.processInfo.environment["PHONE_TEST_HOME"])
        var request = URLRequest(url: try XCTUnwrap(URL(string: control + "/" + command)))
        request.httpMethod = "POST"
        let (data, response) = try await URLSession.shared.data(for: request)
        XCTAssertEqual((response as? HTTPURLResponse)?.statusCode, 200, String(decoding: data, as: UTF8.self))
        return try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
    }

    private func until(_ what: String, _ done: () -> Bool) async throws {
        var deadline = PhoneWaitDeadline(30)
        while !done() {
            if deadline.expired() { throw PhoneError.refused("Never saw: \(what)") }
            try await Task.sleep(for: .seconds(PhoneWaitDeadline.tick))
        }
    }

    /// A fresh 43-character key pin, so each run names homes no earlier run left an outbox for.
    private func freshPin() -> String {
        var bytes = [UInt8](repeating: 0, count: 32)
        XCTAssertEqual(SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes), errSecSuccess)
        let pin = Data(bytes).base64EncodedString()
            .replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        XCTAssertTrue(JoinLink.validKey(pin))
        return pin
    }

    /// A kept record `PhoneModel.restore` accepts; TEST-NET-1 addresses never answer.
    private func mac(_ pin: String, name: String) -> JoinedMac {
        JoinedMac(addresses: ["192.0.2.1:7443"], pin: pin, deviceID: "outbox-lifecycle-\(name)", name: name)
    }

    private func identity(hostPin: String, phone: PhoneIdentity) throws -> PhoneOutboxIdentity {
        let phonePin = try XCTUnwrap(PhoneIdentity.pin(of: phone.certificate))
        return try XCTUnwrap(PhoneOutboxIdentity(hostPin: hostPin, phonePin: phonePin))
    }

    /// What an earlier pairing left on disk: a verified grant, one queued ask and one cached round, sealed in the same
    /// per-install file `PhoneModel.ensureOutboxCoordinator` opens for this host and phone pin.
    @discardableResult
    private func seedStaleOutbox(hostPin: String, phone: PhoneIdentity) async throws -> PhoneOutboxStore {
        let id = try identity(hostPin: hostPin, phone: phone)
        let store = try PhoneOutboxStore.openPerInstall(folder: outboxFolder, identity: id)
        seeded.append(store)
        let outbox = PhoneOutbox(store: store)
        _ = try await outbox.restore()
        let project = try XCTUnwrap(PhoneOutboxProject(id: "stale-project", key: "OLD", name: "Previous pairing"))
        _ = try await outbox.recordVerifiedSession(PhoneOutboxGrant(
            identity: id,
            pairingID: "previous-pairing",
            fullAccess: true,
            capabilities: [PhoneOutboxGrant.workspaceCapability, PhoneOutboxGrant.keyedAsksCapability],
            projects: [project],
            contactAtMs: 1_000
        ))
        _ = try await outbox.enqueue(text: Self.staleAsk, scope: .focused(nil), nowMs: 2_000)
        let round = try XCTUnwrap(PhoneOutboxCachedRound(id: Self.staleRoundID, atMs: 1_500, you: "Old words", reply: "Old reply"))
        try await outbox.cacheRounds([round], for: .focused(nil))
        XCTAssertTrue(FileManager.default.fileExists(atPath: store.fileURL.path))
        return store
    }

    /// A store reopened for the same identity holds nothing of the old pairing.
    private func assertNothingLeft(_ store: PhoneOutboxStore, hostPin: String, phone: PhoneIdentity,
                                   file: StaticString = #filePath, line: UInt = #line) async throws {
        XCTAssertFalse(FileManager.default.fileExists(atPath: store.fileURL.path), "sealed outbox file left", file: file, line: line)
        let reopened = PhoneOutbox(store: try PhoneOutboxStore.openPerInstall(folder: outboxFolder,
                                                                              identity: identity(hostPin: hostPin, phone: phone)))
        let snapshot = try await reopened.restore()
        XCTAssertTrue(snapshot.pending.isEmpty, "queued asks left", file: file, line: line)
        XCTAssertNil(snapshot.pairingID, "old pairing left", file: file, line: line)
        let rounds = try await reopened.cachedRounds(for: .focused(nil))
        XCTAssertTrue(rounds.isEmpty, "cached history left", file: file, line: line)
    }

    // MARK: - Forget a kept home not opened this launch

    /// Two kept homes; the shown one connects and the other is only listed, so no coordinator exists for it. Forgetting
    /// it from the list must still erase its outbox. At fa46557f `forgetMac(_:)` reaches `purgeOutbox(for:)`, which finds
    /// no coordinator and erases nothing.
    func testForgettingAKeptHomeNotOpenedThisLaunchErasesItsOutbox() async throws {
        let phone = try PhoneIdentity.loadOrCreate()
        let shown = mac(freshPin(), name: "Shown home")
        let listed = mac(freshPin(), name: "Listed home")
        let store = try await seedStaleOutbox(hostPin: listed.pin, phone: phone)
        try PhoneKeptMacsFiles(folder: appSupport).save(PhoneKeptMacs(shown: shown, others: [listed]))

        let model = PhoneModel(loadIdentity: { phone }, protectedDataAvailable: { true })
        self.model = model
        XCTAssertTrue(model.restore())
        XCTAssertEqual(model.kept.others.map(\.pin), [listed.pin])
        XCTAssertEqual(model.connection?.mac.pin, shown.pin)

        model.forgetMac(listed.pin)
        XCTAssertFalse(model.kept.all.contains { $0.pin == listed.pin })
        try await until("the listed home's outbox erased") {
            !FileManager.default.fileExists(atPath: store.fileURL.path)
        }
        try await assertNothingLeft(store, hostPin: listed.pin, phone: phone)
    }

    // MARK: - Delayed purge that never ran

    /// `forgetMac` and `onRemoved` purge in a detached `Task`, after the kept list is already saved without the home. When
    /// the app ends first, no tombstone was written, and no later launch knows the pin. A launch must erase any outbox
    /// whose host is no longer kept. At fa46557f nothing does.
    func testAnOutboxForAHomeNoLongerKeptIsErasedAtLaunch() async throws {
        let phone = try PhoneIdentity.loadOrCreate()
        let shown = mac(freshPin(), name: "Shown home")
        let forgottenPin = freshPin()
        let store = try await seedStaleOutbox(hostPin: forgottenPin, phone: phone)
        // The kept list as `forgetMac` saved it just before the app ended.
        try PhoneKeptMacsFiles(folder: appSupport).save(PhoneKeptMacs(shown: shown))

        let model = PhoneModel(loadIdentity: { phone }, protectedDataAvailable: { true })
        self.model = model
        XCTAssertTrue(model.restore())
        try await until("the forgotten home's outbox erased at launch") {
            !FileManager.default.fileExists(atPath: store.fileURL.path)
        }
        try await assertNothingLeft(store, hostPin: forgottenPin, phone: phone)
    }

    // MARK: - Fresh join with the same pin

    /// The fixture home keeps its key across `remove` and `link`, so the join below is a re-pair with the same pin. No
    /// home is kept and no coordinator is loaded beforehand, as after a relaunch that followed a forget. The new pairing
    /// must start empty, and stay able to queue. At fa46557f the join's `purgeOutbox(for:)` finds no coordinator; then
    /// `connect` reopens the stale file. The old ask and history show, and the first verified grant (a new pairing ID)
    /// marks the home changed for good.
    func testAFreshJoinWithTheSamePinStartsWithAnEmptyOutbox() async throws {
        _ = try await home("remove")
        let invitation = try await home("link")
        let linkText = try XCTUnwrap(invitation["link"] as? String)
        let link = try JoinLink(linkText)
        let phone = try PhoneIdentity.loadOrCreate()
        try PhoneKeptMacsFiles(folder: appSupport).save(PhoneKeptMacs())
        try await seedStaleOutbox(hostPin: link.pin, phone: phone)

        let model = PhoneModel(loadIdentity: { phone }, protectedDataAvailable: { true })
        self.model = model
        XCTAssertTrue(model.restore())
        XCTAssertNil(model.connection)
        model.propose(linkText)
        model.join()
        try await until("joined the fixture home") { !model.busy && model.connection?.mac.pin == link.pin }
        let session = try XCTUnwrap(model.connection)
        let outbox = try XCTUnwrap(model.outbox(for: session))
        try await until("the new pairing's outbox restored") { outbox.isRestored || outbox.storageError != nil }

        XCTAssertNil(outbox.storageError)
        XCTAssertFalse(outbox.pending.contains { $0.text == Self.staleAsk }, "the previous pairing's queued ask came back")
        XCTAssertTrue(outbox.pending.isEmpty)
        XCTAssertNotEqual(outbox.snapshot?.pairingID, "previous-pairing")
        XCTAssertFalse(outbox.snapshot?.projects.contains { $0.id == "stale-project" } ?? false,
                       "the previous pairing's projects came back")
        let cached = await outbox.loadCachedConversationRounds(for: nil)
        XCTAssertFalse(cached.contains { $0.id == Self.staleRoundID }, "the previous pairing's history came back")

        // Once in reach, a verified grant may arrive; it must never find a mismatched pairing left over from before.
        try await until("the fixture home in reach") { session.contact == "in-reach" }
        var settle = PhoneWaitDeadline(10)
        while outbox.snapshot?.pairingID == nil, outbox.offlineReason != .identityChanged, !settle.expired() {
            try await Task.sleep(for: .seconds(PhoneWaitDeadline.tick))
        }
        XCTAssertNotEqual(outbox.offlineReason, .identityChanged, "the re-paired home is blocked as changed")
        XCTAssertNotEqual(outbox.snapshot?.identityBlocked, true)
        XCTAssertFalse(outbox.pending.contains { $0.status == .refused(.homeChanged) })

        model.forgetMac()
        _ = try await home("remove")
    }
}
