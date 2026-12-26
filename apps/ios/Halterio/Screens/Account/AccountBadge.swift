import SwiftUI

/// The Halterio badge: the account as a member pass (Settings and
/// Settings → Account). The mark, the name and address, and a
/// line of facts, over a field of amber dots that rises from one corner,
/// the dot-matrix of the wing spinner and the DMG.
struct HalterioBadge: View {
    var info: AccountInfo
    var lock: AccountLockState?
    /// Settings shows it smaller, with a chevron: it opens the Account screen.
    var compact = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image("HalterioLogo")
                    .resizable()
                    .scaledToFit()
                    .frame(width: compact ? 22 : 26, height: compact ? 22 : 26)
                Text("HALTERIO")
                    .font(.ui(11.5, .bold))
                    .tracking(2.4)
                    .foregroundStyle(Palette.muted)
                Spacer(minLength: 8)
            }
            Spacer(minLength: compact ? 18 : 30)
            Text(info.label)
                .font(.ui(compact ? 21 : 25, .bold))
                .foregroundStyle(Palette.text)
                .lineLimit(1)
                .minimumScaleFactor(0.7)
            if info.name?.isEmpty == false {
                Text(info.email)
                    .font(.ui(13.5))
                    .foregroundStyle(Palette.muted)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .padding(.top, 2)
            }
            HStack(alignment: .bottom, spacing: 18) {
                fact("Workspace", info.workspaceName.isEmpty ? "—" : info.workspaceName)
                if let lock, lock.available {
                    fact("Devices", "\(lock.deviceCount)")
                    fact("Lock", lock.enabled ? "On" : "Off")
                }
                Spacer(minLength: 0)
                if compact {
                    Image(systemName: "chevron.right")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(Palette.faint)
                        .padding(.bottom, 2)
                } else {
                    Text(memberID)
                        .font(.uiMono(11, .medium))
                        .foregroundStyle(Palette.faint)
                        .padding(.bottom, 1)
                }
            }
            .padding(.top, compact ? 14 : 20)
        }
        .padding(compact ? 16 : 18)
        .frame(maxWidth: .infinity, minHeight: compact ? 176 : 214, alignment: .topLeading)
        .background {
            ZStack {
                LinearGradient(
                    colors: [Color(hex: 0x353849), Palette.panel, Color(hex: 0x2A2C38)],
                    startPoint: .topLeading, endPoint: .bottomTrailing
                )
                DotField()
                // The glow behind the mark's corner.
                RadialGradient(
                    colors: [Palette.accent.opacity(0.16), .clear],
                    center: .topTrailing, startRadius: 4, endRadius: 220
                )
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 20, style: .continuous)
                .strokeBorder(
                    LinearGradient(
                        colors: [Palette.accent.opacity(0.45), Color.white.opacity(0.08), Color.white.opacity(0.05)],
                        startPoint: .topTrailing, endPoint: .bottomLeading
                    ),
                    lineWidth: 1
                )
        }
        .shadow(color: .black.opacity(0.28), radius: 18, y: 10)
        .accessibilityElement(children: .combine)
    }

    private func fact(_ label: String, _ value: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label.uppercased())
                .font(.ui(9.5, .semibold))
                .tracking(1.1)
                .foregroundStyle(Palette.faint)
            Text(value)
                .font(.ui(14, .semibold))
                .foregroundStyle(Palette.text)
                .lineLimit(1)
        }
    }

    /// A short, stable number for the pass: the user id's last eight
    /// characters, in two groups.
    private var memberID: String {
        let tail = String(info.userID.filter { $0.isLetter || $0.isNumber }.suffix(8)).uppercased()
        guard tail.count == 8 else { return tail }
        return "ID \(tail.prefix(4)) \(tail.suffix(4))"
    }
}

/// Amber dots on a grid, brightest at the top right and gone by the middle,
/// a few left out by a fixed hash so the field reads as printed, not drawn.
struct DotField: View {
    var pitch: CGFloat = 9

    var body: some View {
        Canvas { context, size in
            let reach = max(size.width, size.height) * 0.78
            let origin = CGPoint(x: size.width, y: 0)
            var row = 0
            var y = pitch / 2
            while y < size.height {
                var column = 0
                var x = pitch / 2
                while x < size.width {
                    let distance = hypot(x - origin.x, y - origin.y)
                    let fall = max(0, 1 - distance / reach)
                    let hash = (row &* 73_856_093) ^ (column &* 19_349_663)
                    if fall > 0.02, hash % 7 != 0 {
                        let strength = pow(fall, 1.6)
                        let radius = 0.7 + 1.0 * strength
                        let rect = CGRect(x: x - radius, y: y - radius, width: radius * 2, height: radius * 2)
                        context.fill(Path(ellipseIn: rect), with: .color(Palette.accent.opacity(0.08 + 0.5 * strength)))
                    }
                    x += pitch
                    column += 1
                }
                y += pitch
                row += 1
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}
