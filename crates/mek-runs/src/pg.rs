//! Postgres [`Store`]. Whoever writes to a run locks its row first, which is also where it learns that
//! another mek has it.

use crate::{
    Answer, Boot, Call, Commit, Error, Held, Inputs, Job, JobId, MAX_ATTEMPTS, MAX_JOBS, NewRun, Opened, Outcome, Run, RunId, Scope, Seen,
    Store, no_such_job, run_outcome, shown,
};
use mek_core::cache::BoxFut;
use mek_db::pg::tokio_postgres::types::ToSql;
use mek_db::pg::tokio_postgres::{Row, Transaction};
use mek_db::pg::{Pool, PooledClient};

pub struct PgStore {
    pool: Pool,
}

const RUN: &str = "r.id, r.epoch, r.repository, r.scope, r.files, r.head, r.round, r.outcome, r.summary";
const JOB: &str = "j.id, j.function, j.arguments, j.machine, j.inputs, j.attempt, j.outcome, j.value, j.summary, j.answer_from";

fn err(e: impl std::fmt::Display) -> Error {
    Error::Store(e.to_string())
}

/// A value that this version of mek doesn't know: a newer one wrote it before a rollback.
fn unknown(what: &str, value: &str) -> Error {
    Error::Store(format!("this mek doesn't know the {what} {value:?}"))
}

fn outcome(row: &Row) -> Result<Option<Outcome>, Error> {
    let Some(text) = row.get::<_, Option<&str>>("outcome") else { return Ok(None) };
    let known = Outcome::ALL.iter().find(|o| o.as_str() == text);
    known.copied().map(Some).ok_or_else(|| unknown("outcome", text))
}

fn run(row: &Row) -> Result<Run, Error> {
    let commit = |id: &str| Commit::new(id).ok_or_else(|| unknown("commit", id));
    let scope: &str = row.get("scope");
    let about = NewRun {
        repository: row.get("repository"),
        scope: Scope::parse(scope).ok_or_else(|| unknown("scope", scope))?,
        files: commit(row.get("files"))?,
        head: row.get::<_, Option<&str>>("head").map(commit).transpose()?,
        round: row.get("round"),
    };
    Ok(Run { id: row.get("id"), about, outcome: outcome(row)?, summary: row.get("summary") })
}

fn job(row: &Row) -> Result<Job, Error> {
    let inputs = row.get::<_, Option<&[u8]>>("inputs").map(|d| d.try_into().map(Inputs).map_err(err)).transpose()?;
    let answer = outcome(row)?.map(|outcome| Answer {
        outcome,
        value: row.get::<_, Option<_>>("value").unwrap_or_default(),
        summary: row.get::<_, Option<_>>("summary").unwrap_or_default(),
    });
    Ok(Job {
        id: row.get("id"),
        function: row.get("function"),
        arguments: row.get("arguments"),
        machine: row.get("machine"),
        inputs,
        attempt: row.get("attempt"),
        answer,
        answer_from: row.get("answer_from"),
    })
}

/// Locks the run until the transaction ends, if `held` still has it and it is open.
async fn lock(tx: &Transaction<'_>, held: Held) -> Result<(), Error> {
    let open = "SELECT FROM mek_run WHERE id = $1 AND epoch = $2 AND ended_at IS NULL FOR UPDATE";
    tx.query_opt(open, &[&held.run, &held.epoch]).await.map_err(err)?.map(|_| ()).ok_or(Error::Lost)
}

/// The newest answer that a job of the run may use: one that needed no machine, or is main's or its own scope's.
async fn earlier(tx: &Transaction<'_>, run: RunId, inputs: &[u8]) -> Result<Option<JobId>, Error> {
    let row = tx
        .query_opt(
            "SELECT j.id FROM mek_run_job j
             JOIN mek_run r ON r.id = j.run_id
             JOIN mek_run mine ON mine.id = $1
             WHERE j.inputs = $2 AND j.outcome = 'passed' AND j.answer_from IS NULL
               AND r.repository = mine.repository
               AND (NOT j.machine OR r.scope = 'main' OR r.scope = mine.scope)
             ORDER BY j.id DESC LIMIT 1",
            &[&run, &inputs],
        )
        .await
        .map_err(err)?;
    Ok(row.map(|row| row.get(0)))
}

impl PgStore {
    pub fn new(pool: Pool) -> Self {
        PgStore { pool }
    }

