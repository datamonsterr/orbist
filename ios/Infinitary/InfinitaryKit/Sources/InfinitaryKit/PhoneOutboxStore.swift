import Foundation
#if canImport(CryptoKit) && canImport(Security)
import CryptoKit
import Security
#endif

/// Seals and opens outbox payloads without creating a new key during read/open.
public protocol PhoneOutboxSealer: Sendable {
    func seal(_ plaintext: Data) throws -> Data
    func open(_ ciphertext: Data) throws -> Data
    func deleteKey() throws
}

/// Per-home, per-pairing file and staging layout for `PhoneOutbox`.
public struct PhoneOutboxStoreLayout: Equatable, Sendable {
    public let folder: URL
    public let fileURL: URL
    public let stagingURL: URL
    public let keyAccount: String

    public init(folder: URL, fileName: String = "outbox.sealed", keyAccount: String = "default") {
        self.folder = folder
        self.fileURL = folder.appendingPathComponent(fileName)
        self.stagingURL = folder.appendingPathComponent(".\(fileName).staging", isDirectory: true)
        self.keyAccount = keyAccount
    }

    /// Returns a distinct file, per-home staging directory, and key account for `(identity, installID)`.
    public static func forPairing(
        folder: URL,
        identity: PhoneOutboxIdentity,
        installID: String
    ) -> PhoneOutboxStoreLayout {
        let canonical = "\(identity.hostPin)\n\(identity.phonePin)"
        let digest = sha256Hex(Data(canonical.utf8))
        return PhoneOutboxStoreLayout(
            folder: folder,
            fileName: "outbox-\(digest.prefix(32)).sealed",
            keyAccount: "install-\(installID):pair-\(digest)"
        )
    }

    /// Loads or creates a per-install, backup-excluded identifier inside `folder`.
    /// Uninstalling the app removes `folder`, ensuring a fresh install never reuses prior Keychain keys.
    public static func loadOrCreateInstallID(in folder: URL) throws -> String {
        let fm = FileManager.default
        try fm.createDirectory(at: folder, withIntermediateDirectories: true)
        var installFile = folder.appendingPathComponent(".outbox-install-id")
        if let existing = try? String(contentsOf: installFile, encoding: .utf8)
            .trimmingCharacters(in: .whitespacesAndNewlines),
           !existing.isEmpty {
            return existing
        }
        let fresh = UUID().uuidString.lowercased()
        #if os(iOS)
        let options: Data.WritingOptions = [.atomic, .completeFileProtection]
        #else
        let options: Data.WritingOptions = [.atomic]
        #endif
        try Data(fresh.utf8).write(to: installFile, options: options)
        var excluded = URLResourceValues()
        excluded.isExcludedFromBackup = true
        try? installFile.setResourceValues(excluded)
        return fresh
    }

    static func sha256Hex(_ data: Data) -> String {
        let k: [UInt32] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
            0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
            0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
            0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
            0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
            0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
            0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
        ]
        var h: [UInt32] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
            0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
        ]
        var bytes = [UInt8](data)
        let bitLen = UInt64(bytes.count) * 8
        bytes.append(0x80)
        while bytes.count % 64 != 56 { bytes.append(0) }
        for shift in stride(from: 56, through: 0, by: -8) {
            bytes.append(UInt8((bitLen >> shift) & 0xff))
        }
        var w = [UInt32](repeating: 0, count: 64)
        for chunk in stride(from: 0, to: bytes.count, by: 64) {
            for i in 0..<16 {
                let b = chunk + i * 4
                w[i] = (UInt32(bytes[b]) << 24) | (UInt32(bytes[b + 1]) << 16)
                    | (UInt32(bytes[b + 2]) << 8) | UInt32(bytes[b + 3])
            }
            for i in 16..<64 {
                let s0 = (w[i - 15] >> 7 | w[i - 15] << 25) ^ (w[i - 15] >> 18 | w[i - 15] << 14) ^ (w[i - 15] >> 3)
                let s1 = (w[i - 2] >> 17 | w[i - 2] << 15) ^ (w[i - 2] >> 19 | w[i - 2] << 13) ^ (w[i - 2] >> 10)
                w[i] = w[i - 16] &+ s0 &+ w[i - 7] &+ s1
            }
            var a = h[0], b = h[1], c = h[2], d = h[3], e = h[4], f = h[5], g = h[6], hh = h[7]
            for i in 0..<64 {
                let S1 = (e >> 6 | e << 26) ^ (e >> 11 | e << 21) ^ (e >> 25 | e << 7)
                let ch = (e & f) ^ ((~e) & g)
                let temp1 = hh &+ S1 &+ ch &+ k[i] &+ w[i]
                let S0 = (a >> 2 | a << 30) ^ (a >> 13 | a << 19) ^ (a >> 22 | a << 10)
                let maj = (a & b) ^ (a & c) ^ (b & c)
                let temp2 = S0 &+ maj
                hh = g; g = f; f = e; e = d &+ temp1; d = c; c = b; b = a; a = temp1 &+ temp2
            }
            h[0] = h[0] &+ a; h[1] = h[1] &+ b; h[2] = h[2] &+ c; h[3] = h[3] &+ d
            h[4] = h[4] &+ e; h[5] = h[5] &+ f; h[6] = h[6] &+ g; h[7] = h[7] &+ hh
        }
        return h.map { String(format: "%08x", $0) }.joined()
    }
}

