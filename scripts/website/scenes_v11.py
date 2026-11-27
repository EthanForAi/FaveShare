"""Illustrations for FaveShare 1.1 features: nearby invitations (Invite to shared group, Add my device),
Apple Notes / Reminders import, My devices vs Shared group, and the Devices list.

    python3 scripts/website/scenes_v11.py en OUT.json
    python3 scripts/website/scenes_v11.py hans OUT.json

Wording follows the apps' own strings (release branch notes-full-disk, 1.1.0 build 11)."""
import json, sys, pathlib
sys.path.insert(0, str(pathlib.Path(__file__).parent))
from svgkit import *  # noqa: F401,F403

LANG = sys.argv[1]
P = {
'en': dict(
  trust='Encrypted · No server',
  inv=dict(left_title='Devices', section='Invite to shared group', row='iPhone 17', btn='Invite', waiting='Waiting for iPhone 17…',
           right_title='Invitation', msg=['Mei invites you to join', 'their shared group'], note='Team collections only', decline='Decline', accept='Accept',
           number='47', done='Wei joined your shared group',
           aria='Mei taps Invite next to Wei’s iPhone on the same Wi-Fi; both screens show 47; Wei taps Accept and joins the shared group.'),
  addm=dict(left_title='Devices', section='My devices · Nearby', row='iPhone 15', btn='Add', waiting='Waiting for iPhone 15…',
            right_title='Add this iPhone?', msg=['Mei’s MacBook Air wants to', 'add this iPhone as yours'], note='Everything syncs', decline='Decline', accept='Accept',
            number='83', done='Mei’s iPhone 15 is now yours',
            aria='The Mac taps Add next to the iPhone on the same Wi-Fi; both show 83; the iPhone taps Accept and becomes one of my devices.'),
  imp=dict(notes='Apple Notes', rem='Reminders', note_rows=[('Family', 24), ('Recipes', 61), ('School', 12)], rem_rows=[('Packing list', 18), ('Lily · school', 9)],
           fs='FaveShare', fs_rows=['Family', 'Recipes', 'School', 'Packing list', 'Lily · school'], foot='Only me · originals stay unchanged',
           aria='Apple Notes folders and Reminders lists are copied into FaveShare as collections with the same names; the originals stay unchanged.'),
  grp=dict(mine='My devices', shared='Shared group', mine_dev=['Mei’s MacBook Air', 'Mei’s iPhone 15'], their_dev=['Wei’s iPhone 17', 'Wei’s MacBook Pro'],
           team_col='Family', team_tag='Team', only_col='Passports', only_tag='Only me', all='Everything', team_only='Team collections only',
           aria='My devices receive everything, including Only me; the shared group receives only Team collections such as Family.'),
  dev=dict(title='Devices', my='My devices', shared='Shared group', my_rows=[('laptop', 'Mei’s MacBook Air', 'This Mac'), ('phone', 'Mei’s iPhone 15', 'Nearby · up to date')],
           person=('W', 'Wei'), shared_rows=[('phone', 'Wei’s iPhone 17', 'Online')],
           aria='The Devices list with My devices and Shared group sections, and the line End-to-end encrypted, No server.')),
'hans': dict(
  trust='端到端加密 · 无服务器',
  inv=dict(left_title='设备', section='邀请加入共享群组', row='iPhone 17', btn='邀请', waiting='正在等待 iPhone 17…',
           right_title='邀请', msg=['陈梅邀请你', '加入共享群组'], note='仅共享团队收藏夹', decline='拒绝', accept='接受',
           number='47', done='王伟已加入你的共享群组',
           aria='陈梅在同一 Wi-Fi 下轻点王伟 iPhone 旁的“邀请”，两边都显示 47，王伟轻点“接受”加入共享群组。'),
  addm=dict(left_title='设备', section='我的设备 · 在附近', row='iPhone 15', btn='添加', waiting='正在等待 iPhone 15…',
            right_title='添加这台 iPhone？', msg=['陈梅的 MacBook Air', '想添加这台 iPhone'], note='所有内容都会同步', decline='拒绝', accept='接受',
            number='83', done='陈梅的 iPhone 15 已成为你的设备',
            aria='Mac 在同一 Wi-Fi 下轻点 iPhone 旁的“添加”，两边都显示 83，iPhone 轻点“接受”，成为我的设备。'),
  imp=dict(notes='备忘录', rem='提醒事项', note_rows=[('家人', 24), ('菜谱', 61), ('上学', 12)], rem_rows=[('行李清单', 18), ('小雨 · 上学', 9)],
           fs='FaveShare', fs_rows=['家人', '菜谱', '上学', '行李清单', '小雨 · 上学'], foot='仅自己 · 原内容保持不变',
           aria='备忘录的文件夹和提醒事项的列表被复制到 FaveShare，成为同名收藏夹，原内容保持不变。'),
  grp=dict(mine='我的设备', shared='共享群组', mine_dev=['陈梅的 MacBook Air', '陈梅的 iPhone 15'], their_dev=['王伟的 iPhone 17', '王伟的 MacBook Pro'],
           team_col='家人', team_tag='团队', only_col='证件照', only_tag='仅自己', all='全部内容', team_only='只有团队收藏夹',
           aria='我的设备收到全部内容，包括“仅自己”；共享群组只收到团队收藏夹，比如“家人”。'),
  dev=dict(title='设备', my='我的设备', shared='共享群组', my_rows=[('laptop', '陈梅的 MacBook Air', '这台 Mac'), ('phone', '陈梅的 iPhone 15', '在附近 · 已是最新')],
           person=('伟', '王伟'), shared_rows=[('phone', '王伟的 iPhone 17', '在线')],
           aria='“设备”列表分为“我的设备”和“共享群组”，并显示“端到端加密 · 不经过服务器”。')),
}[LANG]
out = {}


