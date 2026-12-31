//! イベントの保存と検索（DO の SQLite）。
//!
//! SQL は src/sql/ に置く。結合テストが同じファイルの EXPLAIN QUERY PLAN を確かめるため。
//! イベントを物理削除する SQL は書かない。

use serde::Deserialize;
use worker::{Result, SqlStorage, SqlStorageValue, Storage};

use crate::event::{Event, KIND_DELETION, is_expired};
use crate::filter::Filter;
use crate::limits::MAX_LIMIT;
use crate::status::{self, Version};

/// スキーマの変更は、ここに足していく（適用済みのものは書き換えない）
const MIGRATIONS: &[&str] = &[include_str!("sql/migrations/0001_init.sql")];

/// JavaScript の数値で正確に表せる最大の整数
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

pub struct Store {
    storage: Storage,
    sql: SqlStorage,
}

#[derive(Debug, PartialEq)]
pub enum Saved {
    Duplicate,
    /// 保存した。active でなければ配信しない
    New {
        active: bool,
    },
}

/// 検索の結果。新しい順、同じ時刻なら id の昇順に並ぶ
#[derive(Debug, Deserialize)]
pub struct Row {
    pub id: String,
    kind: u16,
    created_at: u64,
    expires_at: Option<u64>,
    /// イベントの JSON
    pub raw: String,
}

impl Row {
    fn comes_before(&self, other: &Self) -> bool {
        (other.created_at, &self.id) < (self.created_at, &other.id)
    }
}

