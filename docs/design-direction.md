# FaveShare design direction (v2: "quiet and secure")

The first look came from the HTML prototype: violet, sunny yellow, rounded heavy type,
tilted logo, bouncy springs. It was friendly, but it read as a toy. The overhaul moves the
look to premium, professional and secure. The words stay warm (people, Team, home), and
color and shape become calm.

## What we looked at

| Product | What we take | What we leave |
|---|---|---|
| 1Password 8 (Knox design language) | One accent on neutral surfaces, the same layout on every platform, a sidebar + list + detail on Mac, small security cues next to the thing they describe | Their large paddings (users complained about wasted space) |
| Bitwarden, Proton Drive, Tresorit | A single trustworthy blue/indigo, "native first" (follow each platform's conventions), encryption stated once, plainly | Marketing-style shields on every screen |
| Paste (Mac/iPhone clipboard) | Content first: real thumbnails, quiet metadata, a fast floating panel with keyboard hints | Heavy translucency that hurts legibility |
| Raindrop, Apple Notes/Files | Grouped lists with hairline separators, type icons in neutral tiles, clear empty states | Colorful per-type tiles |
| LocalSend, AirDrop | Nearby devices as a calm list with a live status dot, the device itself as the hero | Radar animations that never stop |

## Principles

1. **Content first, chrome second.** Rows show the item (thumbnail, title, one line of
   metadata). Status is a small, quiet label, never a colored block.
2. **One accent.** Indigo is the only "brand" color. Green, amber and red only carry status.
   Collection colors appear only as a small dot.
3. **Security is stated, not shouted.** A single "End-to-end encrypted · No server" line
   (lock.shield) where trust matters: Devices, Settings, Onboarding, Paywall. Device trust
   uses checkmark.seal.
4. **Native first.** Mac uses a sidebar, toolbar-height header and a detail inspector. iPhone
   uses large titles, grouped sections and the standard tab bar. Same tokens on both platforms.
5. **Calm motion.** Short ease-out transitions and critically damped springs. No tilts, no
   overshoot. Reduce Motion turns repeating animations off.

## Palette (light / dark)

| Token | Role | Light | Dark |
|---|---|---|---|
| `bg` | Window / screen background | `#F4F5F7` | `#0C0E13` |
| `surface` | Cards, rows, sheets | `#FFFFFF` | `#161A22` |
| `surface2` | Inset fields, secondary fills | `#F0F2F5` | `#1C212B` |
| `line` | Hairlines, borders | `#E1E4EA` | `#2A303C` |
| `ink` | Primary text | `#0E1525` | `#ECEFF4` |
| `muted` | Secondary text (≥ 5.5:1 on surface) | `#5A6475` | `#9AA3B2` |
| `primary` | Accent: actions, selection, links | `#3347D1` (indigo) | `#8C9BFF` |
| `mint` → success | Synced, verified, online | `#167A4E` | `#4CC98F` |
| `tang` → warning | Waiting, off Wi-Fi | `#9E5A00` | `#F0A847` |
| `danger` / `coral` | Delete, conflict | `#C4283A` / `#C2385A` | `#FF7A85` / `#FF8BA3` |
| `sky`, `grape` | Secondary info, collection dots | `#2361C4`, `#7446C4` | `#74AAFF`, `#B797FF` |
| `sun` | The star only (not buttons) | `#B27800` | `#F2B640` |

Every text color passes WCAG AA (4.5:1) on `surface` and `bg` in both modes. The star
glyph passes the 3:1 non-text rule. The old names (`sun`, `mint`, `tang`…) stay, so every
screen picks up the new values. Their meaning is now semantic.

Tints: status and kind tiles use the color at 10% opacity (12% in dark).
Primary buttons have no colored glow.

## Type

San Francisco (the default system face), not SF Rounded. Weights come down one step:
heavy → bold for screen titles, bold → semibold for section titles.

| Use | iPhone (Dynamic Type style) | Mac (pt) |
|---|---|---|
| Screen title | `.largeTitle` bold | 22 bold, −0.3 tracking |
| Section / card title | `.headline` | 13 semibold |
| Row title | `.body` semibold → `.body` medium | 13.5 medium |
| Body | `.body` / `.subheadline` | 13 |
| Metadata | `.footnote` muted | 12 muted |
| Section label | `.footnote` semibold, uppercase in Latin scripts only through the system list style | 11 semibold muted |
| Codes and numbers | `.monospacedDigit()`; pairing codes in SF Mono | same |

All iPhone text uses text styles, so Dynamic Type keeps working.

## Spacing and shape

- 4-pt grid: `LP.space` 4 / 8 / 12 / 16 / 20 / 24 / 32.
- Screen margins: iPhone 16, Mac 20. Row height ≥ 44 (iPhone), ≥ 36 (Mac).
- Radii: `radiusS` 6 (tiles, small controls), `radiusM` 10 (buttons, fields, rows),
  `radiusL` 14 (cards, sheets). Continuous corners everywhere.
- Elevation: hairline border instead of shadows. Shadow is kept only for floating
  things (toast, quick panel, iPhone add button).

## Iconography

- SF Symbols, `.medium` weight, sized with text. Monochrome in `muted` inside tiles.
  Use `primary` only for the selected or active item.
- Kind tiles: neutral `surface2` square with a hairline and the kind glyph in the kind
  color at full strength (small and quiet, not a colored block).
- Security set: `lock.shield` (encryption), `checkmark.seal` (trusted device),
  `person.2` (Team), `lock` (Only me), `wifi` / `wifi.slash` (network).
- Logo mark: the pocket glyph, upright and solid, on an indigo tile with no stitch and
  no tilt.

## Components

- **Buttons**: primary = indigo fill, white label, radius 10, 50 pt (iPhone) / 32 pt (Mac).
  Secondary = `surface2` fill + hairline. Danger = red fill only in confirmations, red
  text elsewhere. The yellow "New" button becomes the primary button.
- **Chips / filters**: segmented look. Selected = accent at 12% fill + accent text + accent
  border. Unselected = surface + hairline.
- **Cards**: `surface`, hairline, radius 14, 16 padding. No nested cards.
- **Notes / banners**: neutral `surface2` background, colored icon only. The color says
  what kind of note it is, and the text stays `ink`.
- **Status pill**: 6-pt dot + label on `surface2` with a hairline.
- **Lists**: grouped rows on `surface` with inset hairline separators (iPhone uses hairline cards
  with 6-pt gaps, Mac uses a flat list with a selection fill of accent at 12%).
- **Toast**: dark `ink` capsule, 10 radius, white text, accent "Undo".
- **Trust line**: `TrustFootnote` = lock.shield + "End-to-end encrypted. Nothing goes
  through a server." in footnote muted.

## Mac window (layout rules)

- **Sharing is visible.** With a group, the sidebar lists collections under **Only me**
  (lock) and **Team** (person.2). A collection's header carries an "Only me" / "Team" tag
  that opens what it means and the one action that changes it (`SharingTag`). Outside a
  collection, each row names its collection and marks Team ones.
- **Rows say what is unusual.** No "Synced" on every row: a status shows only when it is
  not the normal one (`FavoriteRow.showsBadge`). A text row's second line continues after
  its title and never repeats it (`Fmt.rowDetail`). The date closes the row.
- **One header row.** Title, count, tag, search and the screen's buttons share a row
  (`ScreenHeader`). The search moves to its own row only when the window is too narrow.
  Notes that introduce a screen can be dismissed, and are not shown next to an empty
  state that says the same thing.
- **Inspector.** `InspectorSplit`: the divider drags (300–640 pt, remembered per screen,
  double-click resets). The title and actions stay above the scrolling part, so Copy is
  always in the same place; long text and tall pictures scroll under them.
- **Selection.** `lpListRow`: accent wash (`primarySoft`) in the sidebar and in lists,
  the same whether or not the window is frontmost. Row and sidebar text keep explicit
  colors, so they do not dim when another app is in front.
- **Settings** uses the app's own cards and controls (`SettingsGroup`, `SettingsRow`),
  not a system `Form`. Rarely changed options (Language) sit under General.
- **Devices.** "Add a device" is two choices that each say what the new device gets.
  The code, QR and the manual-address fallback open in a sheet (`InviteSheet`).
- **Collections** show a glyph tile: the leading emoji of the name, otherwise its first
  letter, in the collection's color (`CollectionBadge`).
- **Quick panel**: the card is as tall as its results (up to 6 rows, then it scrolls).

## Accessibility

Dynamic Type everywhere on iPhone (text styles only, `minimumScaleFactor` only in titles),
44-pt hit targets, AA contrast in both modes, VoiceOver labels unchanged, every existing
`accessibilityIdentifier` kept, and Reduce Motion stops the radar pulse.
