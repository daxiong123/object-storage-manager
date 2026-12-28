//! 传输队列持久化（⌘Q「暂停并退出」→ 下次启动恢复）
//!
//! 红线：本表**不存 Secret**（无 SK / token 列）；活动任务另存只用于恢复的批次检查点。
//! SK 仍走 Keychain，恢复后由 AppServices::build_provider 现取。

use rusqlite::{Connection, OptionalExtension, params};

use crate::accounts::{AccountRepository, PersistenceError};

/// 老行的 checkpoint 为 NULL。读到这种行必须走旧队列恢复规则。
pub(crate) fn migrate_transfer_metadata(conn: &Connection) -> Result<(), PersistenceError> {
    let mut stmt = conn
        .prepare("PRAGMA table_info(transfers)")
        .map_err(sql("检查传输队列列名"))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
        .map_err(sql("读取传输队列列名"))?;
    drop(stmt);
    for column in ["region", "checkpoint"] {
        if !columns.iter().any(|c| c.eq_ignore_ascii_case(column)) {
            conn.execute(
                &format!("ALTER TABLE transfers ADD COLUMN {column} TEXT"),
                [],
            )
            .map_err(sql("扩展传输队列元数据"))?;
        }
    }
    // 账号迁移会重建表，所以清理触发器必须在所有账号/队列迁移之后创建。
    conn.execute_batch(
        "
        CREATE TABLE IF NOT EXISTS transfer_history (
            batch_id TEXT PRIMARY KEY,
            account_id TEXT NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('download','upload')),
            completed INTEGER NOT NULL CHECK (completed>=0),
            failed INTEGER NOT NULL CHECK (failed>=0),
            skipped INTEGER NOT NULL CHECK (skipped>=0),
            cancelled INTEGER NOT NULL CHECK (cancelled>=0),
            finished_at_millis INTEGER NOT NULL CHECK (finished_at_millis>=0)
        );
        -- 只在当前连接中记录重试修正，兼容父批和子批的后台写入乱序。
        CREATE TEMP TABLE IF NOT EXISTS retry_fixes (
            account_id TEXT NOT NULL, source_id TEXT NOT NULL, child_id TEXT NOT NULL,
            successes INTEGER NOT NULL, finished_at_millis INTEGER NOT NULL,
            PRIMARY KEY(account_id,source_id,child_id)
        );
        CREATE TEMP TRIGGER IF NOT EXISTS forget_retry_fixes AFTER DELETE ON main.accounts BEGIN
            DELETE FROM retry_fixes WHERE account_id=OLD.id;
        END;
        CREATE TRIGGER IF NOT EXISTS delete_account_transfers AFTER DELETE ON accounts BEGIN
            DELETE FROM transfers WHERE account_id=OLD.id;
            DELETE FROM transfer_history WHERE account_id=OLD.id;
        END;
    ",
    )
    .map_err(sql("创建传输摘要及删除账号清理规则"))?;
    Ok(())
}

fn sql(op: &'static str) -> impl FnOnce(rusqlite::Error) -> PersistenceError {
    move |source| PersistenceError::Query { op, source }
}

/// 已有库的 transfers 表 CHECK 可能只有 `download`。SQLite 不能 ALTER CHECK，
/// 检测到旧 schema 就整表重建（数据原样搬迁）。
pub(crate) fn migrate_transfers_allow_upload(conn: &Connection) -> Result<(), PersistenceError> {
    let sql: Option<String> = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type='table' AND name='transfers'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|source| PersistenceError::Query {
            op: "检查 transfers schema",
            source,
        })?;
    let Some(sql) = sql else {
        return Ok(());
    };
    if sql.contains("'upload'") {
        return Ok(());
    }
    conn.execute_batch(
        "
        BEGIN IMMEDIATE;
        ALTER TABLE transfers RENAME TO transfers_mig_old;
        CREATE TABLE transfers (
            id                  INTEGER PRIMARY KEY AUTOINCREMENT,
            kind                TEXT NOT NULL CHECK (kind IN ('download', 'upload')),
            account_id          TEXT NOT NULL,
            bucket              TEXT NOT NULL,
            object_key          TEXT NOT NULL,
            dest                TEXT NOT NULL,
            display_name        TEXT NOT NULL,
            state               TEXT NOT NULL CHECK (state IN ('queued', 'paused')),
            enqueued_at_millis  INTEGER NOT NULL
        );
        INSERT INTO transfers (kind, account_id, bucket, object_key, dest, display_name, state, enqueued_at_millis)
            SELECT kind, account_id, bucket, object_key, dest, display_name, state, enqueued_at_millis
            FROM transfers_mig_old;
        DROP TABLE transfers_mig_old;
        COMMIT;
        ",
    )
    .map_err(|source| PersistenceError::Query {
        op: "升级 transfers 表允许 upload",
        source,
    })?;
    Ok(())
}

