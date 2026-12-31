use object_storage_domain::{Account, Bucket, ProviderKind};
use rusqlite::{Connection, params};

use crate::{AccountRepository, PersistenceError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Favorite {
    pub id: i64,
    pub account_id: String,
    pub bucket: Bucket,
    pub prefix: String,
    pub title: String,
    pub active: bool,
}

pub(crate) fn initialize(conn: &Connection) -> Result<(), PersistenceError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS favorites (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id TEXT NOT NULL,
            provider TEXT NOT NULL,
            bucket TEXT NOT NULL,
            region TEXT,
            prefix TEXT NOT NULL,
            title TEXT NOT NULL,
            active INTEGER NOT NULL DEFAULT 1,
            UNIQUE(account_id, provider, bucket, prefix)
        );
        CREATE TRIGGER IF NOT EXISTS delete_account_favorites AFTER DELETE ON accounts
        BEGIN DELETE FROM favorites WHERE account_id = OLD.id; END;",
    )
    .map_err(query("初始化目录收藏"))
}

fn query(op: &'static str) -> impl FnOnce(rusqlite::Error) -> PersistenceError {
    move |source| PersistenceError::Query { op, source }
}

impl AccountRepository {
    pub fn list_favorites(&self) -> Result<Vec<Favorite>, PersistenceError> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, account_id, provider, bucket, region, prefix, title, active
            FROM favorites ORDER BY id",
            )
            .map_err(query("准备读取目录收藏"))?;
        let rows = stmt
            .query_map([], |row| {
                let provider: String = row.get(2)?;
                let kind = ProviderKind::from_str_opt(&provider).ok_or_else(|| {
                    rusqlite::Error::InvalidColumnType(
                        2,
                        "provider".to_string(),
                        rusqlite::types::Type::Text,
                    )
                })?;
                Ok(Favorite {
                    id: row.get(0)?,
                    account_id: row.get(1)?,
                    bucket: Bucket {
                        kind,
                        name: row.get(3)?,
                        region: row.get(4)?,
                    },
                    prefix: row.get(5)?,
                    title: row.get(6)?,
                    active: row.get(7)?,
                })
            })
            .map_err(query("读取目录收藏"))?;
        rows.collect::<Result<_, _>>()
            .map_err(query("读取目录收藏记录"))
    }

    pub fn add_favorite(
        &self,
        account: &Account,
        bucket: &Bucket,
        prefix: &str,
        title: &str,
    ) -> Result<bool, PersistenceError> {
        let title = validate_title(title)?;
        let changed = self
            .conn
            .execute(
                "INSERT INTO favorites (account_id, provider, bucket, region, prefix, title)
                SELECT id, provider, ?4, ?5, ?6, ?7 FROM accounts
                WHERE id = ?1 AND provider = ?2 AND access_key = ?3
             ON CONFLICT(account_id, provider, bucket, prefix) DO UPDATE
                SET active = 1, region = excluded.region WHERE favorites.active = 0",
                params![
                    account.id,
                    bucket.kind.as_str(),
                    account.access_key,
                    bucket.name,
                    bucket.region,
                    prefix,
                    title
                ],
            )
            .map_err(query("添加目录收藏"))?;
        Ok(changed != 0)
    }

    pub fn rename_favorite(&self, id: i64, title: &str) -> Result<(), PersistenceError> {
        if self
            .conn
            .execute(
                "UPDATE favorites SET title = ?2 WHERE id = ?1",
                params![id, validate_title(title)?],
            )
            .map_err(query("修改收藏名称"))?
            == 0
        {
            return Err(PersistenceError::Corrupt("找不到要改名的收藏".into()));
        }
        Ok(())
    }

    pub fn remove_favorite(&self, id: i64) -> Result<(), PersistenceError> {
        self.conn
            .execute("DELETE FROM favorites WHERE id = ?1", params![id])
            .map_err(query("移除目录收藏"))?;
        Ok(())
    }

    pub(crate) fn deactivate_favorites(&self, account_id: &str) -> Result<(), PersistenceError> {
        self.conn
            .execute(
                "UPDATE favorites SET active = 0 WHERE account_id = ?1",
                params![account_id],
            )
            .map_err(query("停用旧凭证的目录收藏"))?;
        Ok(())
    }
}

fn validate_title(title: &str) -> Result<&str, PersistenceError> {
    let title = title.trim();
    if title.is_empty() || title.chars().count() > 50 || title.chars().any(char::is_control) {
        return Err(PersistenceError::Corrupt(
            "收藏名称需要 1–50 个字符，不能包含换行或控制字符".into(),
        ));
    }
    Ok(title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_rename_preserves_favorites_and_credential_change_disables_old_paths() {
        let repo = AccountRepository::open_in_memory().unwrap();
        let account = |id: &str| Account {
            id: id.to_owned(),
            name: "初始名称".into(),
            provider: ProviderKind::Tencent,
            access_key: format!("{id}-key"),
            created_at_millis: 1,
        };
        let mut one = account("one");
        let two = account("two");
        repo.insert(&one).unwrap();
        repo.insert(&two).unwrap();
        let bucket = Bucket {
            name: "media-123".into(),
            kind: ProviderKind::Tencent,
            region: Some("ap-guangzhou".into()),
        };
        assert!(repo.add_favorite(&one, &bucket, "a//b/", "B").unwrap());
        assert!(repo.add_favorite(&two, &bucket, "a//b/", "B").unwrap());
        assert!(!repo.add_favorite(&one, &bucket, "a//b/", "B").unwrap());
        one.name = "改名".into();
        assert!(repo.update(&one).unwrap());
        let favorites = repo.list_favorites().unwrap();
        assert_eq!(favorites[0].prefix, "a//b/");
        assert_eq!(favorites[0].bucket.region, bucket.region);
        assert!(favorites.iter().all(|item| item.active));
        let old = one.clone();
        one.access_key = "new-key".into();
        assert!(repo.update_with_credential_change(&one, true).unwrap());
        let favorites = repo.list_favorites().unwrap();
        assert!(!favorites[0].active);
        assert!(favorites[1].active);
        assert!(!repo.add_favorite(&old, &bucket, "a//b/", "B").unwrap());
        assert!(repo.add_favorite(&one, &bucket, "a//b/", "B").unwrap());
        assert!(repo.list_favorites().unwrap()[0].active);
        assert!(repo.delete(&one.id).unwrap());
        assert_eq!(repo.list_favorites().unwrap()[0].account_id, two.id);
    }
}