/// Atomic, per-home-staged, backup-excluded file backing store parameterized by `PhoneOutboxSealer`.
public struct PhoneOutboxRawStore: PhoneOutboxBackingStore, Sendable {
    private struct SealedEnvelope: Codable {
        let version: Int
        let combined: Data
    }

    public let layout: PhoneOutboxStoreLayout
    private let sealer: any PhoneOutboxSealer

    public init(layout: PhoneOutboxStoreLayout, sealer: any PhoneOutboxSealer) {
        self.layout = layout
        self.sealer = sealer
    }

    public func load() throws -> Data? {
        guard FileManager.default.fileExists(atPath: layout.fileURL.path) else {
            return nil
        }
        let raw: Data
        do {
            raw = try Data(contentsOf: layout.fileURL)
        } catch {
            throw PhoneOutboxError.storageUnavailable
        }

        let envelope: SealedEnvelope
        do {
            envelope = try JSONDecoder().decode(SealedEnvelope.self, from: raw)
        } catch {
            throw PhoneOutboxError.storageCorrupt
        }
        guard envelope.version == 1 else {
            throw PhoneOutboxError.storageCorrupt
        }

        return try sealer.open(envelope.combined)
    }

    public func save(_ data: Data) throws {
        let combined = try sealer.seal(data)
        let encoded = try JSONEncoder().encode(SealedEnvelope(version: 1, combined: combined))

        var stages = layout.stagingURL
        try FileManager.default.createDirectory(at: stages, withIntermediateDirectories: true)
        var excluded = URLResourceValues()
        excluded.isExcludedFromBackup = true
        try? stages.setResourceValues(excluded)

        for leftover in (try? FileManager.default.contentsOfDirectory(at: stages, includingPropertiesForKeys: nil)) ?? [] {
            try? FileManager.default.removeItem(at: leftover)
        }

        var staged = stages.appendingPathComponent("\(UUID().uuidString).sealed")
        do {
            #if os(iOS)
            let options: Data.WritingOptions = [.withoutOverwriting, .completeFileProtection]
            #else
            let options: Data.WritingOptions = [.withoutOverwriting]
            #endif
            try encoded.write(to: staged, options: options)
            try? staged.setResourceValues(excluded)
            guard rename(staged.path, layout.fileURL.path) == 0 else {
                throw PhoneOutboxError.writeFailed
            }
        } catch {
            try? FileManager.default.removeItem(at: staged)
            throw error
        }
    }

    public func erase() throws {
        let fm = FileManager.default
        if fm.fileExists(atPath: layout.fileURL.path) {
            try fm.removeItem(at: layout.fileURL)
        }
        if fm.fileExists(atPath: layout.stagingURL.path) {
            try? fm.removeItem(at: layout.stagingURL)
        }
        try sealer.deleteKey()
    }
}

#if canImport(CryptoKit) && canImport(Security)
/// Provides the 256-bit AES-GCM key protecting `PhoneOutboxStore`.
public protocol PhoneOutboxKeyProvider: Sendable {
    func loadKey() throws -> SymmetricKey?
    func loadOrCreateKey() throws -> SymmetricKey
    func deleteKey() throws
}

/// Per-install, non-migrating Keychain key provider limited to this app and this device only.
public struct PhoneOutboxKeychainKeyProvider: PhoneOutboxKeyProvider, Sendable {
    public static let service = "dev.orbist.ios.phone-outbox-key"
    public let account: String

    public init(account: String) {
        self.account = account
    }

