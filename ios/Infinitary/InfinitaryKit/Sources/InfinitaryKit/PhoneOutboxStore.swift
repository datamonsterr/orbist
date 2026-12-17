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
    private static let installIDLock = NSLock()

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

    /// Returns a distinct file, per-home staging directory, and key account for a precomputed pairing digest and `installID`.
    public static func forPairing(
        folder: URL,
        digest: String,
        installID: String
    ) -> PhoneOutboxStoreLayout {
        let sanitized = digest.trimmingCharacters(in: .whitespacesAndNewlines)
        return PhoneOutboxStoreLayout(
            folder: folder,
            fileName: "outbox-\(sanitized.prefix(32)).sealed",
            keyAccount: "install-\(installID):pair-\(sanitized)"
        )
    }

    /// Loads or creates a per-install, backup-excluded identifier inside `folder`.
    /// Uninstalling the app removes `folder`, ensuring a fresh install never reuses prior Keychain keys.
    public static func loadOrCreateInstallID(in folder: URL) throws -> String {
        try installIDLock.withLock {
            let fm = FileManager.default
            do {
                try fm.createDirectory(at: folder, withIntermediateDirectories: true)
            } catch {
                throw PhoneOutboxError.storageUnavailable
            }

            var installFile = folder.appendingPathComponent(".outbox-install-id")
            if let existing = try readExistingInstallID(from: &installFile) {
                return existing
            }

            let fresh = UUID().uuidString.lowercased()
            #if os(iOS)
            let options: Data.WritingOptions = [.withoutOverwriting, .completeFileProtectionUntilFirstUserAuthentication]
            #else
            let options: Data.WritingOptions = [.withoutOverwriting]
            #endif
            do {
                try Data(fresh.utf8).write(to: installFile, options: options)
            } catch let error as CocoaError where error.code == .fileWriteFileExists {
                if let raced = try readExistingInstallID(from: &installFile) {
                    return raced
                }
                throw PhoneOutboxError.storageUnavailable
            } catch {
                throw PhoneOutboxError.writeFailed
            }

            do {
                try enforceBackupExclusion(on: &installFile)
            } catch {
                try? fm.removeItem(at: installFile)
                throw error
            }
            return fresh
        }
    }

    /// Loads the existing per-install identifier inside `folder`, or `nil` if none has been created yet.
    public static func existingInstallID(in folder: URL) throws -> String? {
        try installIDLock.withLock {
            var installFile = folder.appendingPathComponent(".outbox-install-id")
            return try readExistingInstallID(from: &installFile)
        }
    }

    /// Removes sealed outbox files and staging directories in `folder` whose layout is not in `keepingLayouts`.
    /// Preserves `.outbox-install-id` and any unrelated files.
    public static func eraseUnkeptFiles(in folder: URL, keepingLayouts: [PhoneOutboxStoreLayout]) throws {
        let fm = FileManager.default
        let entries: [URL]
        do {
            entries = try fm.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
        } catch {
            if isNoSuchFileError(error) {
                return
            }
            throw PhoneOutboxError.storageUnavailable
        }
        let keptFiles = Set(keepingLayouts.map { $0.fileURL.lastPathComponent })
        let keptStagings = Set(keepingLayouts.map { $0.stagingURL.lastPathComponent })
        for url in entries {
            let name = url.lastPathComponent
            let isOutboxFile = name.hasPrefix("outbox-") && name.hasSuffix(".sealed") && !keptFiles.contains(name)
            let isStagingDir = name.hasPrefix(".outbox-") && name.hasSuffix(".sealed.staging") && !keptStagings.contains(name)
            guard isOutboxFile || isStagingDir else { continue }
            do {
                try fm.removeItem(at: url)
            } catch {
                if !isNoSuchFileError(error) {
                    throw PhoneOutboxError.storageUnavailable
                }
            }
        }
    }

    private static func readExistingInstallID(from installFile: inout URL) throws -> String? {
        let raw: Data
        do {
            raw = try Data(contentsOf: installFile)
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile {
            return nil
        } catch {
            if isNoSuchFileError(error) {
                return nil
            }
            throw PhoneOutboxError.storageUnavailable
        }

        guard let decoded = String(data: raw, encoding: .utf8)?
            .trimmingCharacters(in: .whitespacesAndNewlines),
            !decoded.isEmpty
        else {
            throw PhoneOutboxError.storageCorrupt
        }
        try enforceBackupExclusion(on: &installFile)
        return decoded
    }
}

private func isNoSuchFileError(_ error: Error) -> Bool {
    let nsError = error as NSError
    if nsError.domain == NSCocoaErrorDomain &&
        (nsError.code == NSFileReadNoSuchFileError || nsError.code == NSFileNoSuchFileError) {
        return true
    }
    if nsError.domain == NSPOSIXErrorDomain && nsError.code == ENOENT {
        return true
    }
    if let underlying = nsError.userInfo[NSUnderlyingErrorKey] as? Error {
        return isNoSuchFileError(underlying)
    }
    return false
}

