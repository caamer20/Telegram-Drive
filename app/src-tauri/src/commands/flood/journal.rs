//! Profile-local deadlines survive job cleanup and manual retries. Only
//! the expiry and routing key are saved, never a source, client, or secret.
use super::{now_millis, Deadlines, Scope};
use crate::workspace::AccountGuard;
use sqlite::{Connection, State};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS transfer_waits (
    owner INTEGER NOT NULL,
    scope TEXT NOT NULL,
    until_ms INTEGER NOT NULL,
    PRIMARY KEY(owner, scope)
);";

fn db_error(_: sqlite::Error) -> String {
    "PERSISTENCE_ERROR: Could not access Telegram wait history".into()
}

impl Scope {
    fn key(self) -> String {
        match self {
            Scope::Account => "account".into(),
            Scope::Upload => "upload".into(),
            Scope::Download => "download".into(),
            Scope::Send(None) => "saved".into(),
            Scope::Send(Some(peer)) => format!("send:{peer}"),
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "account" => Some(Scope::Account),
            "upload" => Some(Scope::Upload),
            "download" => Some(Scope::Download),
            "saved" => Some(Scope::Send(None)),
            _ => Some(Scope::Send(Some(key.strip_prefix("send:")?.parse().ok()?))),
        }
    }
}

fn save(db: &Connection, owner: i64, scope: Scope, until: i64) -> Result<(), String> {
    let mut statement = db
        .prepare(
            "INSERT INTO transfer_waits(owner,scope,until_ms) VALUES(?,?,?)
         ON CONFLICT(owner,scope) DO UPDATE SET until_ms=excluded.until_ms
         WHERE excluded.until_ms > transfer_waits.until_ms",
        )
        .map_err(db_error)?;
    statement.bind((1, owner)).map_err(db_error)?;
    statement
        .bind((2, scope.key().as_str()))
        .map_err(db_error)?;
    statement.bind((3, until)).map_err(db_error)?;
    statement.next().map_err(db_error)?;
    Ok(())
}

#[cfg(desktop)]
pub(crate) fn prepare(
    db: &Connection,
    jobs: &[crate::transfer_engine::TransferJob],
) -> Result<(), String> {
    use crate::transfer_engine::TransferErrorCategory;
    db.execute(SCHEMA).map_err(db_error)?;
    let mut cleanup = db
        .prepare("DELETE FROM transfer_waits WHERE until_ms<=?")
        .map_err(db_error)?;
    let now = now_millis();
    cleanup.bind((1, now)).map_err(db_error)?;
    cleanup.next().map_err(db_error)?;
    drop(cleanup);
    // Pre-upgrade jobs carried the owner's only timer. Migrate *before*
    // removing orphaned sync records. Never widen a new scoped wait.
    for job in jobs {
        if job.error_category != Some(TransferErrorCategory::RateLimit) {
            continue;
        }
        let Some(until) = job.retry_at.filter(|at| *at > now) else {
            continue;
        };
        let Some(owner) = job.owner_id.as_deref().and_then(|o| o.parse().ok()) else {
            continue;
        };
        // Current rows are projections of the independent journal. For
        // example, a multipart upload may be held by a receipt download.
        // Reinterpreting that media wait as an upload would widen it.
        if !matches!(
            job.error.as_deref(),
            Some("FLOOD_WAIT" | "SLOWMODE_WAIT" | "FLOOD_PREMIUM_WAIT")
        ) {
            save(db, owner, Scope::Account, until)?;
        }
    }
    Ok(())
}

pub(crate) fn load(db: &Connection, owner: i64) -> Result<Deadlines, String> {
    let mut statement = db
        .prepare("SELECT scope, until_ms FROM transfer_waits WHERE owner=? AND until_ms>?")
        .map_err(db_error)?;
    statement.bind((1, owner)).map_err(db_error)?;
    statement.bind((2, now_millis())).map_err(db_error)?;
    let mut result = Deadlines::default();
    while statement.next().map_err(db_error)? == State::Row {
        let key = statement.read::<String, _>(0).map_err(db_error)?;
        let scope =
            Scope::from_key(&key).ok_or("PERSISTENCE_ERROR: Invalid Telegram wait scope")?;
        result.extend(scope, statement.read::<i64, _>(1).map_err(db_error)?);
    }
    Ok(result)
}

pub(super) async fn sync(
    account: &AccountGuard,
    changes: Vec<(Scope, i64)>,
) -> Result<Deadlines, String> {
    let guard = account.clone();
    tokio::task::spawn_blocking(move || {
        guard.validate()?;
        let path = crate::profiles::transfers_db_path_for_owner(&guard.root, guard.owner)?;
        let db = crate::multipart::journal::open(&path)
            .map_err(|_| "PERSISTENCE_ERROR: Could not open Telegram wait history")?;
        db.execute(SCHEMA).map_err(db_error)?;
        guard.validate()?;
        for &(scope, until) in &changes {
            save(&db, guard.owner, scope, until)?;
        }
        let result = load(&db, guard.owner)?;
        let now = now_millis();
        if changes
            .iter()
            .any(|(scope, at)| *at > now && result.0.get(scope).is_none_or(|value| value.at < *at))
        {
            return Err("PERSISTENCE_ERROR: Telegram wait was not saved".into());
        }
        guard.validate()?;
        Ok(result)
    })
    .await
    .map_err(|_| "PERSISTENCE_ERROR: Telegram wait storage task failed".to_owned())?
}