    async fn client(&self) -> Result<PooledClient, Error> {
        self.pool.get().await.map_err(err)
    }

    async fn open_run(&self, boot: Boot, new: &NewRun) -> Result<Opened, Error> {
        new.check()?;
        let c = self.client().await?;
        let (scope, files, head) = (new.scope.to_string(), new.files.as_str(), new.head.as_ref().map(Commit::as_str));
        let same: [&(dyn ToSql + Sync); 4] = [&new.repository, &scope, &files, &new.round];
        let row = c
            .query_opt(
                "INSERT INTO mek_run (repository, scope, files, round, head, epoch) VALUES ($1, $2, $3, $4, $5, $6)
                 ON CONFLICT (repository, scope, files, round) DO NOTHING RETURNING id",
                &[same[0], same[1], same[2], same[3], &head, &boot.0],
            )
            .await
            .map_err(err)?;
        if let Some(row) = row {
            return Ok(Opened::New(Held { run: row.get(0), epoch: boot.0 }));
        }
        let known = "SELECT id FROM mek_run WHERE repository = $1 AND scope = $2 AND files = $3 AND round = $4";
        Ok(Opened::Known(c.query_one(known, &same).await.map_err(err)?.get(0)))
    }

    async fn call_job(&self, held: Held, call: &Call) -> Result<Job, Error> {
        let mut c = self.client().await?;
        let tx = c.transaction().await.map_err(err)?;
        lock(&tx, held).await?;
        let known = format!("SELECT {JOB} FROM mek_run_job j WHERE j.run_id = $1 AND j.call = $2");
        let key = call.key.as_slice();
        let inputs = call.inputs.as_ref().map(|i| i.0.as_slice());
        let id: JobId = if let Some(row) = tx.query_opt(&known, &[&held.run, &key]).await.map_err(err)? {
            let job = job(&row)?;
            if job.answer.is_some() || job.machine {
                return Ok(job);
            }
            job.id
        } else {
            let count = tx.query_one("SELECT count(*) FROM mek_run_job WHERE run_id = $1", &[&held.run]).await.map_err(err)?;
            if usize::try_from(count.get::<_, i64>(0)).map_err(err)? >= MAX_JOBS {
                return Err(Error::TooManyJobs);
            }
            let insert = "INSERT INTO mek_run_job (run_id, function, arguments, call, machine) VALUES ($1, $2, $3, $4, $5) RETURNING id";
            let row = tx.query_one(insert, &[&held.run, &call.function, &call.arguments, &key, &call.machine]).await;
            row.map_err(err)?.get(0)
        };
        let from = match inputs {
            Some(inputs) => earlier(&tx, held.run, inputs).await?,
            None => None,
        };
        let row = tx
            .query_one(
                &format!(
                    "UPDATE mek_run_job j SET machine = $2, inputs = $3, answer_from = e.id, outcome = e.outcome, value = e.value,
                         summary = e.summary, ended_at = CASE WHEN e.id IS NOT NULL THEN now() END
                     FROM (SELECT) one LEFT JOIN mek_run_job e ON e.id = $4
                     WHERE j.id = $1 RETURNING {JOB}"
                ),
                &[&id, &call.machine, &inputs, &from],
            )
            .await
            .map_err(err)?;
        let job = job(&row)?;
        tx.commit().await.map_err(err)?;
        Ok(job)
    }

    async fn finish_job(&self, held: Held, id: JobId, attempt: i16, answer: &Answer) -> Result<Job, Error> {
        let mut c = self.client().await?;
        let tx = c.transaction().await.map_err(err)?;
        lock(&tx, held).await?;
        let open = "WHERE id = $1 AND run_id = $2 AND attempt = $3 AND outcome IS NULL";
        if answer.outcome == Outcome::NoAnswer && attempt < MAX_ATTEMPTS {
            tx.execute(&format!("UPDATE mek_run_job SET attempt = attempt + 1 {open}"), &[&id, &held.run, &attempt]).await
        } else {
            tx.execute(
                &format!("UPDATE mek_run_job SET outcome = $4, value = $5, summary = $6, ended_at = now() {open}"),
                &[&id, &held.run, &attempt, &answer.outcome.as_str(), &answer.value, &answer.summary],
            )
            .await
        }
        .map_err(err)?;
        let now = format!("SELECT {JOB} FROM mek_run_job j WHERE j.id = $1 AND j.run_id = $2");
        let row = tx.query_opt(&now, &[&id, &held.run]).await.map_err(err)?.ok_or_else(|| no_such_job(id))?;
        let job = job(&row)?;
        tx.commit().await.map_err(err)?;
        Ok(job)
    }

