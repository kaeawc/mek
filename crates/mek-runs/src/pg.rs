//! Postgres [`Store`]. Whoever writes to a run locks its row first, which is also where it learns that
//! another mek has it.

use crate::{
    Answer, Boot, Call, Commit, Ending, Error, Found, Held, Inputs, Job, JobId, MAX_ATTEMPTS, MAX_JOBS, NewRun, Opened, Outcome,
    Repository, Run, RunId, Scope, Seen, Store, no_such_job, nothing_to_take_back, shown, still_open, verdict,
};
use mek_core::cache::BoxFut;
use mek_db::pg::tokio_postgres::types::ToSql;
use mek_db::pg::tokio_postgres::{Row, Transaction};
use mek_db::pg::{Pool, PooledClient};

pub struct PgStore {
    pool: Pool,
}

const RUN: &str =
    "r.id, r.epoch, r.repository, r.name, r.scope, r.files, r.head, r.round, r.outcome, r.summary, r.told_at IS NOT NULL AS told";
const JOB: &str = "j.id, j.function, j.arguments, j.machine, j.inputs, j.attempt, j.outcome, j.value, j.summary, j.answer_from, j.taken_back_at IS NOT NULL AS taken_back";

fn err(e: impl std::error::Error + 'static) -> Error {
    Error::Store(mek_db::pg::said(&e))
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
        repository: Repository { id: u64::try_from(row.get::<_, i64>("repository")).map_err(err)?, name: row.get("name") },
        scope: Scope::parse(scope).ok_or_else(|| unknown("scope", scope))?,
        files: commit(row.get("files"))?,
        head: row.get::<_, Option<&str>>("head").map(commit).transpose()?,
        round: row.get("round"),
    };
    Ok(Run { id: row.get("id"), about, outcome: outcome(row)?, summary: row.get("summary"), told: row.get("told") })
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
        taken_back: row.get("taken_back"),
    })
}

/// Locks the run until the transaction ends, if `held` still has it and it is open.
async fn lock(tx: &Transaction<'_>, held: Held) -> Result<(), Error> {
    let mine = "SELECT ended_at IS NOT NULL FROM mek_run WHERE id = $1 AND epoch = $2 FOR UPDATE";
    let row = tx.query_opt(mine, &[&held.run, &held.epoch]).await.map_err(err)?.ok_or(Error::Lost)?;
    if row.get(0) { Err(Error::Ended) } else { Ok(()) }
}