private func enforceBackupExclusion(on url: inout URL) throws {
    #if canImport(Darwin)
    var excluded = URLResourceValues()
    excluded.isExcludedFromBackup = true
    do {
        try url.setResourceValues(excluded)
    } catch {
        throw PhoneOutboxError.writeFailed
    }
    #endif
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
        let raw: Data
        do {
            raw = try Data(contentsOf: layout.fileURL)
        } catch {
            if isNoSuchFileError(error) {
                return nil
            }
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
        try enforceBackupExclusion(on: &stages)

        for leftover in (try? FileManager.default.contentsOfDirectory(at: stages, includingPropertiesForKeys: nil)) ?? [] {
            try? FileManager.default.removeItem(at: leftover)
        }

        var staged = stages.appendingPathComponent("\(UUID().uuidString).sealed")
        do {
            #if os(iOS)
            let options: Data.WritingOptions = [.withoutOverwriting, .completeFileProtectionUntilFirstUserAuthentication]
            #else
            let options: Data.WritingOptions = [.withoutOverwriting]
            #endif
            try encoded.write(to: staged, options: options)
            do {
                let handle = try FileHandle(forUpdating: staged)
                defer { try? handle.close() }
                try handle.synchronize()
            } catch {
                throw PhoneOutboxError.writeFailed
            }
            try enforceBackupExclusion(on: &staged)
            guard rename(staged.path, layout.fileURL.path) == 0 else {
                throw PhoneOutboxError.writeFailed
            }
        } catch {
            try? FileManager.default.removeItem(at: staged)
            throw error
        }
    }

    public func erase() throws {
        try removeIfPresent(layout.fileURL)
        try removeIfPresent(layout.stagingURL)
        try sealer.deleteKey()
    }

    private func removeIfPresent(_ url: URL) throws {
        do {
            try FileManager.default.removeItem(at: url)
        } catch {
            if !isNoSuchFileError(error) {
                throw PhoneOutboxError.storageUnavailable
            }
        }
    }
}

#if canImport(CryptoKit) && canImport(Security)
extension PhoneOutboxStoreLayout {
    /// Returns a distinct file, per-home staging directory, and key account for `(identity, installID)` using CryptoKit SHA256.
    public static func forPairing(
        folder: URL,
        identity: PhoneOutboxIdentity,
        installID: String
    ) -> PhoneOutboxStoreLayout {
        let canonical = "\(identity.hostPin)\n\(identity.phonePin)"
        let digest = SHA256.hash(data: Data(canonical.utf8))
            .map { String(format: "%02x", $0) }
            .joined()
        return forPairing(folder: folder, digest: digest, installID: installID)
    }
}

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

    /// Deletes Keychain keys belonging to `installID` whose account is not in `keepingAccounts`.
    /// Queries attributes only so secret key material is never read.
    public static func deleteUnkeptKeys(installID: String, keepingAccounts: Set<String>) throws {
        #if os(iOS)
        let prefix = "install-\(installID):pair-"
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: Self.service,
            kSecAttrSynchronizable as String: false,
            kSecMatchLimit as String: kSecMatchLimitAll,
            kSecReturnAttributes as String: true,
        ]
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound {
            return
        }
        guard status == errSecSuccess, let items = result as? [[String: Any]] else {
            throw PhoneOutboxError.storageUnavailable
        }
        for item in items {
            guard let account = item[kSecAttrAccount as String] as? String,
                  account.hasPrefix(prefix),
                  !keepingAccounts.contains(account) else {
                continue
            }
            try PhoneOutboxKeychainKeyProvider(account: account).deleteKey()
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

    /// Erases any sealed outbox file, staging directory, and Keychain key for `(folder, identity)`
    /// without creating an install ID or Keychain key when none exist.
    public static func erase(folder: URL, identity: PhoneOutboxIdentity) throws {
        guard let installID = try PhoneOutboxStoreLayout.existingInstallID(in: folder) else {
            return
        }
        try PhoneOutboxStore(folder: folder, identity: identity, installID: installID).erase()
    }

    /// Erases outbox files, staging directories, and per-install Keychain keys in `folder`
    /// whose host pin is not in `keepingHostPins` for `phonePin`.
    public static func eraseUnkept(
        folder: URL,
        phonePin: String,
        keeping keepingHostPins: Set<String>
    ) throws {
        guard let installID = try PhoneOutboxStoreLayout.existingInstallID(in: folder) else {
            return
        }
        let keptLayouts = keepingHostPins.compactMap { hostPin -> PhoneOutboxStoreLayout? in
            guard let identity = PhoneOutboxIdentity(hostPin: hostPin, phonePin: phonePin) else { return nil }
            return PhoneOutboxStoreLayout.forPairing(folder: folder, identity: identity, installID: installID)
        }
        try PhoneOutboxStoreLayout.eraseUnkeptFiles(in: folder, keepingLayouts: keptLayouts)
        let keptAccounts = Set(keptLayouts.map(\.keyAccount))
        try PhoneOutboxKeychainKeyProvider.deleteUnkeptKeys(installID: installID, keepingAccounts: keptAccounts)
    }

    public init(folder: URL, identity: PhoneOutboxIdentity, installID: String) {
        let layout = PhoneOutboxStoreLayout.forPairing(folder: folder, identity: identity, installID: installID)
        self.layout = layout
        self.rawStore = PhoneOutboxRawStore(
            layout: layout,
            sealer: PhoneOutboxAESGCMSealer(keyProvider: PhoneOutboxKeychainKeyProvider(account: layout.keyAccount))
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