    async fn end_run(&self, held: Held, outcome: Outcome, summary: &str) -> Result<(), Error> {
        run_outcome(outcome)?;
        let mut c = self.client().await?;
        let tx = c.transaction().await.map_err(err)?;
        lock(&tx, held).await?;
        if outcome == Outcome::Passed {
            // NULL without a job, and for one without an answer.
            let fine = "SELECT bool_and(coalesce(outcome IN ('passed', 'skipped'), false)) FROM mek_run_job WHERE run_id = $1";
            if tx.query_one(fine, &[&held.run]).await.map_err(err)?.get::<_, Option<bool>>(0) != Some(true) {
                return Err(Error::NotPassed);
            }
        }
        let rest = Answer::cancelled();
        tx.execute(
            "UPDATE mek_run_job SET outcome = $2, value = $3, summary = $4, ended_at = now() WHERE run_id = $1 AND outcome IS NULL",
            &[&held.run, &rest.outcome.as_str(), &rest.value, &rest.summary],
        )
        .await
        .map_err(err)?;
        let end = "UPDATE mek_run SET outcome = $2, summary = $3, ended_at = now() WHERE id = $1";
        tx.execute(end, &[&held.run, &outcome.as_str(), &shown(summary)]).await.map_err(err)?;
        tx.commit().await.map_err(err)
    }
}

impl Store for PgStore {
    fn open<'a>(&'a self, boot: Boot, run: &'a NewRun) -> BoxFut<'a, Result<Opened, Error>> {
        Box::pin(self.open_run(boot, run))
    }

    fn boot(&self) -> BoxFut<'_, Result<Boot, Error>> {
        Box::pin(async {
            let next = self.client().await?.query_one("SELECT nextval('mek_run_boot')::int", &[]).await;
            Ok(Boot(next.map_err(err)?.get(0)))
        })
    }

    fn take_over(&self, boot: Boot) -> BoxFut<'_, Result<Vec<(Held, Run)>, Error>> {
        Box::pin(async move {
            let c = self.client().await?;
            let earlier = format!("UPDATE mek_run r SET epoch = $1 WHERE r.ended_at IS NULL AND r.epoch < $1 RETURNING {RUN}");
            let rows = c.query(&earlier, &[&boot.0]).await.map_err(err)?;
            let mut open = rows
                .iter()
                .map(|row| Ok((Held { run: row.get("id"), epoch: row.get("epoch") }, run(row)?)))
                .collect::<Result<Vec<_>, Error>>()?;
            open.sort_by_key(|(held, _)| held.run);
            Ok(open)
        })
    }

    fn call<'a>(&'a self, held: Held, call: &'a Call) -> BoxFut<'a, Result<Job, Error>> {
        Box::pin(self.call_job(held, call))
    }

    fn finish<'a>(&'a self, held: Held, job: JobId, attempt: i16, answer: &'a Answer) -> BoxFut<'a, Result<Job, Error>> {
        Box::pin(self.finish_job(held, job, attempt, answer))
    }

    fn end<'a>(&'a self, held: Held, outcome: Outcome, summary: &'a str) -> BoxFut<'a, Result<(), Error>> {
        Box::pin(self.end_run(held, outcome, summary))
    }

    fn look(&self, id: RunId) -> BoxFut<'_, Result<Option<Seen>, Error>> {
        Box::pin(async move {
            let mut c = self.client().await?;
            // One moment for both tables.
            let tx = c.build_transaction().isolation_level(mek_db::pg::tokio_postgres::IsolationLevel::RepeatableRead);
            let tx = tx.read_only(true).start().await.map_err(err)?;
            let Some(row) = tx.query_opt(&format!("SELECT {RUN} FROM mek_run r WHERE r.id = $1"), &[&id]).await.map_err(err)? else {
                return Ok(None);
            };
            let jobs = format!("SELECT {JOB} FROM mek_run_job j WHERE j.run_id = $1 ORDER BY j.id");
            let jobs = tx.query(&jobs, &[&id]).await.map_err(err)?;
            Ok(Some((run(&row)?, jobs.iter().map(job).collect::<Result<_, _>>()?)))
        })
    }
}