/// The newest answer that a job of the run may use: one that needed no machine, or is main's or its own scope's.
/// It stays locked until the copy is stored, so that nobody can take it back in between and miss the copy.
async fn earlier(tx: &Transaction<'_>, run: RunId, inputs: &[u8]) -> Result<Option<JobId>, Error> {
    let row = tx
        .query_opt(
            "SELECT j.id FROM mek_run_job j
             JOIN mek_run r ON r.id = j.run_id
             JOIN mek_run mine ON mine.id = $1
             WHERE j.inputs = $2 AND j.outcome = 'passed' AND j.answer_from IS NULL AND j.taken_back_at IS NULL
               AND r.repository = mine.repository
               AND (NOT j.machine OR r.scope = 'main' OR r.scope = mine.scope)
             ORDER BY j.id DESC LIMIT 1 FOR SHARE OF j",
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
        let repository = new.repository.number()?;
        let same: [&(dyn ToSql + Sync); 4] = [&repository, &scope, &files, &new.round];
        let row = c
            .query_opt(
                "INSERT INTO mek_run (repository, scope, files, round, name, head, epoch) VALUES ($1, $2, $3, $4, $5, $6, $7)
                 ON CONFLICT (repository, scope, files, round) DO NOTHING RETURNING id",
                &[same[0], same[1], same[2], same[3], &new.repository.name, &head, &boot.0],
            )
            .await
            .map_err(err)?;
        if let Some(row) = row {
            return Ok(Opened::New(Held { run: row.get(0), epoch: boot.0 }));
        }
        let known = "SELECT id, told_at IS NULL AND epoch = $5 FROM mek_run
                     WHERE repository = $1 AND scope = $2 AND files = $3 AND round = $4";
        let row = c.query_one(known, &[same[0], same[1], same[2], same[3], &boot.0]).await.map_err(err)?;
        let run = row.get(0);
        Ok(if row.get(1) { Opened::Mine(Held { run, epoch: boot.0 }) } else { Opened::Known(run) })
    }

    async fn call_job(&self, held: Held, call: &Call) -> Result<Job, Error> {
        let mut c = self.client().await?;
        let tx = c.transaction().await.map_err(err)?;
        lock(&tx, held).await?;
        let key = call.key.as_slice();
        let inputs = call.inputs.as_ref().map(|i| i.0.as_slice());
        let others = "SELECT count(*) FROM mek_run_job WHERE run_id = $1 AND called = $2 AND call <> $3";
        let others = tx.query_one(others, &[&held.run, &held.epoch, &key]).await.map_err(err)?;
        if usize::try_from(others.get::<_, i64>(0)).map_err(err)? >= MAX_JOBS {
            return Err(Error::TooManyJobs);
        }
        let known = format!("UPDATE mek_run_job j SET called = $3 WHERE j.run_id = $1 AND j.call = $2 RETURNING {JOB}");
        let id: JobId = if let Some(row) = tx.query_opt(&known, &[&held.run, &key, &held.epoch]).await.map_err(err)? {
            let job = job(&row)?;
            if job.answer.is_some() || job.machine {
                tx.commit().await.map_err(err)?;
                return Ok(job);
            }
            job.id
        } else {
            let insert = "INSERT INTO mek_run_job (run_id, function, arguments, call, machine, called)
                          VALUES ($1, $2, $3, $4, $5, $6) RETURNING id";
            let new: [&(dyn ToSql + Sync); 6] = [&held.run, &call.function, &call.arguments, &key, &call.machine, &held.epoch];
            tx.query_one(insert, &new).await.map_err(err)?.get(0)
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

    async fn end_run(&self, held: Held, ending: Ending, summary: &str) -> Result<Run, Error> {
        let mut c = self.client().await?;
        let tx = c.transaction().await.map_err(err)?;
        match lock(&tx, held).await {
            Ok(()) => {}
            Err(Error::Ended) => {
                let ended = format!("SELECT {RUN} FROM mek_run r WHERE r.id = $1");
                return run(&tx.query_one(&ended, &[&held.run]).await.map_err(err)?);
            }
            Err(e) => return Err(e),
        }
        let called = "SELECT outcome, taken_back_at IS NOT NULL FROM mek_run_job WHERE run_id = $1 AND called = $2";
        let called = tx.query(called, &[&held.run, &held.epoch]).await.map_err(err)?;
        let jobs = called.iter().map(|row| Ok((outcome(row)?, row.get(1)))).collect::<Result<Vec<_>, Error>>()?;
        let rest = Answer::cancelled();
        tx.execute(
            "UPDATE mek_run_job SET outcome = $2, value = $3, summary = $4, ended_at = now() WHERE run_id = $1 AND outcome IS NULL",
            &[&held.run, &rest.outcome.as_str(), &rest.value, &rest.summary],
        )
        .await
        .map_err(err)?;
        let end = format!("UPDATE mek_run r SET outcome = $2, summary = $3, ended_at = now() WHERE r.id = $1 RETURNING {RUN}");
        let row = tx.query_one(&end, &[&held.run, &verdict(ending, &jobs).as_str(), &shown(summary)]).await.map_err(err)?;
        let run = run(&row)?;
        tx.commit().await.map_err(err)?;
        Ok(run)
    }

    async fn take_back_answer(&self, id: JobId) -> Result<Vec<RunId>, Error> {
        let mut c = self.client().await?;
        let tx = c.transaction().await.map_err(err)?;
        // Whether everyone may use it. A copy whose first answer isn't its own scope's came from main, or from a run
        // that was deleted: then nobody knows, and it counts as everyone's.
        let named = "SELECT r.repository, r.scope, j.inputs, j.taken_back_at IS NOT NULL,
                         NOT j.machine OR r.scope = 'main' OR j.answer_from IS NOT NULL AND NOT EXISTS (
                             SELECT FROM mek_run_job f JOIN mek_run fr ON fr.id = f.run_id WHERE f.id = j.answer_from AND fr.scope = r.scope)
                     FROM mek_run_job j JOIN mek_run r ON r.id = j.run_id WHERE j.id = $1 AND j.outcome = 'passed'";
        let row = tx.query_opt(named, &[&id]).await.map_err(err)?.ok_or_else(|| nothing_to_take_back(id))?;
        let (repository, scope, inputs): (i64, &str, Option<&[u8]>) = (row.get(0), row.get(1), row.get(2));
        let (taken_back, everyones): (bool, bool) = (row.get(3), row.get(4));
        let same =
            "r.id = j.run_id AND j.outcome = 'passed' AND r.repository = $2 AND (j.id = $1 OR j.inputs = $3) AND ($4 OR r.scope = $5)";
        let named: [&(dyn ToSql + Sync); 5] = [&id, &repository, &inputs, &everyones, &scope];
        if !taken_back {
            let set = format!("UPDATE mek_run_job j SET taken_back_at = now() FROM mek_run r WHERE {same} AND j.taken_back_at IS NULL");
            // The first answers alone, and before the copies: this waits for a copy that is being made, so that the
            // next statement sees it.
            tx.execute(&format!("{set} AND j.answer_from IS NULL"), &named).await.map_err(err)?;
            // Not the copies of a good one: that is main's, or was made after the statement before.
            let good = "SELECT FROM mek_run_job f WHERE f.id = j.answer_from AND f.taken_back_at IS NULL";
            tx.execute(&format!("{set} AND j.answer_from IS NOT NULL AND NOT EXISTS ({good})"), &named).await.map_err(err)?;
        }
        let runs =
            format!("SELECT DISTINCT r.id FROM mek_run_job j JOIN mek_run r ON {same} AND j.taken_back_at IS NOT NULL ORDER BY r.id");
        let runs = tx.query(&runs, &named).await.map_err(err)?;
        tx.commit().await.map_err(err)?;
        Ok(runs.iter().map(|row| row.get(0)).collect())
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

    fn take_over(&self, boot: Boot) -> BoxFut<'_, Result<Found, Error>> {
        Box::pin(async move {
            let c = self.client().await?;
            let open = format!("UPDATE mek_run r SET epoch = $1 WHERE r.told_at IS NULL AND r.epoch <= $1 RETURNING {RUN}");
            let mut found = Found::default();
            for row in c.query(&open, &[&boot.0]).await.map_err(err)? {
                let id = row.get("id");
                match run(&row) {
                    Ok(run) => found.runs.push((Held { run: id, epoch: boot.0 }, run)),
                    Err(why) => found.unknown.push((id, why.to_string())),
                }
            }
            found.runs.sort_by_key(|(held, _)| held.run);
            found.unknown.sort();
            Ok(found)
        })
    }

    fn call<'a>(&'a self, held: Held, call: &'a Call) -> BoxFut<'a, Result<Job, Error>> {
        Box::pin(self.call_job(held, call))
    }

    fn finish<'a>(&'a self, held: Held, job: JobId, attempt: i16, answer: &'a Answer) -> BoxFut<'a, Result<Job, Error>> {
        Box::pin(self.finish_job(held, job, attempt, answer))
    }

    fn end<'a>(&'a self, held: Held, ending: Ending, summary: &'a str) -> BoxFut<'a, Result<Run, Error>> {
        Box::pin(self.end_run(held, ending, summary))
    }

    fn told(&self, held: Held) -> BoxFut<'_, Result<(), Error>> {
        Box::pin(async move {
            let c = self.client().await?;
            let told = "UPDATE mek_run SET told_at = coalesce(told_at, now()) WHERE id = $1 AND epoch = $2 AND ended_at IS NOT NULL";
            if c.execute(told, &[&held.run, &held.epoch]).await.map_err(err)? > 0 {
                return Ok(());
            }
            let mine = c.query_opt("SELECT FROM mek_run WHERE id = $1 AND epoch = $2", &[&held.run, &held.epoch]).await;
            Err(if mine.map_err(err)?.is_some() { still_open(held.run) } else { Error::Lost })
        })
    }

    fn take_back(&self, job: JobId) -> BoxFut<'_, Result<Vec<RunId>, Error>> {
        Box::pin(self.take_back_answer(job))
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
