"""Make website/zh-hant/*.html from website/zh-hans/*.html.

    python3 scripts/website/to_hant.py website/zh-hans website/zh-hant

1. ICU Hans-Hant character conversion (h2t.swift)
2. Taiwan vocabulary, one regex pass, longest match first (so replacements never chain)
3. Language attribute, hreflang links, language menu and footer language links
Redirect stubs (pages without a language menu) are converted too; only their text changes."""
import re, subprocess, sys, pathlib, tempfile

HERE = pathlib.Path(__file__).parent
src_dir, dst_dir = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
dst_dir.mkdir(exist_ok=True)
VOCAB = {
 '移動數據': '行動數據', '蜂窩數據': '行動數據', '數據': '資料', '本地網絡': '區域網路', '局域網': '區域網路', '以太網': '乙太網路', '網絡': '網路',
 '設備': '裝置', '同步組': '同步群組', '組密碼': '群組密碼', '端到端': '端對端', '服務器': '伺服器', '帶寬': '頻寬', '芯片': '晶片',
 '設置': '設定', '文件夾': '資料夾', '文檔': '文件', '文件': '檔案', '視頻': '影片', '鏈接': '連結', '剪貼板': '剪貼簿', '軟件': '軟體',
 '信息': '資訊', '消息': '訊息', '默認': '預設', '支持': '支援', '屏幕': '螢幕', '用戶': '使用者', '賬號': '帳號', '賬戶': '帳戶', '賬': '帳',
 '硬盤': '硬碟', '磁盤': '磁碟', '內存': '記憶體', '菜單': '選單', '應用程序': '應用程式', '程序': '程式', '創建': '建立',
 '添加': '加入', '新建': '新增', '搜索': '搜尋', '查找': '尋找', '保存': '儲存', '存儲': '儲存', '粘貼': '貼上', '文本': '文字',
 '圖標': '圖示', '縮略圖': '縮圖', '鼠標': '滑鼠', '快捷鍵': '快速鍵', '激活': '啟用', '運行': '執行', '登錄': '登入',
 '計算機': '電腦', '字符': '字元', '兼容': '相容', '模板': '範本', '截屏': '截圖', '相冊': '相簿', '通過': '透過',
 '社交媒體': '社群媒體', '社交平台': '社群平台', '社交': '社群', '帖子': '貼文', '發帖': '發文', '推送': '推播',
 '反饋': '意見回饋', '渠道': '管道', '質量': '品質', '視圖': '檢視', '點擊': '點按', '屏蔽': '封鎖', '卸載': '解除安裝',
 '在線': '線上', '緩存': '快取', '優先級': '優先順序', '郵箱': '電子郵件信箱', '短信': '簡訊', '二維碼': 'QR 碼', '博主': '創作者',
 '攝像頭': '相機', '打印': '列印', '高清': '高畫質', '分辨率': '解析度', '工作日': '工作天', '發貨': '出貨', '演示': '示範',
 '復制': '複製', '代碼': '代碼', '命令': '指令', '回復': '回覆', '窗口': '視窗', '窗口辦事': '櫃檯辦事', '聯繫': '聯絡', '加載': '載入',
 '字段': '欄位', '導入': '匯入', '里': '裡', '公里': '公里', '里程': '里程', '每周': '每週', '幾周': '幾週', '周末': '週末', '鞋碼': '鞋子尺寸', '發佈': '發布', '匹配': '相符', '群組': '群組',
}
pat = re.compile('|'.join(sorted(map(re.escape, VOCAB), key=len, reverse=True)))
LANG_MENU = re.compile(r'<details class="lang-menu">[\s\S]*?</details>')
FOOT = re.compile(r'<span class="foot-langs">[\s\S]*?</span>')
ALTS = re.compile(r'<link rel="alternate" hreflang="en"[^>]*>\n<link rel="alternate" hreflang="zh-Hans"[^>]*>\n<link rel="alternate" hreflang="zh-Hant"[^>]*>')
for src in sorted(src_dir.glob('*.html')):
    page = src.name
    tmp = pathlib.Path(tempfile.mktemp(suffix='.html'))
    subprocess.run(['swift', str(HERE / 'h2t.swift'), str(src), str(tmp)], check=True)
    s = tmp.read_text(encoding='utf-8'); tmp.unlink()
    s = pat.sub(lambda m: VOCAB[m.group(0)], s)
    s = s.replace('“', '「').replace('”', '」')
    s = s.replace('lang="zh-Hans" class="no-js"', 'lang="zh-Hant" class="no-js"')
    s = ALTS.sub(f'<link rel="alternate" hreflang="en" href="../{page}">\n<link rel="alternate" hreflang="zh-Hans" href="../zh-hans/{page}">\n<link rel="alternate" hreflang="zh-Hant" href="{page}">', s)
    s = LANG_MENU.sub(f'''<details class="lang-menu">
        <summary class="icon-btn lang-btn" aria-label="語言：繁體中文"><svg class="ic sm" aria-hidden="true"><use href="#i-globe"/></svg><span>繁</span></summary>
        <div class="lang-pop"><a href="../{page}" lang="en" hreflang="en">English</a><a href="../zh-hans/{page}" lang="zh-Hans" hreflang="zh-Hans">简体中文</a><a href="{page}" lang="zh-Hant" aria-current="true">繁體中文</a></div>
      </details>''', s)
    s = FOOT.sub(f'<span class="foot-langs"><a href="../{page}" lang="en">English</a> · <a href="../zh-hans/{page}" lang="zh-Hans">简体中文</a> · <a href="{page}" lang="zh-Hant" aria-current="true">繁體中文</a></span>', s)
    (dst_dir / page).write_text(s, encoding='utf-8')
    print(page)