/// 可持久化的一条传输任务（与 transfer crate 解耦：本 crate 不依赖引擎）。
///
/// `state` 只允许 `queued` / `paused`：
/// - 退出时 Running/Waiting/Queued 一律落成 `queued`（下次启动自动继续）
/// - 用户手动暂停落成 `paused`（下次启动保持暂停）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedTransfer {
    pub kind: String,
    pub account_id: String,
    pub bucket: String,
    pub object_key: String,
    pub dest: String,
    pub display_name: String,
    pub state: String,
    /// 腾讯云 COS 的 bucket 地域（其余服务商为 None）。恢复队列时回填进
    /// AppServices 的地域会话缓存：重启后第一个传输任务不必再解析一遍地域，
    /// 也就不会因为账号缺少 `cos:GetService` 权限而失败。
    pub region: Option<String>,
    pub enqueued_at_millis: i64,
    /// 仅活动任务存在，由 app 验证引擎白名单 JSON 后才允许清空队列。
    pub checkpoint: Option<String>,
}

const SQL_COLUMNS: &str = "SELECT kind, account_id, bucket, object_key, dest, display_name, state, region, enqueued_at_millis, checkpoint FROM transfers ORDER BY id";

#[cfg(test)]
const TRANSFER_COLUMNS: [&str; 11] = [
    "id",
    "kind",
    "account_id",
    "bucket",
    "object_key",
    "dest",
    "display_name",
    "state",
    "region",
    "enqueued_at_millis",
    "checkpoint",
];

fn row_to_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<PersistedTransfer> {
    Ok(PersistedTransfer {
        kind: row.get(0)?,
        account_id: row.get(1)?,
        bucket: row.get(2)?,
        object_key: row.get(3)?,
        dest: row.get(4)?,
        display_name: row.get(5)?,
        state: row.get(6)?,
        region: row.get(7)?,
        enqueued_at_millis: row.get(8)?,
        checkpoint: row.get(9)?,
    })
}

fn list_on(conn: &Connection) -> Result<Vec<PersistedTransfer>, PersistenceError> {
    let mut stmt = conn
        .prepare(SQL_COLUMNS)
        .map_err(|source| PersistenceError::Query {
            op: "列举传输队列",
            source,
        })?;
    let rows = stmt
        .query_map([], row_to_item)
        .map_err(|source| PersistenceError::Query {
            op: "列举传输队列",
            source,
        })?;
    let mut out = Vec::new();
    for row in rows {
        let item = row.map_err(|source| PersistenceError::Query {
            op: "列举传输队列",
            source,
        })?;
        if item.kind != "download" && item.kind != "upload" {
            return Err(PersistenceError::Corrupt(format!(
                "transfers.kind 非法：{}",
                item.kind
            )));
        }
        if item.state != "queued" && item.state != "paused" {
            return Err(PersistenceError::Corrupt(format!(
                "transfers.state 非法：{}",
                item.state
            )));
        }
        out.push(item);
    }
    Ok(out)
}

