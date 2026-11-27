"""Drawing helpers for the website's inline-SVG illustrations.

Colours come from CSS classes defined in website/assets/styles.css (.ill .sf, .pr, .mt …), so every
scene follows light/dark mode and the site's tokens. Text is measured against the room it has and
shortened with "…" so nothing overflows in English or Chinese."""
import unicodedata

WECHAT, WHATSAPP, TELEGRAM, IMESSAGE = '#07C160', '#25D366', '#2AABEE', '#34C759'


def esc(s):
    return s.replace('&', '&amp;').replace('<', '&lt;').replace('>', '&gt;')


def width(s, fs, bold=False):
    w = 0
    for c in s:
        if unicodedata.east_asian_width(c) in 'WF' or ord(c) > 0x1F000: w += fs
        elif c in "il.,:;|!'’ ": w += fs * .3
        elif c in 'mwMW@': w += fs * .85
        elif c.isupper(): w += fs * .66
        else: w += fs * (.58 if bold else .54)
    return w


def fit(s, fs, maxw, bold=False):
    if maxw is None or width(s, fs, bold) <= maxw: return s
    while s and width(s + '…', fs, bold) > maxw: s = s[:-1]
    return s.rstrip() + '…'


def T(x, y, s, fs=10, cls='ink', bold=False, maxw=None, anchor=None):
    s = fit(s, fs, maxw, bold)
    a = f' text-anchor="{anchor}"' if anchor else ''
    b = ' font-weight="700"' if bold else ''
    return f'<text x="{x:.1f}" y="{y:.1f}" font-size="{fs}" class="t {cls}"{b}{a}>{esc(s)}</text>'


def use(icon, x, y, size=20, color='var(--primary)'):
    return f'<use href="#i-{icon}" x="{x}" y="{y}" width="{size}" height="{size}" class="u" style="color:{color}"/>'


def tint(c, p=20):
    return f'fill:color-mix(in srgb, {c} {p}%, var(--surface))'


def photo(x, y, w, h, c='var(--coral)', rx=8):
    return (f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{rx}" style="fill:{c}"/>'
            f'<circle cx="{x+w*.3:.1f}" cy="{y+h*.33:.1f}" r="{min(w,h)*.11:.1f}" fill="#fff" opacity=".85"/>'
            f'<path d="M{x+w*.08:.1f} {y+h*.86:.1f} L{x+w*.4:.1f} {y+h*.5:.1f} L{x+w*.6:.1f} {y+h*.7:.1f} L{x+w*.75:.1f} {y+h*.56:.1f} L{x+w*.92:.1f} {y+h*.86:.1f} Z" fill="#fff" opacity=".8"/>')


def thumb(kind, x, y, s):
    r = s * .28
    if kind == 'photo': return photo(x, y, s, s, rx=r)
    col = {'text': 'var(--sky)', 'pdf': 'var(--tang)', 'link': 'var(--primary)', 'id': 'var(--sky)'}[kind]
    o = f'<rect x="{x}" y="{y}" width="{s}" height="{s}" rx="{r:.1f}" style="fill:{col}"/>'
    if kind == 'pdf':
        o += f'<text x="{x+s/2:.1f}" y="{y+s*.62:.1f}" font-size="{s*.3:.1f}" font-weight="800" fill="#fff" text-anchor="middle" class="t">PDF</text>'
    else:
        o += ''.join(f'<rect x="{x+s*.22:.1f}" y="{y+s*(.3+i*.16):.1f}" width="{s*(.56 if i < 2 else .36):.1f}" height="{s*.08:.1f}" rx="{s*.04:.1f}" fill="#fff"/>' for i in range(3))
    return o


def window(x, y, w, h, title=None, tb=24):
    o = [f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="12" class="sf ln"/>',
         f'<path d="M{x} {y+12} a12 12 0 0 1 12 -12 h{w-24} a12 12 0 0 1 12 12 v{tb-12} h-{w} z" class="s2"/>',
         f'<line x1="{x}" y1="{y+tb}" x2="{x+w}" y2="{y+tb}" class="ln"/>']
    for i, c in enumerate(['#FF5F57', '#FEBC2E', '#28C840']):
        o.append(f'<circle cx="{x+12+i*11}" cy="{y+tb/2}" r="3.6" fill="{c}"/>')
    if title:
        o.append(T(x + 44, y + tb / 2 + 3.5, title, 9, 'mu', True, w - 50) if w < 180 else T(x + w / 2, y + tb / 2 + 3.5, title, 9.5, 'mu', True, w - 90, 'middle'))
    return '\n'.join(o)


def phone(x, y, w, h):
    return (f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="{w*.2:.0f}" class="bz"/>'
            f'<rect x="{x+w*.05:.1f}" y="{y+w*.05:.1f}" width="{w*.9:.1f}" height="{h-w*.1:.1f}" rx="{w*.16:.0f}" class="bgf"/>'
            f'<rect x="{x+w/2-w*.14:.1f}" y="{y+w*.1:.1f}" width="{w*.28:.1f}" height="{w*.075:.1f}" rx="{w*.037:.1f}" class="bz"/>')


def pocket(cx, cy, s=40):
    h = s / 2
    return (f'<rect x="{cx-h}" y="{cy-h}" width="{s}" height="{s}" rx="{s*.24:.0f}" class="pr"/>'
            f'<path d="M{cx-s*.2:.1f} {cy-s*.2:.1f} h{s*.4:.1f} v{s*.17:.1f} a{s*.2:.1f} {s*.2:.1f} 0 0 1 -{s*.4:.1f} 0 z" fill="none" class="on-pr"/>'
            f'<path d="M{cx-s*.08:.1f} {cy-s*.06:.1f} l{s*.08:.1f} {s*.08:.1f} l{s*.08:.1f} -{s*.08:.1f}" fill="none" class="on-pr"/>')


def svg(vb, body, label):
    return (f'<svg class="ill" viewBox="{vb}" role="img" aria-label="{esc(label)}">'
            '<defs><marker id="ah" viewBox="0 0 10 10" refX="7" refY="5" markerWidth="5" markerHeight="5" orient="auto-start-reverse"><path d="M1 1L8 5L1 9" fill="none" stroke="var(--primary)" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></marker></defs>'
            + body + '</svg>')


def seq(inner, path, t0, t1, dur='6s'):
    """`inner` travels along `path` during fractions t0..t1 of a looping `dur`."""
    return (f'<g opacity="0">{inner}<animateMotion path="{path}" dur="{dur}" repeatCount="indefinite" calcMode="linear" keyPoints="0;0;1;1" keyTimes="0;{t0:.2f};{t1:.2f};1"/>'
            f'<animate attributeName="opacity" values="0;0;1;1;0;0" keyTimes="0;{t0-.01:.2f};{t0+.01:.2f};{t1-.01:.2f};{t1+.01:.2f};1" dur="{dur}" repeatCount="indefinite"/></g>')


def flash(inner, t0, t1, dur='6s'):
    """`inner` is visible during fractions t0..t1 of a looping `dur`."""
    return f'<g opacity="0">{inner}<animate attributeName="opacity" values="0;0;1;1;0;0" keyTimes="0;{t0:.2f};{t0+.03:.2f};{t1:.2f};{min(t1+.02,.99):.2f};1" dur="{dur}" repeatCount="indefinite"/></g>'
