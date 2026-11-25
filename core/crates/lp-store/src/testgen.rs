//! Deterministic generator of realistic test favorites (English and Chinese text, links,
//! code), used by `lp gen-library` and the search benchmark.

use crate::library::NewText;
use lp_model::FavoriteKind;

const EN: &[&str] = &[
    "report",
    "meeting",
    "invoice",
    "design",
    "quarterly",
    "sales",
    "budget",
    "travel",
    "recipe",
    "password",
    "address",
    "project",
    "launch",
    "review",
    "contract",
    "client",
    "server",
    "deploy",
    "photo",
    "summary",
    "the",
    "and",
    "for",
    "with",
    "notes",
    "draft",
    "final",
    "plan",
    "update",
    "schedule",
];
const ZH: &[&str] = &[
    "销售",
    "报告",
    "会议",
    "设计",
    "预算",
    "旅行",
    "客户",
    "项目",
    "合同",
    "发票",
    "季度",
    "总结",
    "计划",
    "地址",
    "照片",
    "上线",
    "评审",
    "草稿",
    "最终",
    "更新",
    "日程",
    "菜谱",
    "服务器",
    "部署",
    "我们",
    "今天",
    "明天",
];
const CODE: &[&str] = &[
    "let total = price * qty;",
    "SELECT id, title FROM favorite WHERE pinned = 1;",
    "git rebase -i HEAD~3",
    "func greet(_ name: String) -> String { \"Hello, \\(name)\" }",
    "docker compose up -d --build",
];

/// A tiny xorshift PRNG (no external dependency, stable across platforms).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.max(1))
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
}

/// `n` favorites: about half Chinese and half English text, 10% links, 10% code, some tags.
/// Bodies end with `#<index>` so individual items can be searched for.
pub fn generate(n: usize, seed: u64) -> Vec<NewText> {
    let mut rng = Rng::new(seed);
    (0..n)
        .map(|i| {
            let kind = match rng.below(10) {
                0 => FavoriteKind::Link,
                1 => FavoriteKind::Code,
                _ => FavoriteKind::Text,
            };
            let body = match kind {
                FavoriteKind::Link => {
                    format!("https://example.com/{i}/{}", EN[rng.below(EN.len())])
                }
                FavoriteKind::Code => format!("{} // #{i}", CODE[rng.below(CODE.len())]),
                _ => {
                    let zh = rng.below(2) == 0;
                    let words = 5 + rng.below(40);
                    let mut body = String::new();
                    for _ in 0..words {
                        if zh {
                            body.push_str(ZH[rng.below(ZH.len())]);
                        } else {
                            body.push_str(EN[rng.below(EN.len())]);
                            body.push(' ');
                        }
                    }
                    format!("{body} #{i}")
                }
            };
            let tags = if rng.below(5) == 0 {
                vec![if rng.below(2) == 0 {
                    ZH[rng.below(ZH.len())]
                } else {
                    EN[rng.below(EN.len())]
                }
                .to_string()]
            } else {
                Vec::new()
            };
            NewText {
                kind,
                title: None,
                body,
                collection: None,
                tags,
            }
        })
        .collect()
}