def nearby_scene(d):
    """Left: a Mac's Devices list with a nearby device and an Invite/Add button. Right: the invited iPhone
    shows the invitation with the same two-digit number; Accept; both confirm."""
    b = [window(6, 14, 164, 164, d['left_title'], 20)]
    b.append(T(16, 48, d['section'], 8, 'mu', True, 140))
    b.append('<rect x="14" y="54" width="148" height="30" rx="8" class="sf ln"/><rect x="20" y="60" width="18" height="18" rx="5" class="s2 ln"/>'
             + use('phone', 23, 63, 12, 'var(--muted)') + T(44, 72, d['row'], 8.5, 'ink', True, 70))
    b.append('<rect x="120" y="60" width="36" height="18" rx="6" class="pr"/>' + T(138, 72.5, d['btn'], 8, 'on-pr-t', True, 32, 'middle'))
    b.append(flash('<rect x="117" y="57" width="42" height="24" rx="8" fill="none" style="stroke:var(--primary);stroke-width:2"/>', .02, .14))
    b.append(flash('<rect x="14" y="94" width="148" height="44" rx="10" class="s2"/>' + T(22, 108, d['waiting'], 8, 'mu', True, 130)
                   + T(88, 131, d['number'], 20, 'ink', True, None, 'middle'), .14, .62))
    b.append(flash(f'<rect x="14" y="94" width="148" height="44" rx="10" style="{tint("var(--mint)", 12)}"/>' + use('check', 20, 105, 14, 'var(--mint)')
                   + T(38, 116, d['done'], 8, 'ink', True, 120), .64, .97))
    b.append('<rect x="14" y="146" width="148" height="24" rx="8" class="s2"/>' + use('lock', 20, 152, 12, 'var(--mint)') + T(37, 162, P['trust'], 7.5, 'ink', True, 120))
    b.append('<path d="M172 100 L196 100" class="wire"/>')
    b.append(seq('<rect x="-8" y="-6" width="16" height="12" rx="3" class="pr"/>', 'M172,100 L196,100', .08, .16))
    b.append(phone(198, 6, 116, 178))
    b.append(flash('<rect x="206" y="40" width="100" height="134" rx="12" class="sf ln"/>' + T(256, 56, d['right_title'], 8.5, 'ink', True, 92, 'middle')
                   + T(256, 71, d['msg'][0], 7, 'ink', False, 90, 'middle') + T(256, 81, d['msg'][1], 7, 'ink', False, 90, 'middle')
                   + '<rect x="230" y="88" width="52" height="30" rx="8" class="s2"/>' + T(256, 110, d['number'], 18, 'ink', True, None, 'middle')
                   + T(256, 131, d['note'], 6.5, 'mu', False, 90, 'middle')
                   + '<rect x="212" y="142" width="42" height="18" rx="6" class="s2 ln"/>' + T(233, 154, d['decline'], 7, 'ink', True, 38, 'middle')
                   + '<rect x="258" y="142" width="42" height="18" rx="6" class="pr"/>' + T(279, 154, d['accept'], 7, 'on-pr-t', True, 38, 'middle'), .16, .66))
    b.append(flash('<rect x="255" y="139" width="48" height="24" rx="8" fill="none" style="stroke:var(--primary);stroke-width:2.2"/>', .5, .64))
    b.append(flash('<circle cx="256" cy="96" r="22" class="mt"/><path d="M245 96 l7 7 l14 -15" fill="none" stroke="#fff" stroke-width="3.6" stroke-linecap="round" stroke-linejoin="round"/>', .66, .97))
    return svg('0 0 320 190', '\n'.join(b), d['aria'])