    public func loadKey() throws -> SymmetricKey? {
        #if os(iOS)
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: account,
            kSecAttrSynchronizable as String: false,
            kSecReturnData as String: true,
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecSuccess, let data = item as? Data, data.count == 32 {
            return SymmetricKey(data: data)
        }
        if status == errSecItemNotFound {
            return nil
        }
        throw PhoneOutboxError.storageUnavailable
        #else
        throw PhoneOutboxError.storageUnavailable
        #endif
    }

    public func loadOrCreateKey() throws -> SymmetricKey {
        if let existing = try loadKey() {
            return existing
        }
        #if os(iOS)
        let key = SymmetricKey(size: .bits256)
        let raw = key.withUnsafeBytes { Data($0) }
        let addQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: account,
            kSecAttrSynchronizable as String: false,
            kSecValueData as String: raw,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let addStatus = SecItemAdd(addQuery as CFDictionary, nil)
        guard addStatus == errSecSuccess else {
            throw PhoneOutboxError.storageUnavailable
        }
        return key
        #else
        throw PhoneOutboxError.storageUnavailable
        #endif
    }

    public func deleteKey() throws {
        #if os(iOS)
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: account,
            kSecAttrSynchronizable as String: false,
        ]
        let status = SecItemDelete(query as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw PhoneOutboxError.storageUnavailable
        }
        #endif
    }
}

private struct PhoneOutboxAESGCMSealer: PhoneOutboxSealer {
    let keyProvider: any PhoneOutboxKeyProvider

    func seal(_ plaintext: Data) throws -> Data {
        let key = try keyProvider.loadOrCreateKey()
        guard let combined = try? AES.GCM.seal(plaintext, using: key).combined else {
            throw PhoneOutboxError.writeFailed
        }
        return combined
    }

    func open(_ ciphertext: Data) throws -> Data {
        guard let key = try keyProvider.loadKey() else {
            throw PhoneOutboxError.storageUnavailable
        }
        do {
            let box = try AES.GCM.SealedBox(combined: ciphertext)
            return try AES.GCM.open(box, using: key)
        } catch {
            throw PhoneOutboxError.storageUnavailable
        }
    }

    func deleteKey() throws {
        try keyProvider.deleteKey()
    }
}

/// Encrypted, atomic, no-backup local file store for `PhoneOutbox`.
public struct PhoneOutboxStore: PhoneOutboxBackingStore, Sendable {
    public let layout: PhoneOutboxStoreLayout
    public var folder: URL { layout.folder }
    public var fileURL: URL { layout.fileURL }
    public var stagingURL: URL { layout.stagingURL }
    private let rawStore: PhoneOutboxRawStore

    public static func openPerInstall(folder: URL, identity: PhoneOutboxIdentity) throws -> PhoneOutboxStore {
        let installID = try PhoneOutboxStoreLayout.loadOrCreateInstallID(in: folder)
        return PhoneOutboxStore(folder: folder, identity: identity, installID: installID)
    }

    public init(folder: URL, identity: PhoneOutboxIdentity, installID: String) {
        let layout = PhoneOutboxStoreLayout.forPairing(folder: folder, identity: identity, installID: installID)
        self.layout = layout
        self.rawStore = PhoneOutboxRawStore(
            layout: layout,
            sealer: PhoneOutboxAESGCMSealer(keyProvider: PhoneOutboxKeychainKeyProvider(account: layout.keyAccount))
        )
    }

    public init(folder: URL, appIdentity: String) {
        let digest = PhoneOutboxStoreLayout.sha256Hex(Data(appIdentity.utf8))
        self.init(
            folder: folder,
            fileName: "outbox-\(digest.prefix(32)).sealed",
            keyProvider: PhoneOutboxKeychainKeyProvider(account: appIdentity)
        )
    }

    public init(folder: URL, fileName: String = "outbox.sealed", keyProvider: any PhoneOutboxKeyProvider) {
        let layout = PhoneOutboxStoreLayout(folder: folder, fileName: fileName, keyAccount: fileName)
        self.layout = layout
        self.rawStore = PhoneOutboxRawStore(layout: layout, sealer: PhoneOutboxAESGCMSealer(keyProvider: keyProvider))
    }

    public func load() throws -> Data? {
        try rawStore.load()
    }

    public func save(_ data: Data) throws {
        try rawStore.save(data)
    }

    public func erase() throws {
        try rawStore.erase()
    }
}
#endif
