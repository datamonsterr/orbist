/// The contract change names a home's welcome lists (docs/contract.md, "Two lists of names"): `changes` holds the
/// names a build from before the second list may know, and `laterChanges` every name added since. A feature that
/// waits for a name finds it in either.
public enum PhoneChangeNames {
    public static func listed(inWelcome frame: [String: Any]) -> [String] {
        (frame["changes"] as? [String] ?? []) + (frame["laterChanges"] as? [String] ?? [])
    }
}
