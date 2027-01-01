import SwiftUI

// A choice that needs room (the model, the project, adding a project) gets a
// screen of its own instead of a menu: a full-height sheet on a phone, a
// centered dialog on an iPad (docs/design/mobile-app.md §4.5b). These are its
// frame: the presentation, the header, the search field and the rows.

extension View {
    /// Present `content` as a picker screen: full height on a phone, a
    /// dialog on an iPad.
    func pickerScreen<Content: View>(isPresented: Binding<Bool>, @ViewBuilder content: @escaping () -> Content) -> some View {
        sheet(isPresented: isPresented) {
            content()
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
                .background(Palette.panel)
                .presentationDetents([.large])
                // A dialog isn't dragged away: it has its Close.
                .presentationDragIndicator(UIDevice.current.userInterfaceIdiom == .pad ? .hidden : .visible)
                .presentationSizing(.form)
                .presentationBackground(Palette.panel)
                .presentationCornerRadius(Metrics.sheetRadius)
        }
    }

    /// A picker page with `PickerHeader` on top and no system bar.
    func pickerHeader<Trailing: View>(_ header: PickerHeader<Trailing>) -> some View {
        safeAreaInset(edge: .top, spacing: 0) { header }
            .toolbar(.hidden, for: .navigationBar)
            .background(Palette.panel)
    }
}

/// A round, flat button for a picker's header: on the panel a glass one
/// would disappear.
struct PickerIconButton: View {
    var systemImage: String
    var label: String
    var shortcut: KeyboardShortcut?
    var action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(Palette.text)
                .frame(width: 34, height: 34)
                .background(Color.white.opacity(0.08), in: Circle())
                .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .keyboardShortcut(shortcut)
        .accessibilityLabel(label)
    }
}

/// Close (the picker's first page) or back (a page pushed in it), the title
/// with what it is about under it, and the page's own actions.
enum PickerLeading { case close, back }

struct PickerHeader<Trailing: View>: View {
    var title: String
    var subtitle: String?
    var leading = PickerLeading.back
    @ViewBuilder var trailing: Trailing

    @Environment(\.dismiss) private var dismiss

    var body: some View {
        HStack(spacing: 6) {
            switch leading {
            case .close: PickerIconButton(systemImage: "xmark", label: "Close", shortcut: .cancelAction) { dismiss() }
            case .back: PickerIconButton(systemImage: "chevron.left", label: "Back") { dismiss() }
            }
            VStack(alignment: .leading, spacing: 1) {
                Text(title).font(.ui(17, .semibold)).foregroundStyle(Palette.text)
                if let subtitle {
                    Text(subtitle).font(.ui(12.5)).foregroundStyle(Palette.faint).truncationMode(.head)
                }
            }
            .lineLimit(1)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            .accessibilityIdentifier("pickerTitle")
            HStack(spacing: 0) { trailing }
        }
        .padding(.horizontal, 8)
        .padding(.top, 14)
        .padding(.bottom, 8)
        .background(Palette.panel)
        .overlay(alignment: .bottom) { Rectangle().fill(Palette.hairline).frame(height: 1) }
    }
}

extension PickerHeader where Trailing == EmptyView {
    init(title: String, subtitle: String? = nil, leading: PickerLeading = .back) {
        self.init(title: title, subtitle: subtitle, leading: leading) { EmptyView() }
    }
}

/// The picker's search field: the input plate with a magnifier and a clear.
struct PickerSearchField: View {
    var prompt: String
    @Binding var text: String
    var symbol = "magnifyingglass"
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: symbol).font(.system(size: 13, weight: .medium)).foregroundStyle(Palette.faint)
                .accessibilityHidden(true)
            TextField(prompt, text: $text, prompt: Text(prompt).foregroundStyle(Palette.faint))
                .font(.ui(15.5))
                .foregroundStyle(Palette.text)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
                .focused($focused)
                .frame(minHeight: Metrics.minTarget)
                .contentShape(Rectangle())
                .onTapGesture { focused = true }
                .accessibilityLabel(prompt)
            if !text.isEmpty {
                Button {
                    text = ""
                    focused = true
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(Palette.faint)
                        .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear")
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, text.isEmpty ? 12 : 0)
        .background(Palette.input, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

/// A small heading over a picker's group of rows.
struct PickerLabel: View {
    var text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        Text(text)
            .font(.ui(12.5, .medium))
            .foregroundStyle(Palette.faint)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 10)
            .padding(.top, 14)
            .padding(.bottom, 4)
            .accessibilityAddTraits(.isHeader)
    }
}