impl AccountRepository {
    /// 用新快照整表替换（事务：先清空再插入）。空切片 = 清空。
    pub fn replace_transfers(&self, items: &[PersistedTransfer]) -> Result<(), PersistenceError> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|source| PersistenceError::Query {
                op: "开启传输队列事务",
                source,
            })?;
        tx.execute("DELETE FROM transfers", [])
            .map_err(|source| PersistenceError::Query {
                op: "清空传输队列",
                source,
            })?;
        for item in items {
            tx.execute(
                "INSERT INTO transfers (kind, account_id, bucket, object_key, dest, display_name, state, region, enqueued_at_millis, checkpoint)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    item.kind,
                    item.account_id,
                    item.bucket,
                    item.object_key,
                    item.dest,
                    item.display_name,
                    item.state,
                    item.region,
                    item.enqueued_at_millis,
                    item.checkpoint
                ],
            )
            .map_err(|source| PersistenceError::Query {
                op: "插入传输任务",
                source,
            })?;
        }
        tx.commit().map_err(|source| PersistenceError::Query {
            op: "提交传输队列事务",
            source,
        })?;
        Ok(())
    }

    /// 读取当前持久化队列（不删除）。
    pub fn list_transfers(&self) -> Result<Vec<PersistedTransfer>, PersistenceError> {
        list_on(&self.conn)
    }

    /// 原子取出并清空：启动恢复用，避免恢复成功后下次再入队一份。
    pub fn take_transfers(&self) -> Result<Vec<PersistedTransfer>, PersistenceError> {
        self.take_validated_transfers(Ok)
    }

    pub fn take_validated_transfers<T>(
        &self,
        prepare: impl FnOnce(Vec<PersistedTransfer>) -> Result<T, PersistenceError>,
    ) -> Result<T, PersistenceError> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|source| PersistenceError::Query {
                op: "开启传输队列事务",
                source,
            })?;
        let items = prepare(list_on(&tx)?)?;
        tx.execute("DELETE FROM transfers", [])
            .map_err(|source| PersistenceError::Query {
                op: "清空传输队列",
                source,
            })?;
        tx.commit().map_err(|source| PersistenceError::Query {
            op: "提交传输队列事务",
            source,
        })?;
        Ok(items)
    }

    /// 丢弃已保存队列（「立即退出」：不要下次复活）。
    pub fn clear_transfers(&self) -> Result<(), PersistenceError> {
        self.conn
            .execute("DELETE FROM transfers", [])
            .map_err(|source| PersistenceError::Query {
                op: "清空传输队列",
                source,
            })?;
        Ok(())
    }
}

/// 已完成批次严格使用单独的列白名单，不复用可含文件路径的活动任务检查点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistedSummary {
    pub batch_id: String,
    pub account_id: String,
    pub kind: String,
    pub completed: u32,
    pub failed: u32,
    pub skipped: u32,
    pub cancelled: u32,
    pub finished_at_millis: i64,
}

fn delete_successes(conn: &Connection, cutoff: i64) -> Result<(), PersistenceError> {
    conn.execute(
        "DELETE FROM transfer_history AS h
         WHERE failed=0 AND skipped=0 AND cancelled=0 AND finished_at_millis<=?1
         AND NOT EXISTS(SELECT 1 FROM retry_fixes AS r WHERE r.account_id=h.account_id
                         AND r.source_id=h.batch_id AND r.finished_at_millis>?1)",
        [cutoff],
    )
    .map_err(sql("清除已成功传输摘要"))?;
    Ok(())
}

fn prune_history(conn: &Connection, now: i64) -> Result<(), PersistenceError> {
    conn.execute(
        "DELETE FROM transfer_history WHERE finished_at_millis<=?1 OR rowid NOT IN (
        SELECT rowid FROM transfer_history ORDER BY finished_at_millis DESC,rowid DESC LIMIT 20
    )",
        [now.saturating_sub(86_400_000)],
    )
    .map_err(sql("清理旧传输摘要"))?;
    Ok(())
}

