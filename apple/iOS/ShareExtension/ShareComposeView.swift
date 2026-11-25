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
                case .ready, .saving:
                    form
                case .done:
                    done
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
        .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
        .padding(.horizontal, 12)
        .frame(maxHeight: .infinity, alignment: .center)
        .animation(LP.spring, value: model.phase)
    }

    private var header: some View {
        HStack {
            Button("Cancel") { model.cancel() }.frame(minWidth: 44, minHeight: 44)
            Spacer()
            Text("LocalPocket").font(.system(.headline, design: .rounded, weight: .heavy))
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
                    Text(model.phase == .saving ? "Saving…" : "Save to LocalPocket")
                        .font(.headline).frame(maxWidth: .infinity, minHeight: 50)
                        .foregroundStyle(LP.onPrimary)
                        .background(RoundedRectangle(cornerRadius: 16, style: .continuous).fill(LP.primary))
                }
                .disabled(model.phase != .ready)
                Text("It syncs to your Mac the next time LocalPocket is open on Wi-Fi.")
                    .font(.footnote).foregroundStyle(LP.muted)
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
                Text(title).font(.subheadline.weight(.semibold))
            }
            .padding(.horizontal, 14).frame(minHeight: 36)
            .foregroundStyle(on ? LP.bg : LP.ink)
            .background(Capsule().fill(on ? LP.ink : LP.surface))
            .overlay(Capsule().strokeBorder(on ? LP.ink : LP.line, lineWidth: 1.5))
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    private var done: some View {
        VStack(spacing: 10) {
            Image(systemName: "checkmark.circle.fill").font(.system(size: 54)).foregroundStyle(LP.mint)
                .symbolEffect(.bounce, value: model.phase)
            Text("Saved to LocalPocket").font(.system(.title3, design: .rounded, weight: .heavy)).foregroundStyle(LP.ink)
        }
        .frame(maxWidth: .infinity, minHeight: 180)
    }
}