out['p_invite'] = nearby_scene(P['inv'])
out['p_addmine'] = nearby_scene(P['addm'])

# ---------------------------------------------------------------- Notes + Reminders -> collections
d = P['imp']; b = []
b.append('<rect x="6" y="10" width="128" height="94" rx="12" class="sf ln"/><rect x="14" y="18" width="16" height="16" rx="4" style="fill:var(--sun)"/>'
         + ''.join(f'<rect x="17" y="{22+i*3.5:.1f}" width="10" height="1.6" rx=".8" fill="#fff"/>' for i in range(3)) + T(36, 30, d['notes'], 9, 'ink', True, 90))
for i, (n, c) in enumerate(d['note_rows']):
    y = 42 + i * 19
    b.append(use('folder', 14, y, 13, 'var(--sun)') + T(32, y + 10, n, 8, 'ink', True, 70) + T(126, y + 10, str(c), 7.5, 'mu', True, None, 'end'))
b.append('<rect x="6" y="110" width="128" height="72" rx="12" class="sf ln"/><circle cx="22" cy="126" r="8" style="fill:var(--coral)"/>'
         '<path d="M18 126 l3 3 l5 -6" fill="none" stroke="#fff" stroke-width="1.8" stroke-linecap="round"/>' + T(36, 129, d['rem'], 9, 'ink', True, 90))
for i, (n, c) in enumerate(d['rem_rows']):
    y = 140 + i * 19
    b.append(f'<circle cx="20" cy="{y+6}" r="4.5" fill="none" style="stroke:var(--sky);stroke-width:1.6"/>' + T(32, y + 10, n, 8, 'ink', True, 70) + T(126, y + 10, str(c), 7.5, 'mu', True, None, 'end'))
b.append('<rect x="176" y="10" width="138" height="172" rx="12" class="sf ln"/>' + pocket(194, 28, 18) + T(210, 33, d['fs'], 10, 'ink', True, 90))
cols = ['var(--sun)'] * 3 + ['var(--sky)'] * 2
for i, n in enumerate(d['fs_rows']):
    y = 46 + i * 22
    b.append(flash(f'<rect x="184" y="{y-2}" width="122" height="19" rx="6" class="hl"/>', .1 + i * .14, .97, '5s'))
    b.append(f'<circle cx="193" cy="{y+7.5}" r="3.5" style="fill:{cols[i]}"/>' + T(201, y + 11, n, 8, 'ink', True, 66) + use('lock', 284, y + 2, 10, 'var(--muted)'))
b.append(T(184, 166, d['foot'], 7, 'mu', True, 124))
for i in range(5):
    sy = [48, 67, 86, 146, 165][i]; ty = 53 + i * 22
    b.append(seq(f'<rect x="-7" y="-5" width="14" height="10" rx="3" style="fill:{cols[i]}"/>', f'M134,{sy} C160,{sy} 160,{ty} 182,{ty}', .02 + i * .14, .1 + i * .14, '5s'))
out['p_import'] = svg('0 0 320 190', '\n'.join(b), d['aria'])

# ---------------------------------------------------------------- My devices vs Shared group
d = P['grp']; b = []
b.append('<rect x="6" y="10" width="146" height="172" rx="16" style="fill:color-mix(in srgb, var(--primary) 6%, var(--surface));stroke:color-mix(in srgb, var(--primary) 35%, var(--line));stroke-width:1.5"/>')
b.append(use('devices', 16, 18, 14, 'var(--primary)') + T(36, 29, d['mine'], 9.5, 'ink', True, 110))
b.append('<rect x="168" y="10" width="146" height="172" rx="16" style="fill:color-mix(in srgb, var(--mint) 6%, var(--surface));stroke:color-mix(in srgb, var(--mint) 40%, var(--line));stroke-width:1.5;stroke-dasharray:5 4"/>')
b.append(use('devices', 178, 18, 14, 'var(--mint)') + T(198, 29, d['shared'], 9.5, 'ink', True, 110))
for i, n in enumerate(d['mine_dev']):
    y = 40 + i * 24
    b.append(f'<rect x="14" y="{y}" width="130" height="20" rx="6" class="sf ln"/>' + use('laptop' if i == 0 else 'phone', 19, y + 4, 12, 'var(--muted)') + T(36, y + 13.5, n, 7.5, 'ink', True, 104))
