import Foundation

/// The `halterio://pair?…` link a host's QR code carries (remote-control.md
/// §4.1), parsed as strictly as `crates/remote/src/offer.rs::Offer::parse`.
/// Read from untrusted input (a scanned image, a pasted link).
struct PairingOffer: Sendable, Hashable {
    static let prefix = "halterio://pair?"
    static let maxLength = 2048
    static let maxNameBytes = 128
    static let maxAddresses = 8
    static let protocolVersion = 1

    var deviceID: String
    var name: String
    /// The host's static key, pinned for the handshake.
    var hostKey: Data
    /// The 32-byte pairing secret. Never logged or shown.
    var secret: Data
    var addresses: [String]
    var expiresAt: Date

    func isExpired(now: Date = .now) -> Bool { now >= expiresAt }

    /// Where a scanned, pasted or opened link leads (M-02): to a confirmation,
    /// never straight to pairing.
    enum Start: Equatable {
        /// Show the computer's name and key; pair only when the person says so.
        case confirm(PairingOffer, uri: String)
        case refused(String)
    }

    /// A link from the scanner, the clipboard or another app → what the pairing screen shows first.
    static func start(_ text: String, now: Date = .now) -> Start {
        let uri = text.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            let offer = try parse(uri)
            if offer.isExpired(now: now) { return .refused("That code has expired. Start pairing again on the computer.") }
            return .confirm(offer, uri: uri)
        } catch {
            return .refused(error.localizedDescription)
        }
    }

    enum ParseError: Error, Equatable, LocalizedError {
        case tooLong
        case invalid(String)

        var errorDescription: String? {
            switch self {
            case .tooLong: "That code is too long to be a Halterio pairing code."
            case let .invalid(why): "That isn’t a valid Halterio pairing code (\(why))."
            }
        }
    }

    /// Unknown parameters are ignored so newer hosts can add some; a missing,
    /// repeated or malformed known one is an error.
    static func parse(_ uri: String) throws(ParseError) -> PairingOffer {
        guard uri.utf8.count <= maxLength else { throw .tooLong }
        guard uri.hasPrefix(prefix) else { throw .invalid("not a halterio://pair link") }
        let query = uri.dropFirst(prefix.count)
        let keys = ["v", "d", "n", "k", "s", "a", "e"]
        var fields: [String: Substring] = [:]
        for pair in query.split(separator: "&", omittingEmptySubsequences: false) {
            let parts = pair.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
            let key = String(parts[0])
            guard keys.contains(key) else { continue }
            if fields[key] != nil { throw .invalid("`\(key)` given twice") }
            fields[key] = parts.count > 1 ? parts[1] : ""
        }
        func field(_ key: String) throws(ParseError) -> Substring {
            guard let value = fields[key] else { throw .invalid("missing `\(key)`") }
            return value
        }

        guard let version = Int(try field("v")) else { throw .invalid("bad version") }
        guard version == protocolVersion else { throw .invalid("unsupported version \(version)") }
        let deviceID = try percentDecode(try field("d"))
        guard !deviceID.isEmpty, deviceID.utf8.count <= maxNameBytes else { throw .invalid("bad device id") }
        guard let name = cleanLabel(try percentDecode(try field("n")), maxBytes: maxNameBytes) else { throw .invalid("bad host name") }
        guard let hostKey = key32(try field("k")) else { throw .invalid("bad host key") }
        guard let secret = key32(try field("s")) else { throw .invalid("bad secret") }
        var addresses: [String] = []
        for raw in try field("a").split(separator: ",") where !raw.isEmpty {
            let address = try percentDecode(raw)
            guard validAddress(address) else { throw .invalid("bad address") }
            addresses.append(address)
        }
        guard addresses.count <= maxAddresses else { throw .invalid("too many addresses") }
        guard let expiry = UInt64(try field("e")) else { throw .invalid("bad expiry") }
        return PairingOffer(
            deviceID: deviceID, name: name, hostKey: hostKey, secret: secret,
            addresses: addresses, expiresAt: Date(timeIntervalSince1970: TimeInterval(expiry))
        )
    }

    /// Trimmed, control characters removed, 1…`maxBytes` bytes.
    static func cleanLabel(_ text: String, maxBytes: Int) -> String? {
        let cleaned = String(text.unicodeScalars.filter { !CharacterSet.controlCharacters.contains($0) }.map(Character.init))
            .trimmingCharacters(in: .whitespaces)
        return !cleaned.isEmpty && cleaned.utf8.count <= maxBytes ? cleaned : nil
    }

    /// `host:port`, `[v6]:port` or `name:port`, port 1–65535.
    static func validAddress(_ address: String) -> Bool {
        guard let colon = address.lastIndex(of: ":") else { return false }
        let host = address[..<colon]
        guard let port = UInt16(address[address.index(after: colon)...]), port != 0 else { return false }
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-.:[]%_"))
        return !host.isEmpty && host.utf8.count <= 253
            && host.unicodeScalars.allSatisfy { $0.isASCII && allowed.contains($0) }
    }

    static func key32(_ text: Substring) -> Data? {
        var base64 = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        guard !base64.contains("=") else { return nil }
        base64 += String(repeating: "=", count: (4 - base64.count % 4) % 4)
        guard let data = Data(base64Encoded: base64), data.count == 32 else { return nil }
        return data
    }

    /// `%XX` escapes (exactly two hex digits) and `+` as space; UTF-8 only.
    static func percentDecode(_ text: Substring) throws(ParseError) -> String {
        var out: [UInt8] = []
        let bytes = Array(text.utf8)
        var i = 0
        while i < bytes.count {
            switch bytes[i] {
            case UInt8(ascii: "%"):
                // Two hex digits exactly; a sign isn't one (security review R-10).
                guard i + 2 < bytes.count, let high = hexValue(bytes[i + 1]), let low = hexValue(bytes[i + 2]) else {
                    throw .invalid("bad percent escape")
                }
                out.append(high << 4 | low)
                i += 3
            case UInt8(ascii: "+"):
                out.append(UInt8(ascii: " "))
                i += 1
            default:
                out.append(bytes[i])
                i += 1
            }
        }
        guard let string = String(validating: out, as: UTF8.self) else { throw .invalid("not UTF-8") }
        return string
    }

    private static func hexValue(_ byte: UInt8) -> UInt8? {
        switch byte {
        case UInt8(ascii: "0") ... UInt8(ascii: "9"): byte - UInt8(ascii: "0")
        case UInt8(ascii: "a") ... UInt8(ascii: "f"): byte - UInt8(ascii: "a") + 10
        case UInt8(ascii: "A") ... UInt8(ascii: "F"): byte - UInt8(ascii: "A") + 10
        default: nil
        }
    }
}