/// The 32-point tile a picker row starts with.
struct PickerSymbol: View {
    var systemImage: String
    var tint: Color = Palette.muted

    var body: some View {
        Image(systemName: systemImage)
            .font(.system(size: 14, weight: .medium))
            .foregroundStyle(tint)
            .frame(width: 32, height: 32)
            .background(Color.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
            .accessibilityHidden(true)
    }
}

/// One row of a picker: a tile, a title with a quieter line under it, and
/// either a check (the choice made) or a chevron (it opens something).
struct PickerRow<Icon: View>: View {
    enum Accessory { case none, check, chevron }

    var title: String
    var detail: String?
    /// The detail is a path: monospaced, cut at its start.
    var path = false
    var selected = false
    var accessory = Accessory.none
    var action: () -> Void
    @ViewBuilder var icon: Icon

    var body: some View {
        Button(action: action) {
            HStack(spacing: 12) {
                icon
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.ui(15.5, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                    if let detail {
                        Text(detail)
                            .font(path ? .uiMono(11.5) : .ui(12.5))
                            .foregroundStyle(Palette.faint)
                            .lineLimit(1)
                            .truncationMode(path ? .head : .tail)
                    }
                }
                Spacer(minLength: 8)
                switch accessory {
                case .none: EmptyView()
                case .check:
                    if selected {
                        Image(systemName: "checkmark").font(.system(size: 13, weight: .semibold)).foregroundStyle(Palette.accent)
                    }
                case .chevron:
                    Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                }
            }
            .padding(.horizontal, 10)
            .frame(maxWidth: .infinity, minHeight: 52, alignment: .leading)
            .background(selected ? Palette.selected : .clear, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        // On the button itself, so VoiceOver's double tap still runs it.
        .accessibilityLabel(title)
        .accessibilityValue(detail ?? "")
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

/// A choice among a few places (computers, where a project goes): capsules
/// in a row that scrolls when they don't fit.
struct PickerChips<Item: Identifiable>: View {
    var items: [Item]
    var selected: Item.ID?
    var title: (Item) -> String
    var symbol: (Item) -> String
    var dimmed: (Item) -> Bool = { _ in false }
    var select: (Item) -> Void

    var body: some View {
        ScrollViewReader { proxy in
            chips
                // The one picked is on screen, however far along the row.
                .onAppear { proxy.scrollTo(selected, anchor: .center) }
                .onChange(of: selected) { _, now in withAnimation(.easeOut(duration: 0.2)) { proxy.scrollTo(now, anchor: .center) } }
        }
    }

    private var chips: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(items) { item in
                    let on = item.id == selected
                    Button { select(item) } label: {
                        HStack(spacing: 6) {
                            Image(systemName: symbol(item)).font(.system(size: 12, weight: .medium))
                            Text(title(item)).font(.ui(13.5, .medium)).lineLimit(1)
                        }
                        .foregroundStyle(on ? Palette.text : Palette.muted)
                        .opacity(dimmed(item) && !on ? 0.6 : 1)
                        .padding(.horizontal, 12)
                        .frame(height: 34)
                        .background(on ? Palette.selected : Color.white.opacity(0.05), in: Capsule())
                        .overlay { if on { Capsule().strokeBorder(Palette.edge, lineWidth: 1) } }
                        .frame(minHeight: Metrics.minTarget)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(title(item))
                    .accessibilityAddTraits(on ? .isSelected : [])
                    .id(Optional(item.id))
                }
            }
            .padding(.horizontal, 12)
        }
    }
}

/// Loading, an error or nothing to show, centered in a picker page.
struct PickerNote<Actions: View>: View {
    var symbol: String?
    var title: String
    var detail: String?
    @ViewBuilder var actions: Actions

    var body: some View {
        VStack(spacing: 10) {
            if let symbol {
                Image(systemName: symbol).font(.system(size: 22, weight: .medium)).foregroundStyle(Palette.muted)
            } else {
                ProgressView().controlSize(.regular)
            }
            Text(title).font(.ui(16, .semibold)).foregroundStyle(Palette.text).multilineTextAlignment(.center)
            if let detail {
                Text(detail).font(.ui(14)).foregroundStyle(Palette.muted).multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            }
            actions
        }
        .padding(28)
        .frame(maxWidth: .infinity)
    }
}

extension PickerNote where Actions == EmptyView {
    init(symbol: String?, title: String, detail: String? = nil) {
        self.init(symbol: symbol, title: title, detail: detail) { EmptyView() }
    }
}
