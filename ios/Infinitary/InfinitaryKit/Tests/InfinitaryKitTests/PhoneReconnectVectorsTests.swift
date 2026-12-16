import Foundation
import Security
import Testing
@testable import InfinitaryKit

struct PhoneReconnectVectorsTests {
    private func loadRoot() throws -> [String: Any] {
        let url = try #require(Bundle.module.url(forResource: "reconnect_vectors", withExtension: "json", subdirectory: "Fixtures"))
        let object = try JSONSerialization.jsonObject(with: Data(contentsOf: url))
        let root = try #require(object as? [String: Any])
        #expect(root["schema"] as? String == "orbist-reconnect-conformance/1")
        return root
    }

    @Test func pinnedIdentitySuccessAndRefusalVectors() throws {
        let root = try loadRoot()
        let section = try #require(root["pinned_identity"] as? [String: Any])
        let certBase64 = try #require(section["certificate_der_base64"] as? String)
        let expectedPin = try #require(section["expected_pin"] as? String)
        let wrongPin = try #require(section["wrong_pin"] as? String)

        let certData = try #require(Data(base64Encoded: certBase64))
        let cert = try #require(SecCertificateCreateWithData(nil, certData as CFData))
        #expect(PhoneIdentity.pin(of: cert) == expectedPin)
        #expect(PhoneIdentity.pin(of: cert) != wrongPin)
        #expect(JoinLink.validKey(expectedPin))

        let validLinks = try #require(section["valid_join_links"] as? [[String: Any]])
        for entry in validLinks {
            let text = try #require(entry["link"] as? String)
            let link = try JoinLink(text)
            #expect(link.kind == entry["expected_kind"] as? String)
            #expect(link.pin == entry["expected_pin"] as? String)
            #expect(link.code == entry["expected_code"] as? String)
            #expect(link.addresses == entry["expected_addresses"] as? [String])
            #expect(link.routes == entry["expected_routes"] as? [String])
            let firstAddress = try #require(link.addresses.first)
            #expect(try JoinLink.url(firstAddress, path: PhoneContract.pairPath).absoluteString == entry["expected_pair_url"] as? String)
            #expect(try JoinLink.url(firstAddress, path: PhoneContract.connectionPath, websocket: true).absoluteString == entry["expected_ws_url"] as? String)
        }

        let refusedLinks = try #require(section["refused_join_links"] as? [[String: Any]])
        for entry in refusedLinks {
            let text = try #require(entry["link"] as? String)
            let kind = try #require(entry["error_kind"] as? String)
            do {
                _ = try JoinLink(text)
                Issue.record("Expected JoinLink refusal for \(entry["name"] as? String ?? text)")
            } catch let error as PhoneError {
                switch (kind, error) {
                case ("damaged", .damagedLink), ("unsupported", .unsupportedLink):
                    break
                default:
                    Issue.record("Unexpected PhoneError \(error) for expected kind \(kind)")
                }
            }
        }

        let refusedAddresses = try #require(section["refused_addresses"] as? [String])
        for address in refusedAddresses {
            #expect(throws: PhoneError.self) {
                try JoinLink.url(address, path: PhoneContract.pairPath)
            }
        }
    }

    @Test func framingContractPartsAndUtf8Limits() throws {
        let root = try loadRoot()
        let section = try #require(root["framing"] as? [String: Any])
        #expect(section["max_frame_bytes"] as? Int == PhoneContract.maxFrameBytes)

        let contractFrames = try #require(section["contract_frames"] as? [String: Any])
        let validFrames = try #require(contractFrames["valid"] as? [[String: Any]])
        for entry in validFrames {
            let raw = try #require(entry["raw"] as? String)
            let kind = try #require(entry["kind"] as? String)
            var reads: [Int: String] = [:]
            if let id = entry["id"] as? Int, let readChannel = entry["read_channel"] as? String {
                reads[id] = readChannel
            }
            let frame = try PhoneFrame.read(Data(raw.utf8), reads: reads)
            #expect(frame.frame["t"] as? String == kind)
            if let boardSeq = entry["board_seq"] as? Int {
                let board = try frame.board()
                #expect(board.seq == boardSeq)
                #expect(board.tasks.map(\.id) == entry["task_ids"] as? [String])
            }
            if let deltaBase = entry["delta_base_seq"] as? Int, let deltaSeq = entry["delta_seq"] as? Int {
                let delta = try frame.delta()
                #expect(delta.baseSeq == deltaBase)
                #expect(delta.seq == deltaSeq)
            }
        }

        let refusedWire = try #require(contractFrames["refused_wire"] as? [[String: Any]])
        for entry in refusedWire {
            let name = try #require(entry["name"] as? String)
            let raw = try #require(entry["raw"] as? String)
            if name == "not_json" || name == "array_not_object" {
                #expect(throws: (any Error).self) {
                    try PhoneFrame.read(Data(raw.utf8), reads: [:])
                }
            }
        }

        let refusedPayloads = try #require(contractFrames["refused_payload_decode"] as? [[String: Any]])
        for entry in refusedPayloads {
            let raw = try #require(entry["raw"] as? String)
            let channel = try #require(entry["channel"] as? String)
            let frame = try PhoneFrame.read(Data(raw.utf8), reads: [:])
            if channel == "inf:tasks" {
                #expect(throws: PhoneError.self) { try frame.board() }
            } else if channel == "inf:tasks:delta" {
                #expect(throws: PhoneError.self) { try frame.delta() }
            }
        }

        let frameParts = try #require(section["frame_parts"] as? [String: Any])
        let validParts = try #require(frameParts["valid"] as? [[String: Any]])
        for entry in validParts {
            var parts = PhoneParts()
            if let header = entry["header"] as? String {
                #expect(try parts.read(header) == nil)
            }
            let pieces = try #require(entry["pieces"] as? [String])
            for piece in pieces.dropLast() {
                #expect(try parts.read(piece) == nil)
            }
            let lastPiece = try #require(pieces.last)
            let whole = try parts.read(lastPiece)
            let expected = try #require(entry["expected"] as? String)
            #expect(whole == expected)
            #expect(expected.utf8.count == entry["expected_utf8_bytes"] as? Int)
        }

        let refusedParts = try #require(frameParts["refused"] as? [[String: Any]])
        for entry in refusedParts {
            var parts = PhoneParts()
            let messages = try #require(entry["messages"] as? [String])
            #expect(throws: PhoneError.self) {
                for message in messages {
                    _ = try parts.read(message)
                }
            }
        }

        let utf8Cases = try #require(section["utf8_byte_limits"] as? [[String: Any]])
        for entry in utf8Cases {
            let text = try #require(entry["text"] as? String)
            let limit = try #require(entry["limit"] as? Int)
            let over = try #require(entry["over_limit"] as? Bool)
            #expect((text.utf8.count > limit) == over)
        }
    }

    @Test func pathPrecedenceTailscaleAndDialSchedule() throws {
        let root = try loadRoot()
        let section = try #require(root["path_precedence"] as? [String: Any])
        let tsLeadMs = try #require(section["tailscale_lead_ms"] as? Int)
        let privateLeadMs = try #require(section["private_lead_ms"] as? Int)
        #expect(PhoneTailscaleRoutePolicy.tailscaleLead == .milliseconds(tsLeadMs))

        let privateCases = try #require(section["is_private_cases"] as? [[String: Any]])
        for entry in privateCases {
            let address = try #require(entry["address"] as? String)
            let expected = try #require(entry["expected"] as? Bool)
            #expect(PhoneAddresses.isPrivate(address) == expected)
        }

        let tsCases = try #require(section["is_tailscale_cases"] as? [[String: Any]])
        for entry in tsCases {
            let address = try #require(entry["address"] as? String)
            let expected = try #require(entry["expected"] as? Bool)
            #expect(PhoneTailscaleRoutePolicy.isTailscaleAddress(address) == expected)
        }

        let preferredCases = try #require(section["preferred_cases"] as? [[String: Any]])
        for entry in preferredCases {
            let input = try #require(entry["input"] as? [String])
            let expected = try #require(entry["expected"] as? [String])
            let expectedTs = try #require(entry["expected_tailscale"] as? [String])
            #expect(PhoneAddresses.preferred(input) == expected)
            #expect(PhoneTailscaleRoutePolicy.tailscaleAddresses(from: input) == expectedTs)
        }

        let schedules = try #require(section["dial_schedules"] as? [[String: Any]])
        for entry in schedules {
            let addresses = try #require(entry["addresses"] as? [String])
            let enabled = try #require(entry["tailscale_enabled"] as? Bool)
            let expectedRaw = try #require(entry["expected_attempts"] as? [[String: Any]])
            let expected = try expectedRaw.map { item -> PhoneTailscaleRoutePolicy.ScheduledAttempt in
                PhoneTailscaleRoutePolicy.ScheduledAttempt(
                    address: try #require(item["address"] as? String),
                    delay: .milliseconds(try #require(item["delay_ms"] as? Int)),
                    overTailscale: try #require(item["over_tailscale"] as? Bool)
                )
            }
            let actual = PhoneTailscaleRoutePolicy.attemptSchedule(
                addresses: addresses,
                tailscaleEnabled: enabled,
                privateLead: .milliseconds(privateLeadMs)
            )
            #expect(actual == expected)
        }

        let standbySection = try #require(section["standby_list_filtering"] as? [String: Any])
        let standbys = try #require(PhoneStandby.list(standbySection["raw"]))
        #expect(standbys.map(\.deviceID) == standbySection["expected_ids"] as? [String])
        #expect(standbys.first?.listens == standbySection["expected_first_listens"] as? [String])
    }

    @Test func cursorGenerationFencingAndBoardDeltas() throws {
        let root = try loadRoot()
        let section = try #require(root["cursor_and_generation"] as? [String: Any])
        let fencing = try #require(section["generation_fencing"] as? [String: Any])
        let initial = try #require(fencing["initial_mac"] as? [String: Any])
        let baseAddresses = try #require(initial["addresses"] as? [String])
        let basePin = try #require(initial["pin"] as? String)
        let baseDeviceID = try #require(initial["deviceID"] as? String)
        let baseName = try #require(initial["name"] as? String)

        let cases = try #require(fencing["cases"] as? [[String: Any]])
        for entry in cases {
            let knownNumber = entry["known_home_number"] as? Int
            let knownTakeOver = entry["known_takeover"] as? String
            let welcomeNumber = entry["welcome_home_number"] as? Int
            let welcomeTakeOver = entry["welcome_takeover"] as? String
            let expectedAccepted = try #require(entry["accepted"] as? Bool)
            let expectedSecondHome = try #require(entry["second_home"] as? Bool)

            let mac = JoinedMac(
                addresses: baseAddresses,
                pin: basePin,
                deviceID: baseDeviceID,
                name: baseName,
                homeNumber: knownNumber,
                takeOver: knownTakeOver
            )
            var frame: [String: Any] = ["t": "welcome", "epoch": "e1", "seq": 1, "catchUp": "reload"]
            if let welcomeNumber { frame["homeNumber"] = welcomeNumber }
            if let welcomeTakeOver { frame["takeOver"] = welcomeTakeOver }

            let number = PhoneHomeMove.number(inWelcome: frame)
            let numberAccepted = PhoneHomeMove.accepts(welcome: number, known: mac.homeNumber)
            let secondHome = PhoneTakeOver.secondHome(frame, mac: mac)
            #expect(secondHome == expectedSecondHome)
            #expect((numberAccepted && !secondHome) == expectedAccepted)

            if expectedAccepted, let welcomeNumber, let knownNumber, welcomeNumber > knownNumber, welcomeTakeOver == nil {
                #expect(PhoneTakeOver.welcomed(mac, frame: frame)?.takeOver == nil)
            }
        }

        let deltas = try #require(section["board_deltas"] as? [String: Any])
        let decoder = JSONDecoder()
        let baseBoard = try decoder.decode(PhoneBoard.self, from: JSONSerialization.data(withJSONObject: try #require(deltas["base_board"])))
        let contiguous = try decoder.decode(PhoneBoardDelta.self, from: JSONSerialization.data(withJSONObject: try #require(deltas["contiguous_delta"])))
        let stale = try decoder.decode(PhoneBoardDelta.self, from: JSONSerialization.data(withJSONObject: try #require(deltas["stale_delta"])))
        let gap = try decoder.decode(PhoneBoardDelta.self, from: JSONSerialization.data(withJSONObject: try #require(deltas["gap_delta"])))

        let afterContiguous = try #require(baseBoard.applying(contiguous))
        #expect(afterContiguous.seq == deltas["expected_after_contiguous_seq"] as? Int)
        #expect(afterContiguous.tasks.map(\.id) == deltas["expected_after_contiguous_task_ids"] as? [String])

        let afterStale = try #require(baseBoard.applying(stale))
        #expect(afterStale.seq == deltas["expected_after_stale_seq"] as? Int)
        #expect(afterStale.tasks.map(\.id) == deltas["expected_after_stale_task_ids"] as? [String])

        #expect(baseBoard.applying(gap) == nil)
        #expect(baseBoard.applying(run: [stale, contiguous])?.seq == deltas["expected_after_contiguous_seq"] as? Int)
        #expect(baseBoard.applying(run: [contiguous, gap]) == nil)
    }
}
