#!/usr/bin/env python3
"""Add the strings introduced by the UI overhaul to the string catalogs (idempotent).

    python3 scripts/ui_overhaul_strings.py
"""
import json
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MAC = "apple/Mac/LocalPocketMac/Resources/Localizable.xcstrings"
IOS = "apple/iOS/LocalPocketiOS/Resources/Localizable.xcstrings"

STRINGS = {
    "End-to-end encrypted · No server": ([MAC, IOS], {
        "ar": "مشفّر من طرف إلى طرف · بلا خادم",
        "de": "Ende-zu-Ende-verschlüsselt · Kein Server",
        "es": "Cifrado de extremo a extremo · Sin servidor",
        "fr": "Chiffré de bout en bout · Aucun serveur",
        "hi": "एंड-टू-एंड एन्क्रिप्टेड · कोई सर्वर नहीं",
        "id": "Terenkripsi end-to-end · Tanpa server",
        "it": "Crittografia end-to-end · Nessun server",
        "ja": "エンドツーエンド暗号化 · サーバーなし",
        "ko": "종단간 암호화 · 서버 없음",
        "ms": "Disulitkan hujung ke hujung · Tiada pelayan",
        "nl": "End-to-end versleuteld · Geen server",
        "pl": "Szyfrowanie end-to-end · Bez serwera",
        "pt-BR": "Criptografia de ponta a ponta · Sem servidor",
        "ru": "Сквозное шифрование · Без сервера",
        "th": "เข้ารหัสตั้งแต่ต้นทางถึงปลายทาง · ไม่มีเซิร์ฟเวอร์",
        "tr": "Uçtan uca şifreli · Sunucu yok",
        "uk": "Наскрізне шифрування · Без сервера",
        "vi": "Mã hóa đầu cuối · Không máy chủ",
        "zh-Hans": "端到端加密 · 不经过服务器",
        "zh-Hant": "端對端加密 · 不經過伺服器",
    }),
    "Tap + to add one.": ([IOS], {
        "ar": "اضغط + لإضافة عنصر.",
        "de": "Tippe auf +, um einen hinzuzufügen.",
        "es": "Toca + para añadir uno.",
        "fr": "Touchez + pour en ajouter un.",
        "hi": "जोड़ने के लिए + पर टैप करें।",
        "id": "Ketuk + untuk menambahkan.",
        "it": "Tocca + per aggiungerne uno.",
        "ja": "＋をタップして追加します。",
        "ko": "+를 눌러 추가하세요.",
        "ms": "Ketik + untuk menambah.",
        "nl": "Tik op + om er een toe te voegen.",
        "pl": "Stuknij +, aby dodać.",
        "pt-BR": "Toque em + para adicionar.",
        "ru": "Нажмите +, чтобы добавить.",
        "th": "แตะ + เพื่อเพิ่ม",
        "tr": "Eklemek için + simgesine dokunun.",
        "uk": "Торкніться +, щоб додати.",
        "vi": "Chạm + để thêm.",
        "zh-Hans": "轻点 + 添加。",
        "zh-Hant": "點一下 + 加入。",
    }),
}


def main():
    for key, (catalogs, tr) in STRINGS.items():
        for rel in catalogs:
            path = os.path.join(ROOT, rel)
            with open(path, encoding="utf-8") as f:
                cat = json.load(f)
            entry = cat["strings"].setdefault(key, {})
            locs = entry.setdefault("localizations", {})
            for lang, text in tr.items():
                locs[lang] = {"stringUnit": {"state": "translated", "value": text}}
            entry["localizations"] = dict(sorted(locs.items()))
            # Same layout as scripts/l10n_merge.py: keys in their existing order, 2-space indent.
            text = json.dumps(cat, ensure_ascii=False, indent=2, separators=(",", ": "))
            with open(path, "w", encoding="utf-8") as f:
                f.write(text + "\n")
            print(f"{rel}: {key}")


if __name__ == "__main__":
    main()