impl Store {
    pub fn open(storage: Storage) -> Result<Self> {
        let store = Self {
            sql: storage.sql(),
            storage,
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<()> {
        #[derive(Deserialize)]
        struct Applied {
            version: usize,
        }
        self.storage.transaction_sync(|| {
            self.sql.exec(
                "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY)",
                None,
            )?;
            let applied = self
                .sql
                .exec(
                    "SELECT coalesce(max(version), 0) AS version FROM schema_migrations",
                    None,
                )?
                .one::<Applied>()?
                .version;
            for (index, migration) in MIGRATIONS.iter().enumerate().skip(applied) {
                self.sql.exec(migration, None)?;
                self.sql.exec(
                    "INSERT INTO schema_migrations (version) VALUES (?)",
                    vec![int(index as u64 + 1)],
                )?;
            }
            Ok(())
        })
    }

    /// イベントの保存と、それに伴う置き換え・削除を、1つのトランザクションで行う
    pub fn save(&self, event: &Event, now: u64) -> Result<Saved> {
        self.storage.transaction_sync(|| {
            if self
                .first::<Id>(include_str!("sql/exists.sql"), vec![text(&event.id)])?
                .is_some()
            {
                return Ok(Saved::Duplicate);
            }

            let latest = self.latest_version(event)?;
            let decision = status::decide(event, latest.as_ref(), self.deletion_of(event)?);
            let tags = event.indexed_tags();
            self.sql.exec(
                include_str!("sql/insert_event.sql"),
                vec![
                    text(&event.id),
                    int(event.kind.into()),
                    int(event.created_at),
                    event.d_tag().into(),
                    event.expires_at().map(int).unwrap_or(SqlStorageValue::Null),
                    decision.status.into(),
                    decision.changed_by.into(),
                    int(tags.is_some().into()),
                    event.to_json().into(),
                    int(now),
                ],
            )?;
            for (name, value) in tags.into_iter().flatten() {
                self.sql.exec(
                    include_str!("sql/insert_tag.sql"),
                    vec![
                        text(name),
                        text(value),
                        int(event.created_at),
                        text(&event.id),
                    ],
                )?;
            }

            if let Some(latest) = latest.filter(|_| decision.replaces_latest) {
                self.sql.exec(
                    include_str!("sql/replace_event.sql"),
                    vec![text(&event.id), text(&latest.id)],
                )?;
            }
            if event.kind == KIND_DELETION {
                self.apply_deletion(event)?;
            }
            Ok(Saved::New {
                active: decision.status == status::ACTIVE,
            })
        })
    }

    fn latest_version(&self, event: &Event) -> Result<Option<Version>> {
        let Some(d_tag) = event.d_tag() else {
            return Ok(None);
        };
        self.first(
            include_str!("sql/latest_version.sql"),
            vec![int(event.kind.into()), text(d_tag)],
        )
    }

    /// 先に届いていた kind 5 のうち、このイベントを対象にしているものを探す
    fn deletion_of(&self, event: &Event) -> Result<Option<String>> {
        if !status::can_be_deleted(event) {
            return Ok(None);
        }
        let mut found = self.first::<Id>(
            include_str!("sql/deletion_by_id.sql"),
            vec![text(&event.id)],
        )?;
        if let (None, Some(address)) = (&found, event.address()) {
            found = self.first::<Id>(
                include_str!("sql/deletion_by_address.sql"),
                vec![address.into(), int(event.created_at)],
            )?;
        }
        if let Some(found) = found {
            return Ok(Some(found.id));
        }
        for row in self
            .sql
            .exec(include_str!("sql/unindexed_deletions.sql"), None)?
            .next::<Raw>()
        {
            let deletion: Event = serde_json::from_str(&row?.raw)?;
            if status::deletes(&deletion, event) {
                return Ok(Some(deletion.id));
            }
        }
        Ok(None)
    }

    fn apply_deletion(&self, deletion: &Event) -> Result<()> {
        for id in deletion.tag_values("e") {
            self.sql.exec(
                include_str!("sql/delete_by_id.sql"),
                vec![text(&deletion.id), text(id)],
            )?;
        }
        for address in deletion.tag_values("a") {
            if let Some((kind, d_tag)) = status::parse_address(address, &deletion.pubkey) {
                self.sql.exec(
                    include_str!("sql/delete_by_address.sql"),
                    vec![
                        text(&deletion.id),
                        int(kind.into()),
                        text(d_tag),
                        int(deletion.created_at),
                    ],
                )?;
            }
        }
        Ok(())
    }

    /// どれかのフィルタに一致する、配信中のイベント。`limit` はフィルタごとに効く
    pub fn query(&self, filters: &[Filter], now: u64) -> Result<Vec<Row>> {
        let mut rows = Vec::new();
        for filter in filters {
            rows.extend(self.query_one(filter, now)?);
        }
        rows.sort_by(|a, b| (b.created_at, &a.id).cmp(&(a.created_at, &b.id)));
        rows.dedup_by(|a, b| a.id == b.id);
        Ok(rows)
    }

    /// 並び順どおりに読める範囲（scan）に分け、新しいものから順に取り出して、`limit` 件で止める
    fn query_one(&self, filter: &Filter, now: u64) -> Result<Vec<Row>> {
        let limit = filter.limit.unwrap_or(MAX_LIMIT);
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut scans = Vec::new();
        for (sql, bindings, check_tags) in plan(filter) {
            let scan = Scan {
                rows: self.sql.exec(sql, bindings)?.next::<Row>(),
                filter,
                now,
                check_tags,
            };
            scans.extend(Peeked::new(scan)?);
        }
        let mut rows = Vec::new();
        while rows.len() < limit {
            let Some(newest) = (0..scans.len()).reduce(|a, b| {
                if scans[b].head.comes_before(&scans[a].head) {
                    b
                } else {
                    a
                }
            }) else {
                break;
            };
            let (row, more) = scans[newest].advance()?;
            if !more {
                scans.swap_remove(newest);
            }
            // 1つのイベントが、同じタグの複数の値に一致することがある
            if rows.last().is_none_or(|last: &Row| last.id != row.id) {
                rows.push(row);
            }
        }
        Ok(rows)
    }

    fn first<T: serde::de::DeserializeOwned>(
        &self,
        sql: &str,
        bindings: Vec<SqlStorageValue>,
    ) -> Result<Option<T>> {
        self.sql.exec(sql, bindings)?.next::<T>().next().transpose()
    }
}

/// フィルタを、索引で新しい順に読める範囲に分ける。
/// 戻り値は（SQL、値、タグの条件を Rust 側で照合するか）
fn plan(filter: &Filter) -> Vec<(&'static str, Vec<SqlStorageValue>, bool)> {
    let since = int(filter.since.unwrap_or(0));
    let until = int(filter.until.unwrap_or(MAX_SAFE_INTEGER));
    let range = |mut bindings: Vec<SqlStorageValue>| {
        bindings.extend([since.clone(), until.clone()]);
        bindings
    };
    let check_tags = !filter.tags.is_empty();

    if let Some(ids) = &filter.ids {
        let sql = include_str!("sql/get_active.sql");
        return ids
            .iter()
            .map(|id| (sql, vec![text(id)], check_tags))
            .collect();
    }
    // 値がいちばん少ないタグの索引を使い、残りの条件は読んだ行で照合する
    if let Some((name, values)) = filter.tags.iter().min_by_key(|(_, values)| values.len()) {
        let more_tags = filter.tags.len() > 1;
        return values
            .iter()
            .map(|value| {
                let bindings = range(vec![text(name), text(value)]);
                (include_str!("sql/scan_tag.sql"), bindings, more_tags)
            })
            // タグが多すぎて tags 表に入れなかったイベント
            .chain([(include_str!("sql/scan_unindexed.sql"), range(vec![]), true)])
            .collect();
    }
    if let Some(kinds) = &filter.kinds {
        let sql = include_str!("sql/scan_kind.sql");
        return kinds
            .iter()
            .map(|kind| (sql, range(vec![int(*kind)]), false))
            .collect();
    }
    vec![(include_str!("sql/scan_time.sql"), range(vec![]), false)]
}

/// 1つの範囲を読み進め、残りの条件に合う行だけを返す
struct Scan<'a, I> {
    rows: I,
    filter: &'a Filter,
    now: u64,
    check_tags: bool,
}

impl<I: Iterator<Item = Result<Row>>> Scan<'_, I> {
    fn next(&mut self) -> Result<Option<Row>> {
        while let Some(row) = self.rows.next() {
            let row = row?;
            if !is_expired(row.expires_at, self.now) && self.matches(&row)? {
                return Ok(Some(row));
            }
        }
        Ok(None)
    }

