use crate::{AccountRepository, PersistenceError};
use object_storage_domain::Account;
use rusqlite::{OptionalExtension, params};

impl AccountRepository {
    /// 仅保存已确认的访问方式和主机。数据库中不保存生成结果。
    pub fn share_preference(
        &self,
        account: &Account,
        bucket: &str,
        write: Option<&str>,
    ) -> Result<Option<String>, PersistenceError> {
        let error = |source| PersistenceError::Query {
            op: "读写分享偏好",
            source,
        };
        let current = self
            .get(&account.id)?
            .ok_or_else(|| PersistenceError::Corrupt("分享账号不存在".into()))?;
        if current.provider != account.provider
            || current.access_key != account.access_key
            || current.created_at_millis != account.created_at_millis
        {
            return Err(PersistenceError::Corrupt(
                "账号身份已变化，需重新选择分享域名".into(),
            ));
        }
        self.conn.execute_batch("CREATE TABLE IF NOT EXISTS share_preferences(
            account_id TEXT NOT NULL, bucket TEXT NOT NULL, mode TEXT NOT NULL,
            PRIMARY KEY(account_id,bucket));
            CREATE TRIGGER IF NOT EXISTS clear_share_delete AFTER DELETE ON accounts BEGIN
            DELETE FROM share_preferences WHERE account_id=OLD.id; END;
            CREATE TRIGGER IF NOT EXISTS clear_share_update AFTER UPDATE ON accounts
            WHEN OLD.provider<>NEW.provider OR OLD.access_key<>NEW.access_key OR OLD.created_at_millis<>NEW.created_at_millis
            BEGIN DELETE FROM share_preferences WHERE account_id=OLD.id; END;").map_err(error)?;
        if let Some(mode) = write {
            self.conn
                .execute(
                    "INSERT INTO share_preferences(account_id,bucket,mode) VALUES (?1,?2,?3)
                ON CONFLICT(account_id,bucket) DO UPDATE SET mode=excluded.mode",
                    params![account.id, bucket, mode],
                )
                .map_err(error)?;
        }
        self.conn
            .query_row(
                "SELECT mode FROM share_preferences WHERE account_id=?1 AND bucket=?2",
                params![account.id, bucket],
                |row| row.get(0),
            )
            .optional()
            .map_err(error)
    }
    pub fn clear_share_preferences(&self, id: &str) -> Result<(), PersistenceError> {
        let present:bool=self.conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='share_preferences')",[],|row|row.get(0)).map_err(|source|PersistenceError::Query{op:"检查分享偏好",source})?;
        if present {
            self.conn
                .execute("DELETE FROM share_preferences WHERE account_id=?1", [id])
                .map_err(|source| PersistenceError::Query {
                    op: "清除分享偏好",
                    source,
                })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_storage_domain::ProviderKind;
    #[test]
    fn preference_is_bound_to_identity_and_bucket() {
        let db = AccountRepository::open_in_memory().unwrap();
        let mut a = Account {
            id: "one".into(),
            name: "a".into(),
            provider: ProviderKind::Qiniu,
            access_key: "old".into(),
            created_at_millis: 1,
        };
        db.insert(&a).unwrap();
        let read = |a: &Account| db.share_preference(a, "bucket", None).unwrap();
        db.share_preference(&a, "bucket", Some("chosen")).unwrap();
        assert_eq!(db.share_preference(&a, "other", None).unwrap(), None);
        db.rename(&a.id, "renamed").unwrap();
        assert_eq!(read(&a).as_deref(), Some("chosen"));
        let old = a.clone();
        a.access_key = "new".into();
        db.update(&a).unwrap();
        assert!(db.share_preference(&old, "bucket", Some("stale")).is_err());
        assert_eq!(read(&a), None);
        db.share_preference(&a, "bucket", Some("new")).unwrap();
        db.delete(&a.id).unwrap();
        db.insert(&a).unwrap();
        assert_eq!(read(&a), None);
    }
}
