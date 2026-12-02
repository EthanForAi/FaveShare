import SwiftUI
import LocalPocketInbox
import LocalPocketKit
import LocalPocketUI

/// Compose card shown inside the share sheet: preview, collection, Save.
struct ShareComposeView: View {
    @Bindable var model: ShareModel

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider().overlay(LP.line)
            Group {
                switch model.phase {
                case .loading:
                    ProgressView().frame(maxWidth: .infinity, minHeight: 160)
                case .ready, .saving, .sending:
                    form
                case .done:
                    done(String(localized: "Saved to FaveShare"))
                case .sent(let name):
                    done(SendText.sent(to: name))
                case .failed(let message):
                    VStack(spacing: 10) {
                        Image(systemName: "exclamationmark.triangle.fill").font(.largeTitle).foregroundStyle(LP.coral)
                        Text(message).multilineTextAlignment(.center).foregroundStyle(LP.ink)
                    }
                    .frame(maxWidth: .infinity, minHeight: 160).padding()
                }
            }
        }
        .background(LP.surface)
        .clipShape(RoundedRectangle(cornerRadius: 20, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
        .padding(.horizontal, 12)
        .frame(maxHeight: .infinity, alignment: .center)
        .animation(LP.spring, value: model.phase)
    }

    private var header: some View {
        HStack {
            Button("Cancel") { ActivityLog.ui("Tapped Cancel"); model.cancel() }.frame(minWidth: 44, minHeight: 44)
            Spacer()
            Text("FaveShare").font(.headline)
            Spacer()
            Button {
                Task { await model.save() }
            } label: {
                if model.phase == .saving { ProgressView() } else { Text("Save").bold() }
            }
            .frame(minWidth: 44, minHeight: 44)
            .disabled(model.phase != .ready)
        }
        .padding(.horizontal, 12)
        .tint(LP.primary)
    }

    private var form: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                ForEach(model.items.prefix(3)) { item in
                    HStack(spacing: 12) {
                        KindTile(item.favoriteKind, size: 44)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(item.title.isEmpty ? String(localized: "Shared item") : item.title)
                                .font(.headline).foregroundStyle(LP.ink).lineLimit(1)
                            Text(item.detail).font(.footnote).foregroundStyle(LP.muted).lineLimit(1)
                        }
                    }
                    .accessibilityElement(children: .combine)
                }
                if model.items.count > 3 {
                    Text("and \(model.items.count - 3) more").font(.footnote).foregroundStyle(LP.muted)
                }
                Text("Save to").font(.subheadline.weight(.semibold)).padding(.top, 4)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        chip(String(localized: "Unsorted"), nil, color: nil)
                        ForEach(model.collections) { c in chip(c.name, c.id, color: LP.collectionColor(c.colorIndex)) }
                    }
                }
                Button {
                    Task { await model.save() }
                } label: {
                    Text(model.phase == .saving ? "Saving…" : "Save to FaveShare")
                        .font(.body.weight(.semibold)).frame(maxWidth: .infinity, minHeight: 50)
                        .foregroundStyle(LP.onPrimary)
                        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(LP.primary))
                }
                .disabled(model.phase != .ready)
                Text("It syncs to your other devices the next time FaveShare is open on Wi-Fi.")
                    .font(.footnote).foregroundStyle(LP.muted)
                if !model.targets.isEmpty { sendSection }
            }
            .padding(16)
        }
        .frame(maxHeight: 420)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func chip(_ title: String, _ id: String?, color: Color?) -> some View {
        let on = model.selectedCollection == id
        return Button { model.selectedCollection = id } label: {
            HStack(spacing: 6) {
                if let color { Circle().fill(color).frame(width: 8, height: 8) }
                Text(title).font(.subheadline.weight(on ? .semibold : .medium))
            }
            .padding(.horizontal, 12).frame(minHeight: 34)
            .foregroundStyle(on ? LP.primary : LP.ink)
            .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(on ? LP.primarySoft : LP.surface))
            .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(on ? LP.primary.opacity(0.45) : LP.line, lineWidth: 1))
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    /// "Send to": my other devices, computers first; tap one to send everything on the card.
    private var sendSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("Send to").font(.subheadline.weight(.semibold)).padding(.top, 8)
            ForEach(model.targets) { t in sendRow(t) }
            Text(SendText.footnote).font(.footnote).foregroundStyle(LP.muted)
        }
    }

    private func sendRow(_ t: SendTarget) -> some View {
        let state = model.sendRows[t.id] ?? .idle
        let busy: Bool = { if case .sending = model.phase { return true }; return model.phase != .ready }()
        return Button {
            Task { await model.send(to: t) }
        } label: {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 12) {
                    Image(systemName: Self.icon(t.kind)).font(.title3).foregroundStyle(LP.primary).frame(width: 32)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(t.name).font(.body.weight(.medium)).foregroundStyle(LP.ink).lineLimit(1)
                        if t.online { Text(SendText.nearby).font(.footnote).foregroundStyle(LP.mint) }
                    }
                    Spacer(minLength: 0)
                    Image(systemName: "paperplane.fill").foregroundStyle(LP.primary)
                }
                switch state {
                case .idle: EmptyView()
                case .sending(let fraction):
                    Text(SendText.sending(to: t.name)).font(.footnote).foregroundStyle(LP.muted)
                    if let fraction { ProgressView(value: fraction).tint(LP.primary) } else { ProgressView().progressViewStyle(.linear).tint(LP.primary) }
                case .failed(let message):
                    Text(message).font(.footnote).foregroundStyle(LP.coral).multilineTextAlignment(.leading)
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, minHeight: 50, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(LP.surface))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(LP.line, lineWidth: 1))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(busy)
        .accessibilityIdentifier("share.send.\(t.id)")
    }

    static func icon(_ kind: DeviceKind) -> String {
        switch kind {
        case .mac: return "laptopcomputer"
        case .windows: return "pc"
        case .iphone, .android: return "iphone"
        case .ipad: return "ipad"
        case .other: return "desktopcomputer"
        }
    }

    private func done(_ title: String) -> some View {
        VStack(spacing: 10) {
            Image(systemName: "checkmark.circle.fill").font(.system(size: 48, weight: .regular)).foregroundStyle(LP.mint)
                .symbolEffect(.bounce, value: model.phase)
            Text(title).font(.title3.weight(.semibold)).foregroundStyle(LP.ink)
        }
        .frame(maxWidth: .infinity, minHeight: 180)
    }
}