    fn matches(&self, row: &Row) -> Result<bool> {
        let in_range = self
            .filter
            .since
            .is_none_or(|since| row.created_at >= since)
            && self
                .filter
                .until
                .is_none_or(|until| row.created_at <= until);
        if !in_range || !self.filter.matches_kind(row.kind) {
            return Ok(false);
        }
        Ok(!self.check_tags || self.filter.matches_tags(&serde_json::from_str(&row.raw)?))
    }
}

/// 次の行を先に読んである範囲
struct Peeked<'a, I> {
    head: Row,
    scan: Scan<'a, I>,
}

impl<'a, I: Iterator<Item = Result<Row>>> Peeked<'a, I> {
    fn new(mut scan: Scan<'a, I>) -> Result<Option<Self>> {
        Ok(scan.next()?.map(|head| Self { head, scan }))
    }

    /// 先頭の行を取り出す。続きがなければ false を返し、この範囲はもう使えない
    fn advance(&mut self) -> Result<(Row, bool)> {
        let next = self.scan.next()?;
        let more = next.is_some();
        let empty = Row {
            id: String::new(),
            kind: 0,
            created_at: 0,
            expires_at: None,
            raw: String::new(),
        };
        Ok((
            std::mem::replace(&mut self.head, next.unwrap_or(empty)),
            more,
        ))
    }
}

#[derive(Deserialize)]
struct Id {
    id: String,
}

#[derive(Deserialize)]
struct Raw {
    raw: String,
}

fn text(value: &str) -> SqlStorageValue {
    value.into()
}

fn int(value: u64) -> SqlStorageValue {
    SqlStorageValue::Integer(value.min(MAX_SAFE_INTEGER) as i64)
}