impl AccountRepository {
    /// 仅新增且保留的原批摘要返回 true。重试修正、重复结算、已清除项和
    /// 删除账号后的迟到写入都不会创建新的摘要行。
    pub fn save_transfer_summary(
        &self,
        entry: &PersistedSummary,
        retry_sources: &[String],
        retry_successes: u32,
        now: i64,
    ) -> Result<bool, PersistenceError> {
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(sql("开启传输摘要事务"))?;
        tx.execute(
            "DELETE FROM retry_fixes WHERE finished_at_millis<=?1",
            [now.saturating_sub(86_400_000)],
        )
        .map_err(sql("清理已过期的重试更正"))?;

        // 面板按原提交展示，补传只改变该批的结果，不占用第二条历史记录。
        // TEMP 表只保存本进程内的修正量，用于去重和处理父子批异步写入的先后顺序。
        let inserted = if retry_sources.is_empty() {
            let earlier: u32 = tx
                .query_row(
                    "SELECT COALESCE(SUM(successes), 0) FROM retry_fixes
                     WHERE source_id=?1 AND account_id=?2",
                    params![entry.batch_id, entry.account_id],
                    |row| row.get(0),
                )
                .map_err(sql("读取已结算的重试结果"))?;
            tx.execute(
                "INSERT INTO transfer_history
                 (batch_id,account_id,kind,completed,failed,skipped,cancelled,finished_at_millis)
                 SELECT ?1,?2,?3,?4+?9,?5-?9,?6,?7,?8
                 WHERE EXISTS(SELECT 1 FROM accounts WHERE id=?2)
                 ON CONFLICT(batch_id) DO NOTHING",
                params![
                    entry.batch_id,
                    entry.account_id,
                    entry.kind,
                    entry.completed,
                    entry.failed,
                    entry.skipped,
                    entry.cancelled,
                    entry.finished_at_millis,
                    earlier,
                ],
            )
            .map_err(sql("保存传输摘要"))?
        } else {
            if retry_successes > 0 {
                for source in retry_sources {
                    let recorded = tx
                        .execute(
                            "INSERT INTO retry_fixes
                         SELECT ?1,?2,?3,?4,?5 WHERE EXISTS(SELECT 1 FROM accounts WHERE id=?1)
                         ON CONFLICT(account_id,source_id,child_id) DO NOTHING",
                            params![
                                entry.account_id,
                                source,
                                entry.batch_id,
                                retry_successes,
                                entry.finished_at_millis
                            ],
                        )
                        .map_err(sql("登记重试成功项"))?;
                    if recorded > 0 {
                        tx.execute(
                            "UPDATE transfer_history SET completed=completed+?3, failed=failed-?3
                             WHERE batch_id=?1 AND account_id=?2",
                            params![source, entry.account_id, retry_successes],
                        )
                        .map_err(sql("修正重试成功项"))?;
                    }
                }
            }
            0
        };
        // 用户清除后才到达的旧成功项不能复活；清除之后完成的补传仍然可见。
        delete_successes(&tx, self.cleared_through.get())?;
        prune_history(&tx, now)?;
        let saved = inserted > 0
            && tx
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM transfer_history WHERE batch_id=?1)",
                    [&entry.batch_id],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(sql("检查摘要保存结果"))?;
        tx.commit().map_err(sql("提交传输摘要"))?;
        Ok(saved)
    }

    pub fn transfer_history(&self, now: i64) -> Result<Vec<PersistedSummary>, PersistenceError> {
        prune_history(&self.conn, now)?;
        let mut stmt = self.conn.prepare(
            "SELECT batch_id,account_id,kind,completed,failed,skipped,cancelled,finished_at_millis
             FROM transfer_history ORDER BY finished_at_millis DESC,rowid DESC LIMIT 20",
        ).map_err(sql("列举传输摘要"))?;
        stmt.query_map([], |row| {
            Ok(PersistedSummary {
                batch_id: row.get(0)?,
                account_id: row.get(1)?,
                kind: row.get(2)?,
                completed: row.get(3)?,
                failed: row.get(4)?,
                skipped: row.get(5)?,
                cancelled: row.get(6)?,
                finished_at_millis: row.get(7)?,
            })
        })
        .and_then(|rows| rows.collect())
        .map_err(sql("读取传输摘要"))
    }

    pub fn clear_transfer_batches(&self, batch_ids: &[String]) -> Result<(), PersistenceError> {
        if batch_ids.is_empty() {
            return Ok(());
        }
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(sql("开启清除指定传输摘要事务"))?;
        for batch_id in batch_ids {
            tx.execute(
                "DELETE FROM retry_fixes WHERE source_id=?1 OR child_id=?1",
                [batch_id],
            )
            .map_err(sql("清除指定摘要的重试更正"))?;
            tx.execute("DELETE FROM transfer_history WHERE batch_id=?1", [batch_id])
                .map_err(sql("清除指定传输摘要"))?;
        }
        tx.commit().map_err(sql("提交清除指定传输摘要事务"))?;
        Ok(())
    }

    pub fn clear_completed_history(&self, cutoff: i64) -> Result<(), PersistenceError> {
        delete_successes(&self.conn, cutoff)?;
        self.cleared_through
            .set(self.cleared_through.get().max(cutoff));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(name: &str, state: &str) -> PersistedTransfer {
        PersistedTransfer {
            kind: "download".into(),
            account_id: "acc-1".into(),
            bucket: "bkt".into(),
            object_key: format!("dir/{name}"),
            dest: format!("/tmp/{name}"),
            display_name: name.into(),
            state: state.into(),
            region: None,
            enqueued_at_millis: 1_700_000_000_000,
            checkpoint: None,
        }
    }

    /// region 列回环：腾讯云任务的地域必须原样落盘、原样读回
    #[test]
    fn region_round_trips() {
        let repo = AccountRepository::open_in_memory().unwrap();
        let mut a = sample("a.bin", "queued");
        a.region = Some("ap-beijing".into());
        repo.replace_transfers(&[a.clone()]).unwrap();
        assert_eq!(repo.list_transfers().unwrap()[0].region, a.region);
        assert_eq!(repo.take_transfers().unwrap()[0].region, a.region);
    }

    /// 0.4.0 之前的库（transfers 无 region 列）必须能原地升级，且老行保留
    #[test]
    fn transfers_without_region_column_are_migrated() {
        const OLD_SCHEMA: &str = "
            CREATE TABLE transfers (
                id                  INTEGER PRIMARY KEY AUTOINCREMENT,
                kind                TEXT NOT NULL CHECK (kind IN ('download', 'upload')),
                account_id          TEXT NOT NULL,
                bucket              TEXT NOT NULL,
                object_key          TEXT NOT NULL,
                dest                TEXT NOT NULL,
                display_name        TEXT NOT NULL,
                state               TEXT NOT NULL CHECK (state IN ('queued', 'paused')),
                enqueued_at_millis  INTEGER NOT NULL
            );
        ";
        let dir = std::env::temp_dir().join(format!(
            "cloudstorage-transfers-mig-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.sqlite");

        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(OLD_SCHEMA).unwrap();
            conn.execute(
                "INSERT INTO transfers (kind, account_id, bucket, object_key, dest, display_name, state, enqueued_at_millis)
                 VALUES ('download', 'acc', 'bkt', 'k', '/tmp/k', 'k', 'queued', 1)",
                [],
            )
            .unwrap();
            // 前提校验：旧库此刻确实没有 region 列
            let has_region: bool = conn
                .prepare("PRAGMA table_info(transfers)")
                .unwrap()
                .query_map([], |row| row.get::<_, String>(1))
                .unwrap()
                .filter_map(|r| r.ok())
                .any(|name| name == "region");
            assert!(!has_region, "前提不成立：旧 schema 已含 region 列");
        }

        let repo = AccountRepository::open(&path).unwrap();
        let taken = repo.take_transfers().unwrap();
        assert_eq!(taken.len(), 1, "迁移不能丢任务");
        assert_eq!(taken[0].region, None, "旧行的 region 应为空");
        assert_eq!(taken[0].checkpoint, None, "旧队列不应伪造批次元数据");

        // 升级后 region 可写
        let mut item = sample("new.bin", "queued");
        item.region = Some("ap-shanghai".into());
        item.checkpoint = Some("metadata".into());
        repo.replace_transfers(&[item.clone()]).unwrap();
        assert_eq!(repo.list_transfers().unwrap(), vec![item]);

        // 再打开一次：幂等
        drop(repo);
        let repo = AccountRepository::open(&path).unwrap();
        assert_eq!(repo.list_transfers().unwrap().len(), 1);

        drop(repo);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn replace_list_take_round_trip() {
        let repo = AccountRepository::open_in_memory().unwrap();
        let a = sample("a.bin", "queued");
        let b = sample("b.bin", "paused");
        repo.replace_transfers(&[a.clone(), b.clone()]).unwrap();
        assert_eq!(repo.list_transfers().unwrap(), vec![a.clone(), b.clone()]);

        let taken = repo.take_transfers().unwrap();
        assert_eq!(taken, vec![a, b]);
        assert!(repo.list_transfers().unwrap().is_empty());
    }

    #[test]
    fn replace_empty_clears() {
        let repo = AccountRepository::open_in_memory().unwrap();
        repo.replace_transfers(&[sample("x.bin", "queued")])
            .unwrap();
        repo.replace_transfers(&[]).unwrap();
        assert!(repo.list_transfers().unwrap().is_empty());
    }

    #[test]
    fn clear_is_idempotent() {
        let repo = AccountRepository::open_in_memory().unwrap();
        repo.clear_transfers().unwrap();
        repo.replace_transfers(&[sample("x.bin", "queued")])
            .unwrap();
        repo.clear_transfers().unwrap();
        repo.clear_transfers().unwrap();
        assert!(repo.list_transfers().unwrap().is_empty());
    }

    #[test]
    fn unknown_kind_rejected_by_check() {
        let repo = AccountRepository::open_in_memory().unwrap();
        let mut bad = sample("x.bin", "queued");
        bad.kind = "sync".into();
        assert!(
            repo.replace_transfers(&[bad]).is_err(),
            "CHECK 约束必须拒绝未知 kind"
        );
    }

    #[test]
    fn unknown_state_rejected_by_check() {
        let repo = AccountRepository::open_in_memory().unwrap();
        let bad = sample("x.bin", "running");
        assert!(
            repo.replace_transfers(&[bad]).is_err(),
            "CHECK 约束必须拒绝未知 state"
        );
    }

    #[test]
    fn transfers_schema_has_no_secret_column() {
        let repo = AccountRepository::open_in_memory().unwrap();
        let mut stmt = repo.conn.prepare("PRAGMA table_info(transfers)").unwrap();
        let names: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(names, TRANSFER_COLUMNS);
        for name in &names {
            let lower = name.to_ascii_lowercase();
            assert!(
                !lower.contains("secret") && !lower.contains("password") && lower != "sk",
                "transfers 表出现疑似 Secret 列：{name}"
            );
        }
    }

    fn history_repo() -> AccountRepository {
        let repo = AccountRepository::open_in_memory().unwrap();
        repo.insert(&object_storage_domain::Account {
            id: "acc-1".into(),
            name: "测试".into(),
            provider: object_storage_domain::ProviderKind::Qiniu,
            access_key: "fake".into(),
            created_at_millis: 1,
        })
        .unwrap();
        repo
    }
    fn summary(batch: &str, time: i64) -> PersistedSummary {
        PersistedSummary {
            batch_id: batch.into(),
            account_id: "acc-1".into(),
            kind: "upload".into(),
            completed: 1,
            failed: 0,
            skipped: 0,
            cancelled: 0,
            finished_at_millis: time,
        }
    }

    #[test]
    fn history_is_anonymous_bounded_and_expires_in_twenty_four_hours() {
        let repo = history_repo();
        let mut stmt = repo
            .conn
            .prepare("PRAGMA table_info(transfer_history)")
            .unwrap();
        let names = stmt
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            names,
            [
                "batch_id",
                "account_id",
                "kind",
                "completed",
                "failed",
                "skipped",
                "cancelled",
                "finished_at_millis"
            ]
        );
        for id in 0..25 {
            assert!(
                repo.save_transfer_summary(&summary(&id.to_string(), id), &[], 0, 25)
                    .unwrap()
            );
        }
        let list = repo.transfer_history(26).unwrap();
        assert_eq!(list.len(), 20);
        assert_eq!(list.first().unwrap().batch_id, "24");
        assert_eq!(list.last().unwrap().batch_id, "5");
        assert_eq!(repo.transfer_history(86_400_023).unwrap().len(), 1);
        assert!(repo.transfer_history(86_400_024).unwrap().is_empty());
    }

    #[test]
    fn late_writes_respect_clear_and_account_deletion() {
        let repo = history_repo();
        let mut failed = summary("needs-review", 10);
        failed.failed = 1;
        repo.save_transfer_summary(&failed, &[], 0, 10).unwrap();
        repo.clear_completed_history(11).unwrap();
        assert!(
            !repo
                .save_transfer_summary(&summary("late", 10), &[], 0, 12)
                .unwrap()
        );
        assert!(
            repo.save_transfer_summary(&summary("new", 12), &[], 0, 12)
                .unwrap()
        );
        assert_eq!(repo.transfer_history(12).unwrap().len(), 2);
        repo.replace_transfers(&[sample("pending", "paused")])
            .unwrap();
        repo.delete("acc-1").unwrap();
        assert!(
            !repo
                .save_transfer_summary(&summary("deleted", 13), &[], 0, 14)
                .unwrap()
        );
        assert!(repo.transfer_history(14).unwrap().is_empty());
        assert!(repo.list_transfers().unwrap().is_empty());
    }

    #[test]
    fn retry_history_is_idempotent_in_both_write_orders() {
        for reverse in [false, true] {
            let repo = history_repo();
            let mut parent = summary("parent", 10);
            parent.failed = 3;
            let mut child = summary("child", 20);
            child.completed = 2;
            let sources = vec![parent.batch_id.clone()];
            if reverse {
                repo.save_transfer_summary(&child, &sources, 2, 21).unwrap();
            }
            assert!(repo.save_transfer_summary(&parent, &[], 0, 22).unwrap());
            if !reverse {
                repo.save_transfer_summary(&child, &sources, 2, 23).unwrap();
            }
            assert!(!repo.save_transfer_summary(&child, &sources, 2, 24).unwrap());
            let result = repo.transfer_history(25).unwrap();
            assert_eq!(result.len(), 1);
            assert_eq!(result[0].completed, 3);
            assert_eq!(result[0].failed, 1);
        }
    }

    #[test]
    fn clear_transfer_batches_removes_only_selected_history_and_related_retry_fixes() {
        let repo = history_repo();
        let mut failed = summary("failed", 10);
        failed.completed = 0;
        failed.failed = 2;
        let mut cancelled = summary("cancelled", 11);
        cancelled.completed = 0;
        cancelled.cancelled = 1;
        let success = summary("success", 12);
        let mut unrelated = summary("unrelated", 13);
        unrelated.failed = 1;
        for entry in [&failed, &cancelled, &success, &unrelated] {
            repo.save_transfer_summary(entry, &[], 0, 20).unwrap();
        }
        for (source, child) in [
            ("failed", "child-of-failed"),
            ("unrelated", "cancelled"),
            ("unrelated", "other-child"),
        ] {
            repo.conn
                .execute(
                    "INSERT INTO retry_fixes
                     (account_id, source_id, child_id, successes, finished_at_millis)
                     VALUES ('acc-1', ?1, ?2, 1, 15)",
                    params![source, child],
                )
                .unwrap();
        }
        repo.replace_transfers(&[sample("pending", "paused")])
            .unwrap();

        repo.clear_transfer_batches(&["failed".into(), "cancelled".into()])
            .unwrap();

        let history = repo.transfer_history(20).unwrap();
        let ids: Vec<&str> = history.iter().map(|h| h.batch_id.as_str()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"success"));
        assert!(ids.contains(&"unrelated"));

        let mut stmt = repo
            .conn
            .prepare("SELECT source_id, child_id FROM retry_fixes ORDER BY source_id, child_id")
            .unwrap();
        let fixes = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        drop(stmt);
        assert_eq!(fixes, vec![("unrelated".into(), "other-child".into())]);
        assert_eq!(repo.list_transfers().unwrap().len(), 1);
        assert!(repo.get("acc-1").unwrap().is_some());

        // 重复清理同一组 ID（含重复项）保持幂等。
        repo.clear_transfer_batches(&["failed".into(), "cancelled".into(), "failed".into()])
            .unwrap();
        assert_eq!(repo.transfer_history(20).unwrap().len(), 2);
    }

    #[test]
    fn clear_transfer_batches_empty_is_a_noop() {
        let repo = history_repo();
        let mut failed = summary("failed", 10);
        failed.completed = 0;
        failed.failed = 1;
        repo.save_transfer_summary(&failed, &[], 0, 20).unwrap();
        repo.conn
            .execute(
                "INSERT INTO retry_fixes
                 (account_id, source_id, child_id, successes, finished_at_millis)
                 VALUES ('acc-1', 'failed', 'child', 1, 15)",
                [],
            )
            .unwrap();

        repo.clear_transfer_batches(&[]).unwrap();

        assert_eq!(repo.transfer_history(20).unwrap().len(), 1);
        let fixes: i64 = repo
            .conn
            .query_row("SELECT COUNT(*) FROM retry_fixes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(fixes, 1);
        assert!(repo.conn.is_autocommit());
    }

    #[test]
    fn clear_transfer_batches_rolls_back_on_error() {
        let repo = history_repo();
        let mut failed = summary("failed", 10);
        failed.completed = 0;
        failed.failed = 1;
        let mut cancelled = summary("cancelled", 11);
        cancelled.completed = 0;
        cancelled.cancelled = 1;
        repo.save_transfer_summary(&failed, &[], 0, 20).unwrap();
        repo.save_transfer_summary(&cancelled, &[], 0, 20).unwrap();
        repo.conn
            .execute(
                "INSERT INTO retry_fixes
                 (account_id, source_id, child_id, successes, finished_at_millis)
                 VALUES ('acc-1', 'failed', 'child', 1, 15)",
                [],
            )
            .unwrap();
        repo.conn
            .execute_batch(
                "CREATE TRIGGER reject_cancelled_delete
                 BEFORE DELETE ON transfer_history
                 WHEN OLD.batch_id='cancelled'
                 BEGIN SELECT RAISE(ABORT, 'forced failure'); END;",
            )
            .unwrap();

        assert!(
            repo.clear_transfer_batches(&["failed".into(), "cancelled".into()])
                .is_err()
        );

        assert_eq!(repo.transfer_history(20).unwrap().len(), 2);
        let fixes: i64 = repo
            .conn
            .query_row("SELECT COUNT(*) FROM retry_fixes", [], |row| row.get(0))
            .unwrap();
        assert_eq!(fixes, 1);
        assert!(repo.conn.is_autocommit());
    }

    #[test]
    fn invalid_checkpoint_rolls_back_entire_queue() {
        let repo = history_repo();
        let mut data = sample("old", "queued");
        data.checkpoint = Some("broken".into());
        repo.replace_transfers(&[data.clone(), sample("old2", "paused")])
            .unwrap();
        assert!(
            repo.take_validated_transfers::<()>(|rows| {
                assert_eq!(rows[0], data);
                Err(PersistenceError::Corrupt("检查点损坏".into()))
            })
            .is_err()
        );
        assert_eq!(repo.take_transfers().unwrap().len(), 2);
    }
}
