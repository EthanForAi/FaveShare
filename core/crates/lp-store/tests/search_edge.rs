//! Search and listing: query lengths (1, 2, 3+ characters), Chinese / Japanese / Korean,
//! emoji, mixed scripts, punctuation and SQL / FTS special characters, what is indexed, how
//! the index follows edits, deleted items, ordering, filters and paging; and the test-library
//! generator.

mod common;

use common::*;
use lp_model::{FavoriteKind, RecordId};
use lp_store::{CollectionFilter, ImportOptions, KindFilter, ListQuery, NewText, Store};

fn note(s: &Store, title: &str, body: &str) -> RecordId {
    s.create_text(FavoriteKind::Text, Some(title), body, None)
        .unwrap()
}

/// Titles of the search results, sorted (for set comparisons).
fn found(s: &Store, query: &str) -> Vec<String> {
    let mut t = titles_of(&s.search(query, 1000).unwrap());
    t.sort();
    t
}

fn sorted(v: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = v.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

// ---------------------------------------------------------------------------------------
// Query length and what is indexed
// ---------------------------------------------------------------------------------------

#[test]
fn query_length_table_english() {
    // Case: notes "Quarterly budget review" (body "alpha beta") and "Shopping" (body
    // "quinoa and bread"); queries of 1, 2, 3 and more characters, upper and lower case,
    // one and several words.
    // Expected: the titles in the table. Matching is by substring, ignores ASCII case, and
    // several words must all match (in any order, in any indexed field).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    note(&s, "Quarterly budget review", "alpha beta");
    note(&s, "Shopping", "quinoa and bread");
    let both = ["Quarterly budget review", "Shopping"];
    let q = ["Quarterly budget review"];
    let sh = ["Shopping"];
    let rows: [(&str, &[&str]); 20] = [
        ("", &both),
        ("   ", &both),
        ("q", &both),
        ("Q", &both),
        ("qu", &both),
        ("QU", &both),
        ("qua", &q),
        ("QUA", &q),
        ("qui", &sh),
        ("quarterly", &q),
        ("QUARTERLY", &q),
        ("arter", &q),
        ("quarterly budget", &q),
        ("budget quarterly", &q),
        ("quarterly alpha", &q),
        ("quarterly bread", &[]),
        ("b", &both),
        ("bu be", &q),
        ("  review   beta  ", &q),
        ("zzz", &[]),
    ];
    for (query, want) in rows {
        assert_eq!(found(&s, query), sorted(want), "query {query:?}");
    }
}

#[test]
fn every_text_field_is_searchable_with_a_long_query() {
    // Case: one favorite whose title, body, tag, notes and file name each hold a different
    // unique word (two favorites: a note and an imported file).
    // Expected: a 3+ character query for each word finds exactly that favorite.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let n = note(&s, "Titleword", "bodyword in the text");
    s.set_tags(&n, &["tagword".to_string()]).unwrap();
    s.update(&n, None, None, Some("notesword for later"))
        .unwrap();
    let p = write_file(dir.path(), "fileword.pdf", b"pdf");
    let f = s
        .import_file_with(
            &p,
            ImportOptions {
                title: Some("Imported".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .favorite_id;
    for (query, want) in [
        ("titleword", n),
        ("bodyword", n),
        ("tagword", n),
        ("notesword", n),
        ("fileword", f),
        ("fileword.pdf", f),
        ("imported", f),
    ] {
        assert_eq!(ids_of(&s.search(query, 10).unwrap()), vec![want], "{query}");
    }
}

#[test]
fn short_queries_cover_title_tags_file_name_and_the_first_200_body_characters() {
    // Case: notes whose unique two-letter token sits in: the title ("zq"), a tag ("zw"), the
    // body at character 50 ("zx"), the body at character 250 ("zj"), the notes field ("zv");
    // and an imported file named "zk.pdf".
    // Expected: (documented design of the short-query index) "zq", "zw", "zx" and "zk" are
    // found; "zj" (beyond the first 200 body characters) and "zv" (notes) are not. The same
    // tokens made 3 characters long ("zjj", "zvv") are found through the full-text index.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    note(&s, "zq title", "body");
    let tagged = note(&s, "tagged", "body");
    s.set_tags(&tagged, &["zw".to_string()]).unwrap();
    note(&s, "early", &format!("{} zx tail", "a".repeat(50)));
    note(&s, "late", &format!("{} zj zjj tail", "a".repeat(250)));
    let noted = note(&s, "noted", "body");
    s.update(&noted, None, None, Some("zv zvv")).unwrap();
    let p = write_file(dir.path(), "zk.pdf", b"x");
    s.import_file(&p, Some("file"), None).unwrap();
    let rows: [(&str, &[&str]); 8] = [
        ("zq", &["zq title"]),
        ("zw", &["tagged"]),
        ("zx", &["early"]),
        ("zk", &["file"]),
        ("zj", &[]),
        ("zv", &[]),
        ("zjj", &["late"]),
        ("zvv", &["noted"]),
    ];
    for (query, want) in rows {
        assert_eq!(found(&s, query), sorted(want), "query {query:?}");
    }
}

#[test]
fn a_term_cannot_span_two_fields() {
    // Case: a note titled "alpha" with body "beta"; queries "alphabeta" and "pha bet".
    // Expected: "alphabeta" finds nothing (fields are not concatenated for matching);
    // "pha bet" finds the note (two terms, one per field).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    note(&s, "alpha", "beta");
    assert_eq!(found(&s, "alphabeta"), sorted(&[]));
    assert_eq!(found(&s, "pha bet"), sorted(&["alpha"]));
}

// ---------------------------------------------------------------------------------------
// Chinese, Japanese, Korean, mixed scripts
// ---------------------------------------------------------------------------------------

#[test]
fn cjk_query_table() {
    // Case: a small Chinese / Japanese / Korean / mixed library (see below), searched with
    // 1-, 2-, 3- and 4-character queries, tag and file-name queries, mixed-script queries
    // and terms separated by a full-width space.
    // Expected: the titles in the table.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    note(&s, "销售报告", "第三季度销售额增长了百分之十二");
    note(&s, "会议纪要", "周三下午两点和客户开会讨论设计方案");
    note(&s, "Mixed 混合", "季度report2025 final版本");
    note(&s, "日本語", "東京タワーとカタカナ ひらがな");
    note(&s, "한국어", "서울에서 만나요");
    let tagged = note(&s, "标签", "正文内容");
    s.set_tags(&tagged, &["客户".to_string(), "重要".to_string()])
        .unwrap();
    let p = write_file(dir.path(), "发票2025.pdf", b"pdf");
    s.import_file(&p, None, None).unwrap();
    note(&s, "标点", "你好，世界！「引用」");
    let rows: [(&str, &[&str]); 27] = [
        ("销", &["销售报告"]),
        ("混", &["Mixed 混合"]),
        ("季度", &["Mixed 混合", "销售报告"]),
        ("客户", &["会议纪要", "标签"]),
        ("销售额", &["销售报告"]),
        ("销售报告", &["销售报告"]),
        ("增长了百分之十二", &["销售报告"]),
        ("度rep", &["Mixed 混合"]),
        ("度r", &["Mixed 混合"]),
        ("REPORT2025", &["Mixed 混合"]),
        ("版本", &["Mixed 混合"]),
        ("タワー", &["日本語"]),
        ("東京", &["日本語"]),
        ("ひら", &["日本語"]),
        ("서울", &["한국어"]),
        ("만나요", &["한국어"]),
        ("发票", &["发票2025.pdf"]),
        ("2025", &["Mixed 混合", "发票2025.pdf"]),
        ("重要", &["标签"]),
        ("客户 重要", &["标签"]),
        ("客户\u{3000}开会", &["会议纪要"]),
        ("销售 客户", &[]),
        ("销售 增长了", &["销售报告"]),
        ("，", &["标点"]),
        ("你好，", &["标点"]),
        ("「引用」", &["标点"]),
        ("鲸鱼", &[]),
    ];
    for (query, want) in rows {
        assert_eq!(found(&s, query), sorted(want), "query {query:?}");
    }
}

#[test]
fn emoji_query_table() {
    // Case: notes containing one emoji, a run of three, a family (ZWJ) sequence and a flag;
    // searched with 1, 2 and 3 emoji, emoji next to words, and parts of a sequence.
    // Expected: the titles in the table.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    note(&s, "party", "Let's celebrate 🎉🎉🎉 tonight");
    note(&s, "single", "one 🎉 only");
    note(&s, "family", "👨‍👩‍👧 family emoji and 🇨🇳 flag");
    note(&s, "plainx", "no emoji here");
    let rows: [(&str, &[&str]); 9] = [
        ("🎉", &["party", "single"]),
        ("🎉🎉", &["party"]),
        ("🎉🎉🎉", &["party"]),
        ("🎉🎉🎉🎉", &[]),
        ("celebrate 🎉", &["party"]),
        ("👨‍👩‍👧", &["family"]),
        ("🇨🇳", &["family"]),
        ("👧", &["family"]),
        ("tonight🎉", &[]),
    ];
    for (query, want) in rows {
        assert_eq!(found(&s, query), sorted(want), "query {query:?}");
    }
}

#[test]
fn emoji_in_titles_and_tags() {
    // Case: a note titled "🚀 Launch plan" with the tag "🔥".
    // Expected: "🚀", "🔥" and "launch" each find it.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = note(&s, "🚀 Launch plan", "details");
    s.set_tags(&id, &["🔥".to_string()]).unwrap();
    for q in ["🚀", "🔥", "launch", "🚀 🔥 plan"] {
        assert_eq!(ids_of(&s.search(q, 10).unwrap()), vec![id], "{q}");
    }
}

#[test]
fn case_folding_for_accented_letters() {
    // Case: a note "École Été" (body "Ünïcode straße"); queries in the other letter case.
    // Expected: queries of 3+ characters ignore case for accented letters too ("ÉCOLE",
    // "école", "ÜNÏCODE"). Characterization of a known limit: 1–2 character queries go
    // through SQLite LIKE, which folds case for ASCII letters only, so "éc" and "ét" do not
    // find "École Été" while "Éc", "ÉT" (only the ASCII letter differs in case) and "co" do.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    note(&s, "École Été", "Ünïcode straße");
    let hit = ["École Été"];
    let rows: [(&str, &[&str]); 10] = [
        ("ÉCOLE", &hit),
        ("école", &hit),
        ("ÜNÏCODE", &hit),
        ("ünïcode", &hit),
        ("STRAßE", &hit),
        ("Éc", &hit),
        ("ÉT", &hit),
        ("CO", &hit),
        ("éc", &[]),
        ("ét", &[]),
    ];
    for (query, want) in rows {
        assert_eq!(found(&s, query), sorted(want), "query {query:?}");
    }
}

// ---------------------------------------------------------------------------------------
// Punctuation, SQL and FTS special characters
// ---------------------------------------------------------------------------------------

fn specials(s: &Store) {
    for (title, body) in [
        ("pct", "Sale: 50% off today"),
        ("num", "Sale: 500 off today"),
        ("under", "snake_case a_b name"),
        ("plain", "snakeXcase axb name"),
        ("bslash", "C:\\Users\\wen path"),
        ("quote", "She said \"hello\" and it's fine"),
        ("star", "glob foo* and bar"),
        ("prefix", "foobar baz"),
        ("ops", "stand near the AND gate, not OR"),
        ("colon", "title:secret value"),
        ("sql", "'; DROP TABLE favorite;-- attempt"),
        ("paren", "call (abc) [def] {ghi} ^jkl"),
        ("dash", "well-known e-mail -flag"),
        ("triple", "docstring \"\"\" here"),
    ] {
        note(s, title, body);
    }
}

#[test]
fn special_characters_are_always_literal() {
    // Case: 14 notes whose bodies contain %, _, \, quotes, *, -, :, ;, brackets, the words
    // AND / OR / NOT / NEAR and an SQL injection string; each query in the table.
    // Expected: no query fails, and each returns exactly the notes that contain the typed
    // characters literally: % and _ are not wildcards, * is not a prefix operator, AND / OR /
    // NOT / NEAR are ordinary words, "title:" is not a column filter, quotes need no closing.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    specials(&s);
    let rows: [(&str, &[&str]); 40] = [
        ("%", &["pct"]),
        ("50%", &["pct"]),
        ("50", &["num", "pct"]),
        ("%%", &[]),
        ("_", &["under"]),
        ("a_b", &["under"]),
        ("e_c", &["under"]),
        ("__", &[]),
        ("\\", &["bslash"]),
        ("C:\\Users", &["bslash"]),
        ("\"", &["quote", "triple"]),
        ("\"hello\"", &["quote"]),
        ("\"hello", &["quote"]),
        ("\"\"\"", &["triple"]),
        ("it's", &["quote"]),
        ("'", &["quote", "sql"]),
        ("*", &["star"]),
        ("foo*", &["star"]),
        ("foo", &["prefix", "star"]),
        ("fo*", &[]),
        ("NEAR", &["ops"]),
        ("AND", &["ops", "quote", "star"]),
        ("OR", &["ops", "sql"]),
        ("NOT", &["ops"]),
        ("near AND gate", &["ops"]),
        ("NEAR(abc)", &[]),
        ("NEAR(stand gate)", &[]),
        ("(abc)", &["paren"]),
        ("[def]", &["paren"]),
        ("{ghi}", &["paren"]),
        ("^jkl", &["paren"]),
        ("title:secret", &["colon"]),
        ("title:", &["colon"]),
        ("body:foobar", &[]),
        ("'; DROP TABLE favorite;--", &["sql"]),
        ("-flag", &["dash"]),
        ("-", &["dash", "sql"]),
        ("e-mail", &["dash"]),
        (":", &["bslash", "colon", "num", "pct"]),
        (";", &["sql"]),
    ];
    for (query, want) in rows {
        let got = s.search(query, 1000);
        assert!(got.is_ok(), "query {query:?} failed: {got:?}");
        assert_eq!(found(&s, query), sorted(want), "query {query:?}");
    }
    // Nothing was damaged by any of the queries.
    assert_eq!(s.library_counts().unwrap().all, 14);
    assert_eq!(found(&s, "").len(), 14);
}

#[test]
fn odd_queries_never_fail() {
    // Case: queries that are only punctuation, unbalanced quotes and brackets, FTS operators
    // on their own, control characters, a 10,000-character term and 300 separate terms.
    // Expected: every call returns Ok; none of them matches the single note "hello world".
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    note(&s, "hello world", "plain body");
    let long_term = "x".repeat(10_000);
    let many_terms = (0..300)
        .map(|i| format!("t{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let queries: Vec<&str> = vec![
        "\"\"\"\"",
        "((((",
        "))))",
        "*** ---",
        "AND OR NOT",
        "NEAR/2",
        "a AND",
        "\"unterminated",
        "col:",
        "^^^",
        "+++",
        "{}[]()",
        "<script>alert(1)</script>",
        "%_%_%",
        "\\\\\\",
        "\u{7}\u{8}\u{1b}",
        "\u{200b}\u{200b}\u{200b}",
        "\u{202e}abc",
        &long_term,
        &many_terms,
    ];
    for q in queries {
        let got = s.search(q, 10);
        assert!(
            got.is_ok(),
            "query {:?} failed: {got:?}",
            &q[..q.len().min(40)]
        );
        assert_eq!(got.unwrap().len(), 0, "query {:?}", &q[..q.len().min(40)]);
    }
    assert_eq!(found(&s, "hello"), sorted(&["hello world"]));
}

#[test]
fn a_nul_character_in_the_query_is_not_an_error() {
    // Case: queries with embedded NUL characters (pasted text can carry them; they are
    // invisible): "hel\0lo", "wor\0", "\0he", "h\0e" (2 characters once the NUL is gone),
    // "zz\0z", and queries that are only NULs.
    // Expected: no call fails. NULs are ignored, so the queries behave like "hello", "wor",
    // "he", "he" (all find the note "hello world"), "zzz" (finds nothing), and the NUL-only
    // queries like an empty query (list everything: 2 notes).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    note(&s, "hello world", "plain body");
    note(&s, "zebra", "unrelated");
    let hit = ["hello world"];
    let all = ["hello world", "zebra"];
    let rows: [(&str, &[&str]); 7] = [
        ("hel\0lo", &hit),
        ("wor\0", &hit),
        ("\0he", &hit),
        ("h\0e", &hit),
        ("zz\0z", &[]),
        ("\0", &all),
        ("\0\0\0\0", &all),
    ];
    for (q, want) in rows {
        let got = s.search(q, 10);
        assert!(got.is_ok(), "query {q:?} failed: {got:?}");
        assert_eq!(found(&s, q), sorted(want), "query {q:?}");
    }
}

#[test]
fn links_and_code_are_searchable_by_their_punctuation() {
    // Case: a link "https://example.com/docs/a?b=c&d=e#top" and a code snippet
    // "SELECT id, title FROM favorite WHERE pinned = 1;".
    // Expected: URL fragments with dots, slashes, ? & = # find the link; SQL text finds the code.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let link = s
        .create_text(
            FavoriteKind::Link,
            Some("Docs"),
            "https://example.com/docs/a?b=c&d=e#top",
            None,
        )
        .unwrap();
    let code = s
        .create_text(
            FavoriteKind::Code,
            Some("Query"),
            "SELECT id, title FROM favorite WHERE pinned = 1;",
            None,
        )
        .unwrap();
    for q in [
        "example.com",
        "https://example.com/docs",
        "a?b=c&d=e",
        "#top",
        "//",
        "?b",
    ] {
        assert_eq!(ids_of(&s.search(q, 10).unwrap()), vec![link], "{q}");
    }
    for q in ["select id,", "pinned = 1;", "FROM favorite WHERE", "= 1"] {
        assert_eq!(ids_of(&s.search(q, 10).unwrap()), vec![code], "{q}");
    }
}

// ---------------------------------------------------------------------------------------
// Deleted items and index maintenance
// ---------------------------------------------------------------------------------------

#[test]
fn deleted_and_purged_items_never_match_and_restored_ones_do() {
    // Case: a note findable by title ("Zebra"), body ("stripes"), tag ("zt"), notes
    // ("savanna") is deleted, restored, deleted again and purged; each time it is searched by
    // every field (long and short queries) and with an empty query.
    // Expected: found only while live (before the delete and after the restore); never
    // while in Recently Deleted or after the purge.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = note(&s, "Zebra", "stripes everywhere");
    s.set_tags(&id, &["zt".to_string()]).unwrap();
    s.update(&id, None, None, Some("savanna")).unwrap();
    let queries = ["zebra", "stripes", "savanna", "zt", "ze", "z", ""];
    let check = |live: bool, when: &str| {
        for q in queries {
            let want = if live { vec![id] } else { vec![] };
            assert_eq!(ids_of(&s.search(q, 10).unwrap()), want, "{when}: {q:?}");
        }
    };
    check(true, "live");
    s.delete(&[id]).unwrap();
    check(false, "in Recently Deleted");
    s.restore(&[id]).unwrap();
    check(true, "restored");
    s.delete(&[id]).unwrap();
    s.purge(&[id]).unwrap();
    check(false, "purged");
    s.drop_tombstones(&[id]).unwrap();
    check(false, "tombstone dropped");
}

#[test]
fn the_index_follows_every_edit() {
    // Case: a note is retitled, its body replaced, its tags replaced and its notes replaced.
    // Expected: after each edit the old word no longer matches and the new one does, for
    // both 3+ character and 2 character queries (title, body, tags) and 3+ for notes.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = note(&s, "oldtitle qa", "oldbody qb");
    s.set_tags(&id, &["oldtag".to_string(), "qc".to_string()])
        .unwrap();
    s.update(&id, None, None, Some("oldnotes")).unwrap();
    for q in [
        "oldtitle", "qa", "oldbody", "qb", "oldtag", "qc", "oldnotes",
    ] {
        assert_eq!(ids_of(&s.search(q, 10).unwrap()), vec![id], "before: {q}");
    }
    s.update(
        &id,
        Some("newtitle ra"),
        Some("newbody rb"),
        Some("newnotes"),
    )
    .unwrap();
    s.set_tags(&id, &["newtag".to_string(), "rc".to_string()])
        .unwrap();
    for q in [
        "oldtitle", "qa", "oldbody", "qb", "oldtag", "qc", "oldnotes",
    ] {
        assert_eq!(ids_of(&s.search(q, 10).unwrap()), vec![], "after: {q}");
    }
    for q in [
        "newtitle", "ra", "newbody", "rb", "newtag", "rc", "newnotes",
    ] {
        assert_eq!(ids_of(&s.search(q, 10).unwrap()), vec![id], "after: {q}");
    }
    // One row per favorite in each index, however often it was edited.
    let conn = raw_library(&s);
    let n = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(n("SELECT COUNT(*) FROM favorite_fts"), 1);
    assert_eq!(n("SELECT COUNT(*) FROM fav_short"), 1);
}

#[test]
fn records_arriving_by_sync_are_searchable_and_withdrawn_copies_are_not() {
    // Case: a text record from another device arrives; a withdrawn (hidden) copy of another
    // record arrives.
    // Expected: the first is found by title and body; the hidden one never appears, not even
    // in the unfiltered list.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rec = remote_text_record("Remote title", "remote body words");
    put(&s, &rec);
    let mut hidden = remote_text_record("", "");
    hidden.body.value = None;
    hidden.hidden = true;
    put(&s, &hidden);
    assert_eq!(ids_of(&s.search("remote title", 10).unwrap()), vec![rec.id]);
    assert_eq!(ids_of(&s.search("words", 10).unwrap()), vec![rec.id]);
    assert_eq!(ids_of(&s.search("", 10).unwrap()), vec![rec.id]);
    assert_eq!(s.library_counts().unwrap().all, 1);
}

// ---------------------------------------------------------------------------------------
// Ordering, filters, paging
// ---------------------------------------------------------------------------------------

#[test]
fn results_are_ordered_pinned_first_then_newest() {
    // Case: notes m0..m5 all containing "match" (created in that order), m1 and m4 pinned;
    // an unrelated newer note; searched with "match" (full text) and "ma" (short query).
    // Expected: [m4, m1, m5, m3, m2, m0] for both: the same order as the plain list, not a
    // relevance ranking.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let m: Vec<RecordId> = (0..6)
        .map(|i| note(&s, &format!("m{i}"), &format!("match number {i}")))
        .collect();
    note(&s, "other", "unrelated");
    s.set_pinned(&m[1], true).unwrap();
    s.set_pinned(&m[4], true).unwrap();
    let want = vec![m[4], m[1], m[5], m[3], m[2], m[0]];
    assert_eq!(ids_of(&s.search("match", 100).unwrap()), want);
    assert_eq!(ids_of(&s.search("ma", 100).unwrap()), want);
    assert_eq!(ids_of(&s.search("match number", 100).unwrap()), want);
}

#[test]
fn paging_covers_every_result_once() {
    // Case: 25 matching notes; pages of 10 at offsets 0, 10, 20, 30; limit 0; a huge limit;
    // a huge offset.
    // Expected: page sizes 10, 10, 5, 0; the pages joined equal the full result in order;
    // limit 0 → nothing; limit usize::MAX → all 25; offset usize::MAX → nothing.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for i in 0..25 {
        note(&s, &format!("item {i:02}"), "needle in every body");
    }
    for i in 0..5 {
        note(&s, &format!("hay {i}"), "nothing to see");
    }
    let page = |offset: usize, limit: usize| -> Vec<RecordId> {
        ids_of(
            &s.list(&ListQuery {
                text: "needle".into(),
                offset,
                limit,
                ..Default::default()
            })
            .unwrap(),
        )
    };
    let all = page(0, 1000);
    assert_eq!(all.len(), 25);
    let (p0, p1, p2, p3) = (page(0, 10), page(10, 10), page(20, 10), page(30, 10));
    assert_eq!((p0.len(), p1.len(), p2.len(), p3.len()), (10, 10, 5, 0));
    assert_eq!([p0, p1, p2].concat(), all);
    assert_eq!(page(0, 0), vec![]);
    assert_eq!(page(0, usize::MAX), all);
    assert_eq!(page(25, 10), vec![]);
    assert_eq!(page(usize::MAX, 10), vec![]);
    assert_eq!(page(24, usize::MAX), vec![all[24]]);
}

#[test]
fn the_default_page_holds_200_items_and_search_takes_its_own_limit() {
    // Case: 205 notes; ListQuery::default(); search("", 3); search("", 500).
    // Expected: 200 rows; 3 rows; 205 rows.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let items: Vec<NewText> = (0..205)
        .map(|i| NewText {
            kind: FavoriteKind::Text,
            title: None,
            body: format!("note {i}"),
            collection: None,
            tags: Vec::new(),
        })
        .collect();
    s.create_texts(&items).unwrap();
    assert_eq!(s.list(&ListQuery::default()).unwrap().len(), 200);
    assert_eq!(s.search("", 3).unwrap().len(), 3);
    assert_eq!(s.search("", 500).unwrap().len(), 205);
}

#[test]
fn kind_filter_table() {
    // Case: one favorite of each kind, all containing the word "common" in the title.
    // Expected: All → 6 kinds; Text → text and code; Links → link; Images → image;
    // Files → file and video; the same with and without the search text "common".
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for kind in ALL_KINDS {
        let m = make_favorite(&s, src.path(), kind);
        s.update(
            &m.id,
            Some(&format!("common {}", kind.as_str())),
            None,
            None,
        )
        .unwrap();
    }
    use FavoriteKind::*;
    let rows: [(KindFilter, &[FavoriteKind]); 5] = [
        (KindFilter::All, &[Text, Link, Code, Image, Video, File]),
        (KindFilter::Text, &[Text, Code]),
        (KindFilter::Links, &[Link]),
        (KindFilter::Images, &[Image]),
        (KindFilter::Files, &[Video, File]),
    ];
    for (filter, want) in rows {
        for text in ["", "common", "co"] {
            let mut got: Vec<&str> = s
                .list(&ListQuery {
                    text: text.into(),
                    kind: filter,
                    ..Default::default()
                })
                .unwrap()
                .iter()
                .map(|f| f.kind.as_str())
                .collect();
            got.sort();
            let mut want: Vec<&str> = want.iter().map(|k| k.as_str()).collect();
            want.sort();
            assert_eq!(got, want, "{filter:?} with text {text:?}");
        }
    }
}

#[test]
fn collection_filter_combines_with_text_and_kind() {
    // Case: collection C holds a note "apple pie" and a link "apple site"; Unsorted holds a
    // note "apple tart"; a sub-collection of C holds a note "apple cake".
    // Expected: In(C) + "apple" → the two direct items (sub-collections are not included);
    // In(C) + "apple" + Links → the link; Unsorted + "apple" → the tart; All + "apple" → 4;
    // In(C) + "tart" → nothing.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c = s.create_collection("C", None).unwrap();
    let sub = s.create_collection("Sub", Some(c)).unwrap();
    let pie = s
        .create_text(FavoriteKind::Text, Some("apple pie"), "x", Some(c))
        .unwrap();
    let site = s
        .create_text(
            FavoriteKind::Link,
            Some("apple site"),
            "https://a.example",
            Some(c),
        )
        .unwrap();
    let tart = s
        .create_text(FavoriteKind::Text, Some("apple tart"), "x", None)
        .unwrap();
    s.create_text(FavoriteKind::Text, Some("apple cake"), "x", Some(sub))
        .unwrap();
    let q = |text: &str, collection, kind| -> Vec<RecordId> {
        let mut v = ids_of(
            &s.list(&ListQuery {
                text: text.into(),
                collection,
                kind,
                ..Default::default()
            })
            .unwrap(),
        );
        v.sort();
        v
    };
    let mut both = vec![pie, site];
    both.sort();
    assert_eq!(q("apple", CollectionFilter::In(c), KindFilter::All), both);
    assert_eq!(
        q("apple", CollectionFilter::In(c), KindFilter::Links),
        vec![site]
    );
    assert_eq!(
        q("apple", CollectionFilter::Unsorted, KindFilter::All),
        vec![tart]
    );
    assert_eq!(q("apple", CollectionFilter::All, KindFilter::All).len(), 4);
    assert_eq!(q("tart", CollectionFilter::In(c), KindFilter::All), vec![]);
    assert_eq!(
        q("ap", CollectionFilter::In(c), KindFilter::Text),
        vec![pie]
    );
}

#[test]
fn many_items_with_the_same_text_are_all_returned() {
    // Case: 300 notes with the identical body "duplicate content 重复".
    // Expected: "duplicate", "重复" and "重" each return all 300 (given a large enough limit).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let items: Vec<NewText> = (0..300)
        .map(|_| NewText {
            kind: FavoriteKind::Text,
            title: None,
            body: "duplicate content 重复".into(),
            collection: None,
            tags: Vec::new(),
        })
        .collect();
    s.create_texts(&items).unwrap();
    for q in ["duplicate", "重复", "重"] {
        assert_eq!(s.search(q, 1000).unwrap().len(), 300, "{q}");
    }
}

// ---------------------------------------------------------------------------------------
// Test-library generator
// ---------------------------------------------------------------------------------------

#[test]
fn rng_is_a_fixed_xorshift_sequence() {
    // Case: Rng::new(1) and Rng::new(0) (seed 0 is replaced by 1); below(n) for 1,000 draws.
    // Expected: the first value for seed 1 is 1,082,269,761 (xorshift 13/7/17); seed 0 gives
    // the same sequence; below(7) is always < 7.
    let mut a = lp_store::testgen::Rng::new(1);
    let mut b = lp_store::testgen::Rng::new(0);
    assert_eq!(a.next_u64(), 1_082_269_761);
    assert_eq!(b.next_u64(), 1_082_269_761);
    for _ in 0..100 {
        assert_eq!(a.next_u64(), b.next_u64());
    }
    for _ in 0..1000 {
        assert!(a.below(7) < 7);
    }
}

#[test]
fn generated_library_is_deterministic_and_creatable() {
    // Case: generate(200, 42) twice and generate(200, 43) once; then create the 200 items.
    // Expected: the same seed gives identical items; another seed differs; every item is a
    // text kind with a non-empty body carrying its index (text: ends with " #i", code:
    // "// #i", link: "https://example.com/i/…"); all 200 are created and item 137 is found
    // by searching for its body.
    let a = lp_store::testgen::generate(200, 42);
    let b = lp_store::testgen::generate(200, 42);
    let c = lp_store::testgen::generate(200, 43);
    assert_eq!(a.len(), 200);
    let key = |v: &[NewText]| -> Vec<(FavoriteKind, String, Vec<String>)> {
        v.iter()
            .map(|t| (t.kind, t.body.clone(), t.tags.clone()))
            .collect()
    };
    assert_eq!(key(&a), key(&b));
    assert_ne!(key(&a), key(&c));
    for (i, t) in a.iter().enumerate() {
        assert!(t.kind.is_textual(), "item {i}");
        assert!(t.title.is_none() && t.collection.is_none(), "item {i}");
        match t.kind {
            FavoriteKind::Link => assert!(
                t.body.starts_with(&format!("https://example.com/{i}/")),
                "item {i}: {}",
                t.body
            ),
            FavoriteKind::Code => {
                assert!(
                    t.body.ends_with(&format!("// #{i}")),
                    "item {i}: {}",
                    t.body
                )
            }
            _ => assert!(t.body.ends_with(&format!(" #{i}")), "item {i}: {}", t.body),
        }
        assert!(t.tags.len() <= 1, "item {i}");
    }
    assert_eq!(lp_store::testgen::generate(0, 42).len(), 0);

    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let ids = s.create_texts(&a).unwrap();
    assert_eq!(ids.len(), 200);
    assert_eq!(s.library_counts().unwrap().all, 200);
    assert_eq!(
        s.favorite(&ids[137]).unwrap().body.as_deref(),
        Some(a[137].body.as_str())
    );
}
