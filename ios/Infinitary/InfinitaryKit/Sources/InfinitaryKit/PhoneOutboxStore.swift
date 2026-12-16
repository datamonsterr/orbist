import Foundation

#if canImport(CryptoKit) && canImport(Security)
import CryptoKit
import Security

/// Provides the 256-bit AES-GCM key protecting `PhoneOutboxStore`.
public protocol PhoneOutboxKeyProvider: Sendable {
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

    public func loadOrCreateKey() throws -> SymmetricKey {
        #if os(iOS)
        let baseQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrAccount as String: account,
            kSecAttrSynchronizable as String: false,
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(
            baseQuery.merging([kSecReturnData as String: true]) { $1 } as CFDictionary,
            &item
        )
        if status == errSecSuccess, let data = item as? Data, data.count == 32 {
            return SymmetricKey(data: data)
        }
        guard status == errSecItemNotFound else {
            throw PhoneOutboxError.storageUnavailable
        }

        let key = SymmetricKey(size: .bits256)
        let raw = key.withUnsafeBytes { Data($0) }
        let addQuery = baseQuery.merging([
            kSecValueData as String: raw,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]) { $1 }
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

/// Encrypted, atomic, no-backup local file store for `PhoneOutbox`.
public struct PhoneOutboxStore: PhoneOutboxBackingStore, Sendable {
    private struct SealedEnvelope: Codable {
        let version: Int
        let combined: Data
    }

    public let folder: URL
    public let fileURL: URL
    public let stagingURL: URL
    private let keyProvider: any PhoneOutboxKeyProvider

    public init(folder: URL, appIdentity: String) {
        let digest = SHA256.hash(data: Data(appIdentity.utf8))
        let suffix = digest.prefix(8).map { String(format: "%02x", $0) }.joined()
        self.init(
            folder: folder,
            fileName: "outbox-\(suffix).sealed",
            keyProvider: PhoneOutboxKeychainKeyProvider(account: appIdentity)
        )
    }

    public init(folder: URL, fileName: String = "outbox.sealed", keyProvider: any PhoneOutboxKeyProvider) {
        self.folder = folder
        self.fileURL = folder.appendingPathComponent(fileName)
        self.stagingURL = folder.appendingPathComponent("OutboxStaging", isDirectory: true)
        self.keyProvider = keyProvider
    }

    public func load() throws -> Data? {
        guard FileManager.default.fileExists(atPath: fileURL.path) else {
            return nil
        }
        let raw: Data
        do {
            raw = try Data(contentsOf: fileURL)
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

        let key = try keyProvider.loadOrCreateKey()
        do {
            let box = try AES.GCM.SealedBox(combined: envelope.combined)
            return try AES.GCM.open(box, using: key)
        } catch {
            throw PhoneOutboxError.storageUnavailable
        }
    }

    public func save(_ data: Data) throws {
        let key = try keyProvider.loadOrCreateKey()
        guard let combined = try? AES.GCM.seal(data, using: key).combined else {
            throw PhoneOutboxError.writeFailed
        }
        let encoded = try JSONEncoder().encode(SealedEnvelope(version: 1, combined: combined))

        var stages = stagingURL
        try FileManager.default.createDirectory(at: stages, withIntermediateDirectories: true)
        var excluded = URLResourceValues()
        excluded.isExcludedFromBackup = true
        try stages.setResourceValues(excluded)

        for leftover in (try? FileManager.default.contentsOfDirectory(at: stages, includingPropertiesForKeys: nil)) ?? [] {
            try? FileManager.default.removeItem(at: leftover)
        }

        var staged = stages.appendingPathComponent("\(UUID().uuidString).sealed")
        do {
            #if os(iOS)
            let options: Data.WritingOptions = [.withoutOverwriting, .completeFileProtection]
            #elseif os(macOS)
            let options: Data.WritingOptions = [.withoutOverwriting]
            #else
            let options: Data.WritingOptions = [.withoutOverwriting]
            #endif
            try encoded.write(to: staged, options: options)
            try staged.setResourceValues(excluded)
            guard rename(staged.path, fileURL.path) == 0 else {
                throw PhoneOutboxError.writeFailed
            }
        } catch {
            try? FileManager.default.removeItem(at: staged)
            throw error
        }
    }

    public func erase() throws {
        let fm = FileManager.default
        if fm.fileExists(atPath: fileURL.path) {
            try fm.removeItem(at: fileURL)
        }
        if fm.fileExists(atPath: stagingURL.path) {
            try? fm.removeItem(at: stagingURL)
        }
    }
}
#endif
