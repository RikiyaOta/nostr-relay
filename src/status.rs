//! 保存するイベントの状態の判定（置き換えと、NIP-09 の削除）

use serde::Deserialize;

use crate::event::{Event, KIND_DELETION};

pub const ACTIVE: &str = "active";
pub const REPLACED: &str = "replaced";
pub const DELETED: &str = "deleted";

/// 同じ kind・`d` タグの中での版
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Version {
    pub id: String,
    pub created_at: u64,
}

impl Version {
    /// この版が、もう一方より優先されるか。同じ時刻なら id が辞書順で小さい方を残す
    fn wins_over(&self, event: &Event) -> bool {
        (self.created_at, &event.id) > (event.created_at, &self.id)
    }
}

#[derive(Debug, PartialEq)]
pub struct Decision {
    pub status: &'static str,
    /// 置き換え・削除の原因になったイベントの id
    pub changed_by: Option<String>,
    /// 新しく届いたイベントが、これまでの最新版を置き換えるか
    pub replaces_latest: bool,
}

/// - `latest`: 保存済みの版のうち最新のもの。非表示の版も含める。
///   最新版が削除されていても、古い版を配信に戻さないため
/// - `deletion`: このイベントを対象にした、保存済みの kind 5 の id
pub fn decide(event: &Event, latest: Option<&Version>, deletion: Option<String>) -> Decision {
    let newer = latest.filter(|latest| latest.wins_over(event));
    let (status, changed_by) = match (deletion, newer) {
        (Some(id), _) => (DELETED, Some(id)),
        (None, Some(newer)) => (REPLACED, Some(newer.id.clone())),
        (None, None) => (ACTIVE, None),
    };
    Decision {
        status,
        changed_by,
        replaces_latest: latest.is_some() && newer.is_none(),
    }
}

/// 削除の対象になりうるか。kind 5 を消す kind 5 は無視する
pub fn can_be_deleted(event: &Event) -> bool {
    event.kind != KIND_DELETION
}

/// kind 5 の `a` タグの値を (kind, d タグ) に分ける。オーナー以外のものと、正規の書き方でないものは無視する
/// （後から届いた対象は文字列の一致で探すので、書き方の違いを許すと、届く順で結果が変わってしまう）
pub fn parse_address<'a>(address: &'a str, owner: &str) -> Option<(u16, &'a str)> {
    let mut parts = address.splitn(3, ':');
    let (kind, pubkey, d) = (parts.next()?, parts.next()?, parts.next()?);
    let number: u16 = kind.parse().ok()?;
    (pubkey == owner && number.to_string() == kind).then_some((number, d))
}

/// この kind 5 が、イベントを削除の対象にしているか。tags 表に入れていない kind 5 の照合に使う
pub fn deletes(deletion: &Event, event: &Event) -> bool {
    deletion.kind == KIND_DELETION
        && can_be_deleted(event)
        && (deletion.tag_values("e").any(|id| id == event.id)
            || event.created_at <= deletion.created_at
                && event
                    .address()
                    .is_some_and(|address| deletion.tag_values("a").any(|a| a == address)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::tests::sign;
    use nostr::prelude::Keys;

    fn version(event: &Event) -> Version {
        Version {
            id: event.id.clone(),
            created_at: event.created_at,
        }
    }

    #[test]
    fn newest_version_wins_and_ties_go_to_the_smaller_id() {
        let keys = Keys::generate();
        let old = sign(&keys, 0, 100, &[]);
        let new = sign(&keys, 0, 101, &[]);
        assert!(decide(&new, Some(&version(&old)), None).replaces_latest);
        let late = decide(&old, Some(&version(&new)), None);
        assert_eq!(late.status, REPLACED);
        assert_eq!(late.changed_by, Some(new.id.clone()));
        assert!(!late.replaces_latest);

        let mut tie = [sign(&keys, 0, 100, &[&["x", "1"]]), old];
        tie.sort_by(|a, b| a.id.cmp(&b.id));
        let [small, large] = tie;
        assert_eq!(decide(&small, Some(&version(&large)), None).status, ACTIVE);
        assert_eq!(
            decide(&large, Some(&version(&small)), None).status,
            REPLACED
        );
    }

    #[test]
    fn deleted_latest_still_replaces_older_versions() {
        let keys = Keys::generate();
        let old = sign(&keys, 0, 100, &[]);
        let new = sign(&keys, 0, 101, &[]);
        let decision = decide(&new, Some(&version(&old)), Some("deletion".into()));
        assert_eq!(decision.status, DELETED);
        assert!(decision.replaces_latest);
    }

    #[test]
    fn deletion_targets() {
        let keys = Keys::generate();
        let owner = keys.public_key().to_hex();
        let note = sign(&keys, 1, 100, &[]);
        let article = sign(&keys, 30_023, 100, &[&["d", "a:b"]]);
        let address = article.address().unwrap();
        assert_eq!(parse_address(&address, &owner), Some((30_023, "a:b")));
        assert_eq!(parse_address(&format!("0{address}"), &owner), None);
        assert_eq!(parse_address(&address, "someone"), None);

        let by_id = sign(&keys, 5, 1, &[&["e", &note.id]]);
        assert!(deletes(&by_id, &note));
        assert!(!deletes(&by_id, &article));
        let by_address = |at| sign(&keys, 5, at, &[&["a", &address]]);
        assert!(deletes(&by_address(100), &article));
        assert!(!deletes(&by_address(99), &article));
        assert!(!deletes(&sign(&keys, 5, 9, &[&["e", &by_id.id]]), &by_id));
        assert!(!deletes(&sign(&keys, 1, 9, &[&["e", &note.id]]), &note));
    }
}
