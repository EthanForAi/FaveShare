mod common;

use common::*;
use lp_model::FavoriteKind;
use lp_store::{CollectionFilter, KindFilter, ListQuery, Store};
use std::time::Instant;

fn titles(v: &[lp_store::FavoriteSummary]) -> Vec<String> {
    let mut t: Vec<String> = v.iter().map(|f| f.title.clone()).collect();
    t.sort();
    t
}

// Case: five English and Chinese favorites (one with tag 客户 and notes "remember the invoice"),
// searched by English words, Chinese of 1, 2 and 3+ characters, mixed terms, wildcards, filters,
// after a delete, and paged.
// Expected: each query returns exactly the one matching title (case-insensitive, notes, tags and
// body prefix included); "销售 revenue", "%" and "\"" return nothing; collection/kind filters give
// 1, 0, 1; a deleted item no longer matches; two pages of 2 have no shared ids.
#[test]
fn english_and_chinese_queries() {
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let work = s.create_collection("工作", None).unwrap();
    s.create_text(
        FavoriteKind::Text,
        Some("Quarterly Report"),
        "Revenue grew in Q3",
        Some(work),
    )
    .unwrap();
    s.create_text(
        FavoriteKind::Text,
        Some("销售报告"),
        "第三季度销售额增长了百分之十二",
        Some(work),
    )
    .unwrap();
    s.create_text(
        FavoriteKind::Link,
        Some("设计稿"),
        "https://example.com/设计",
        None,
    )
    .unwrap();
    s.create_text(
        FavoriteKind::Code,
        Some("snippet"),
        "let total = price * qty;",
        None,
    )
    .unwrap();
    let id = s
        .create_text(FavoriteKind::Text, Some("Notes"), "misc", None)
        .unwrap();
    s.set_tags(&id, &["客户".into()]).unwrap();
    s.update(&id, None, None, Some("remember the invoice"))
        .unwrap();

    // English, case-insensitive, 3+ characters → FTS trigram.
    assert_eq!(
        titles(&s.search("report", 50).unwrap()),
        vec!["Quarterly Report"]
    );
    assert_eq!(
        titles(&s.search("REVENUE", 50).unwrap()),
        vec!["Quarterly Report"]
    );
    assert_eq!(
        titles(&s.search("invoice", 50).unwrap()),
        vec!["Notes"],
        "notes are indexed"
    );
    assert_eq!(titles(&s.search("price * q", 50).unwrap()), vec!["snippet"]);
    // Chinese 3+ characters → FTS.
    assert_eq!(titles(&s.search("销售额", 50).unwrap()), vec!["销售报告"]);
    // Chinese 2 characters → LIKE fallback (title, tags, body prefix).
    assert_eq!(titles(&s.search("销售", 50).unwrap()), vec!["销售报告"]);
    assert_eq!(
        titles(&s.search("客户", 50).unwrap()),
        vec!["Notes"],
        "tags"
    );
    assert_eq!(
        titles(&s.search("季度", 50).unwrap()),
        vec!["销售报告"],
        "body prefix"
    );
    assert_eq!(titles(&s.search("设计", 50).unwrap()), vec!["设计稿"]);
    // One character.
    assert_eq!(titles(&s.search("稿", 50).unwrap()), vec!["设计稿"]);
    // Mixed terms are ANDed.
    assert_eq!(
        titles(&s.search("销售 增长了", 50).unwrap()),
        vec!["销售报告"]
    );
    assert!(s.search("销售 revenue", 50).unwrap().is_empty());
    // LIKE wildcards are literal.
    assert!(s.search("%", 50).unwrap().is_empty());
    assert!(s.search("\"", 50).unwrap().is_empty());
    // Combined with filters.
    let q = ListQuery {
        text: "销售".into(),
        collection: CollectionFilter::In(work),
        ..Default::default()
    };
    assert_eq!(s.list(&q).unwrap().len(), 1);
    let q = ListQuery {
        text: "设计".into(),
        collection: CollectionFilter::In(work),
        ..Default::default()
    };
    assert!(s.list(&q).unwrap().is_empty());
    let q = ListQuery {
        text: "设计".into(),
        kind: KindFilter::Links,
        ..Default::default()
    };
    assert_eq!(s.list(&q).unwrap().len(), 1);
    // Deleted items do not show.
    let all = s.search("report", 50).unwrap();
    s.delete(&[all[0].id]).unwrap();
    assert!(s.search("report", 50).unwrap().is_empty());
    // Paging.
    let p1 = s
        .list(&ListQuery {
            limit: 2,
            ..Default::default()
        })
        .unwrap();
    let p2 = s
        .list(&ListQuery {
            limit: 2,
            offset: 2,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(p1.len(), 2);
    assert_eq!(p2.len(), 2);
    assert!(p1.iter().all(|a| p2.iter().all(|b| a.id != b.id)));
}

fn bench(s: &Store, label: &str, q: &str) -> u128 {
    // Warm once, then take the worst of three runs.
    let _ = s.search(q, 200).unwrap();
    let mut worst = 0;
    let mut hits = 0;
    for _ in 0..3 {
        let t = Instant::now();
        let r = s.search(q, 200).unwrap();
        let ms = t.elapsed().as_millis();
        worst = worst.max(ms);
        hits = r.len();
    }
    println!("{label:<24} {q:<12} {hits:>4} hits {worst:>5} ms");
    worst
}

fn run_bench(n: usize) -> u128 {
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let items = lp_store::testgen::generate(n, 42);
    let t = Instant::now();
    for chunk in items.chunks(10_000) {
        s.create_texts(chunk).unwrap();
    }
    println!("generated {n} favorites in {} ms", t.elapsed().as_millis());
    let mut worst = 0;
    for (label, q) in [
        ("english word (fts)", "invoice"),
        ("english rare (fts)", "#4242"),
        ("chinese 3+ (fts)", "服务器"),
        ("chinese 4 (fts)", "销售报告"),
        ("chinese 2 (like)", "销售"),
        ("chinese 2 rare (like)", "菜谱"),
        ("chinese 1 (like)", "菜"),
        ("english 2 (like)", "qu"),
        ("mixed", "销售 report"),
        ("no match 2", "鲸鱼"),
        ("no match 5", "zzzzz"),
    ] {
        worst = worst.max(bench(&s, label, q));
    }
    let t = Instant::now();
    let _ = s.list(&ListQuery::default()).unwrap();
    println!(
        "first page (no query)        {:>5} ms",
        t.elapsed().as_millis()
    );
    worst
}

// Case: 5,000 generated favorites, 11 queries each run 3 times (debug build).
// Expected: the slowest query takes under 500 ms.
#[test]
fn search_bench_small() {
    // Always-on smaller benchmark; generous bound for debug builds on CI.
    let worst = run_bench(5_000);
    assert!(worst < 500, "worst query {worst} ms");
}

/// TC35: 100,000 favorites, every query ≤ 500 ms. Run with
/// `cargo test -p lp-store --release --test search -- --ignored --nocapture`.
// Case: 100,000 generated favorites, same 11 queries (ignored by default; run in release).
// Expected: the slowest query takes at most 500 ms.
#[test]
#[ignore]
fn search_bench_100k() {
    let worst = run_bench(100_000);
    assert!(worst <= 500, "worst query {worst} ms");
}