/// The 12-character code typed on devices without a camera: 60 bits as
/// Crockford base32, `XXXX-XXXX-XXXX` (`offer.rs::PairingCode`).
struct PairingCode: Sendable, Hashable, CustomStringConvertible {
    static let alphabet = Array("0123456789ABCDEFGHJKMNPQRSTVWXYZ")
    static let length = 12

    let value: UInt64

    /// Case-insensitive; hyphens and spaces ignored; `O`→0 and `I`/`L`→1.
    static func parse(_ text: String) -> PairingCode? {
        var value: UInt64 = 0
        var count = 0
        for character in text.uppercased() {
            let digit: Int
            switch character {
            case "-", " ": continue
            case "O": digit = 0
            case "I", "L": digit = 1
            default:
                guard let index = alphabet.firstIndex(of: character) else { return nil }
                digit = index
            }
            count += 1
            if count > length { break }
            value = value << 5 | UInt64(digit)
        }
        return count == length ? PairingCode(value: value) : nil
    }

    var description: String {
        var out = ""
        for i in 0 ..< Self.length {
            if i > 0, i % 4 == 0 { out.append("-") }
            let shift = UInt64(5 * (Self.length - 1 - i))
            out.append(Self.alphabet[Int((value >> shift) & 31)])
        }
        return out
    }

    /// Reformat partial input as the person types: uppercase, grouped by four.
    static func format(_ text: String) -> String {
        let characters = text.uppercased().filter { $0 != "-" && $0 != " " }.prefix(length)
        var out = ""
        for (index, character) in characters.enumerated() {
            if index > 0, index % 4 == 0 { out.append("-") }
            out.append(character)
        }
        return out
    }
}
