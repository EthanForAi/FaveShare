//! Limits and odd input through the boundary: page caps, search text that looks like query
//! syntax, control characters and other unusual strings, an explicit listen port.

mod common;

use common::*;
use lp_ffi::*;
use std::sync::Arc;

// Case: 2,001 favorites, then `favorites` with limit 2,001, u32::MAX and 2,000.
// Expected: at most 2,000 rows come back (MAX_PAGE) whatever the limit; offset 2,000 with
// limit 10 returns the 1 remaining favorite; `counts().all` is 2,001.
#[test]
fn favorites_pages_are_capped_at_2000() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        for i in 0..2001 {
            note(&n, &format!("n{i}")).await;
        }
        let page = |offset: u32, limit: u32| {
            let n = &n;
            async move {
                n.favorites(FfiFavoriteQuery {
                    offset,
                    limit,
                    ..query()
                })
                .await
                .unwrap()
                .len()
            }
        };
        for (label, limit, want) in [
            ("limit 2001", 2001, 2000),
            ("limit u32::MAX", u32::MAX, 2000),
            ("limit 2000", 2000, 2000),
            ("limit 1999", 1999, 1999),
        ] {
            assert_eq!(page(0, limit).await, want, "{label}");
        }
        assert_eq!(page(2000, 10).await, 1, "the rest");
        assert_eq!(n.counts().await.unwrap().all, 2001);
        n.shutdown().await;
    });
}

// Case: search text made of characters that mean something to SQL LIKE or FTS query syntax:
// "%", "_", a quote, a double quote, "*", "-", "OR", "NEAR(", a backslash, "()".
// Expected: no call fails; each finds exactly the one favorite whose body contains that
// literal text (never every favorite, never an error), and "%" alone does not match the
// favorite without a "%".
#[test]
fn search_text_that_looks_like_query_syntax_is_taken_literally() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        let bodies = [
            "growth was 100% this year",
            "snake_case_name here",
            "it's Wen's note",
            "she said \"hello\" twice",
            "glob star* pattern",
            "minus -sign word",
            "this OR that",
            "NEAR( bracket",
            "back\\slash path",
            "empty () parens",
            "plain words only",
        ];
        let mut ids = Vec::new();
        for b in bodies {
            ids.push(note(&n, b).await);
        }
        let rows: [(&str, usize); 10] = [
            ("100%", 0),
            ("snake_case", 1),
            ("Wen's", 2),
            ("\"hello\"", 3),
            ("star*", 4),
            ("-sign", 5),
            ("this OR that", 6),
            ("NEAR(", 7),
            ("back\\slash", 8),
            ("()", 9),
        ];
        for (text, want) in rows {
            let r = n
                .favorites(FfiFavoriteQuery {
                    text: text.into(),
                    ..query()
                })
                .await;
            let found: Vec<String> = match r {
                Ok(v) => v.into_iter().map(|s| s.id).collect(),
                Err(e) => panic!("search {text:?} failed: {e:?}"),
            };
            assert_eq!(found, vec![ids[want].clone()], "search {text:?}");
        }
        n.shutdown().await;
    });
}

// Case: bodies, notes, tags and a collection name with a NUL character, CR LF line ends, a
// byte-order mark, zero-width joiners, a lone tab and trailing spaces.
// Expected: body and notes come back exactly as written (no character dropped or changed);
// tags and the collection name come back exactly as given for these values.
#[test]
fn control_and_invisible_characters_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        let bodies = [
            "nul\u{0}inside",
            "line one\r\nline two\r\n",
            "\u{feff}starts with a BOM",
            "family 👨\u{200d}👩\u{200d}👧 emoji",
            "tab\there",
            "trailing spaces   ",
        ];
        for body in bodies {
            let id = note(&n, body).await;
            n.update(id.clone(), None, None, Some(body.into()))
                .await
                .unwrap();
            let d = n.favorite(id).await.unwrap();
            assert_eq!(d.body.as_deref(), Some(body), "body {body:?}");
            assert_eq!(d.notes, body, "notes {body:?}");
        }
        let id = note(&n, "tagged").await;
        let tags = vec!["👨\u{200d}👩\u{200d}👧".to_string(), "عائلة".to_string()];
        n.set_tags(id.clone(), tags.clone()).await.unwrap();
        let mut got = n.favorite(id).await.unwrap().tags;
        got.sort();
        let mut want = tags;
        want.sort();
        assert_eq!(got, want);
        let c = n
            .create_collection("家庭 👨\u{200d}👩\u{200d}👧".into(), None)
            .await
            .unwrap();
        let cols = n.collections().await.unwrap();
        let col = cols.iter().find(|x| x.id == c).expect("collection listed");
        assert_eq!(col.name, "家庭 👨\u{200d}👩\u{200d}👧");
        n.shutdown().await;
    });
}

// Case: `start` with `listen_port` set to a free port chosen by the test.
// Expected: the node listens and advertises exactly that port.
#[test]
fn an_explicit_listen_port_is_used() {
    let free = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = config(tmp.path(), "Studio");
    cfg.listen_port = Some(free);
    let n = start_with(cfg, Arc::new(MemSecrets::default()));
    block(async {
        n.set_network_allowed(true).await;
        assert_eq!(n.discovery_info().map(|d| d.port), Some(free));
        n.shutdown().await;
    });
}