for i, n in enumerate(d['their_dev']):
    y = 40 + i * 24
    b.append(f'<rect x="176" y="{y}" width="130" height="20" rx="6" class="sf ln"/>' + use('phone' if i == 0 else 'laptop', 181, y + 4, 12, 'var(--muted)') + T(198, y + 13.5, n, 7.5, 'ink', True, 104))


def chip(x, y, name, tag, team):
    c = 'var(--mint)' if team else 'var(--muted)'
    return (f'<rect x="{x}" y="{y}" width="130" height="24" rx="7" class="sf ln"/>' + use('folder', x + 6, y + 6, 12, 'var(--sun)' if team else 'var(--sky)')
            + T(x + 23, y + 15.5, name, 8, 'ink', True, 58)
            + f'<rect x="{x+82}" y="{y+5}" width="44" height="14" rx="7" style="{tint(c, 16)}"/>' + use('devices' if team else 'lock', x + 86, y + 7.5, 9, c)
            + T(x + 97, y + 15, tag, 6.5, 'ink', True, 28))


b.append(chip(14, 96, d['team_col'], d['team_tag'], True) + chip(14, 126, d['only_col'], d['only_tag'], False))
b.append(T(79, 170, d['all'], 8, 'pr', True, 120, 'middle'))
b.append(chip(176, 96, d['team_col'], d['team_tag'], True))
b.append('<rect x="176" y="126" width="130" height="24" rx="7" fill="none" style="stroke:var(--line);stroke-dasharray:4 3"/>' + use('lock', 235, 132, 12, 'var(--muted)'))
b.append(T(241, 170, d['team_only'], 8, 'mint', True, 130, 'middle'))
b.append('<path d="M144 108 L174 108" class="wire" marker-end="url(#ah)"/>')
b.append(seq('<rect x="-6" y="-5" width="12" height="10" rx="3" style="fill:var(--sun)"/>', 'M144,108 L174,108', .1, .4, '3s'))
b.append('<path d="M146 138 L166 138" stroke="var(--coral)" stroke-width="2" stroke-linecap="round"/><path d="M152 133 l8 10 M160 133 l-8 10" stroke="var(--coral)" stroke-width="2" stroke-linecap="round"/>')
out['p_groups'] = svg('0 0 320 190', '\n'.join(b), d['aria'])

# ---------------------------------------------------------------- Devices list: My devices / Shared group
d = P['dev']; b = [window(6, 8, 308, 174, d['title'], 20)]


def dev_row(x, y, kind, name, status):
    return (f'<rect x="{x}" y="{y}" width="280" height="26" rx="8" class="sf ln"/><rect x="{x+6}" y="{y+4}" width="18" height="18" rx="5" class="s2 ln"/>'
            + use(kind, x + 9, y + 7, 12, 'var(--muted)') + T(x + 32, y + 12, name, 8.5, 'ink', True, 150) + T(x + 32, y + 21.5, status, 7, 'mu', False, 150)
            + f'<circle cx="{x+268}" cy="{y+13}" r="3.4" class="mt"/>' + use('shield', x + 248, y + 7, 12, 'var(--mint)'))


b.append(T(20, 44, d['my'], 8, 'mu', True, 120) + '<rect x="14" y="48" width="3" height="58" rx="1.5" class="pr"/>')
for i, (k, n, st) in enumerate(d['my_rows']):
    b.append(dev_row(22, 50 + i * 28, k, n, st))
letter, person = d['person']; sw = width(d['shared'], 8, True)
b.append(T(20, 122, d['shared'], 8, 'mu', True, 90) + f'<circle cx="{28+sw:.1f}" cy="119" r="5" style="fill:var(--sky)"/>'
         + T(28 + sw, 121.5, letter, 6, 'on-pr-t', True, None, 'middle') + T(36 + sw, 122, person, 8, 'ink', True, 80))
b.append('<rect x="14" y="126" width="3" height="30" rx="1.5" class="mt"/>')
k, n, st = d['shared_rows'][0]
b.append(dev_row(22, 128, k, n, st))
b.append(use('lock', 22, 163, 11, 'var(--mint)') + T(38, 171.5, P['trust'], 8, 'mu', True, 200))
out['p_devices'] = svg('0 0 320 190', '\n'.join(b), d['aria'])

json.dump(out, open(sys.argv[2], 'w'), ensure_ascii=False)
print(LANG, {k: len(v) for k, v in out.items()})
