"""Replace inline illustrations in website pages with freshly generated ones.

    python3 scripts/website/swap.py <pages dir> <scenes.json> uid=key [uid=key …]

Each embedded <svg class="ill"> is recognised by its arrow-marker id (ah-<uid>). Only the uids
named on the command line are replaced, with scenes.json[key] (its marker id renamed to ah-<uid>)."""
import json, re, sys, pathlib

d, ill = pathlib.Path(sys.argv[1]), json.load(open(sys.argv[2]))
MAP = dict(a.split('=', 1) for a in sys.argv[3:])
total = 0
for p in sorted(d.glob('*.html')):
    s = p.read_text(); n = 0

    def rep(m):
        global n
        u = re.search(r'id="ah-([\w-]+)"', m.group(0))
        if not u or u.group(1) not in MAP: return m.group(0)
        n += 1; uid = u.group(1)
        return ill[MAP[uid]].replace('id="ah"', f'id="ah-{uid}"').replace('url(#ah)', f'url(#ah-{uid})')

    s2 = re.sub(r'<svg class="ill"[\s\S]*?</svg>', rep, s)
    if n: p.write_text(s2); print(f'  {p.name}: {n}')
    total += n
print(d, 'replaced', total)
