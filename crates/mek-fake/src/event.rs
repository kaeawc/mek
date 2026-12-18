//! What happens: one event at a time, in simulated time, each with its ground truth beside it.

use crate::universe::{Actor, AgentId, OutsiderId, PersonId, RepoId, Role, TenantId};
use serde::Serialize;

macro_rules! ids {
    ($($(#[$doc:meta])* $name:ident),* $(,)?) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
        pub struct $name(pub u64);
    )*};
}

ids! {
    /// A change request: a commit with a stable change id; its pushes are patchsets.
    ChangeId,
    IssueId,
    RunId,
    JobId,
    AlertId,
    /// What one or many events come from: the unit a fold should show once.
    CauseId,
    InboxId,
    /// A stranger's request, kept apart from issues.
    RequestId,
    /// A private vulnerability report.
    ReportId,
    AdvisoryId,
}

/// Something that happened, at a simulated time, with its ground truth.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Event {
    /// Strictly increasing.
    pub seq: u64,
    /// Milliseconds since the Unix epoch; never decreasing.
    pub at_ms: u64,
    pub tenant: TenantId,
    pub kind: EventKind,
    pub truth: Truth,
}

/// What the simulation knows and a fold has to guess: where an event comes from, whose attention it
/// competes for, and whether that person had to decide something, by when.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Truth {
    pub cause: CauseId,
    pub person: Option<PersonId>,
    pub needed: Option<Need>,
}

/// A decision only the person could make.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Need {
    pub decision: Decision,
    pub deadline_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Decision {
    /// Approve content a high-risk rule matched.
    Approve,
    /// Settle a blocking finding the agent disputes.
    SettleDispute,
    /// Main is red and nobody is fixing it.
    MainRed,
    /// Money nears a limit: raise it or let work wait.
    RaiseLimit,
    /// A limit was reached and work waits.
    LimitReached,
    /// A secret leaked: rotate it.
    RotateSecret,
    /// A reachable vulnerability, or an unmapped high one: fix or delegate.
    FixAlert,
    /// A private vulnerability report waits for a maintainer.
    TriageReport,
    /// A stranger's request waits to be accepted or declined.
    AcceptRequest,
    /// An agent's terminal stopped to ask.
    AnswerAgent,
}

impl Decision {
    /// Whether it may interrupt: a decision only they can make now, something they own broken and
    /// unhandled, or money at a limit (PRODUCT.md, Notifications).
    pub fn interrupts(self) -> bool {
        !matches!(self, Decision::TriageReport | Decision::AcceptRequest)
    }
}

/// What a cause is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum CauseKind {
    /// A change, or a stack of them.
    Change {
        root: ChangeId,
    },
    /// A merge that turned main red: every run it turns red folds into it.
    BadMerge {
        repo: RepoId,
        change: ChangeId,
    },
    /// An advisory: every repository it reaches folds into it.
    Cve {
        advisory: AdvisoryId,
    },
    FlakyBurst {
        repo: RepoId,
    },
    /// The infrastructure failed jobs across a tenant.
    Incident,
    ReleaseDay {
        repo: RepoId,
    },
    Limit {
        scope: Scope,
    },
    Issue {
        issue: IssueId,
    },
    Request {
        request: RequestId,
    },
    Alert {
        alert: AlertId,
    },
    Report {
        report: ReportId,
    },
    Terminal {
        agent: AgentId,
        session: u32,
    },
    Admin,
}

/// Where a limit applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum Scope {
    Tenant,
    Repo(RepoId),
    Grant(AgentId),
}

/// Why a change may merge.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Basis {
    Green,
    /// A rule allowed it red; the rule's name.
    Policy(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Verdict {
    Green,
    Red,
    Canceled,
}

/// Why a job failed: the line, the job, and whose problem it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Failure {
    pub excerpt: &'static str,
    /// "the change", "main" or "mek".
    pub whose: &'static str,
    /// The same job fails on main.
    pub on_main: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Outcome {
    Passed,
    Failed(Failure),
    /// A test that passed and failed on the same inputs: stays red, never retried to green.
    Flaky {
        test: u32,
    },
    Canceled,
}

impl Outcome {
    pub fn passed(self) -> bool {
        self == Outcome::Passed
    }
}

/// Why a job doesn't run on mek's machines.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Wait {
    /// The plan's jobs at once are all running.
    Concurrency,
    /// A limit would be passed; it waits until raised or the month resets.
    Limit(Scope),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Fixes {
    Nothing,
    Main,
    Alert(AlertId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Closure {
    /// The change that names it landed.
    Landed(ChangeId),
    /// Its acceptance checks passed on main.
    ChecksPassed(ChangeId),
    /// Main went green again (an issue mek opened).
    Recovered,
    NotPlanned,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Severity {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum AlertKind {
    Dependency { advisory: AdvisoryId, severity: Severity, reachable: bool, mapped: bool },
    Secret { secret: &'static str },
    PolicyDrift { what: &'static str },
}

impl AlertKind {
    /// Whether the alert may interrupt (PRODUCT.md, Security): a leaked secret always; a
    /// vulnerability when reachable, or when unmapped and high or critical.
    pub fn interrupts(self) -> bool {
        match self {
            AlertKind::Secret { .. } => true,
            AlertKind::Dependency { severity, reachable, mapped, .. } => {
                reachable || (!mapped && matches!(severity, Severity::High | Severity::Critical))
            }
            AlertKind::PolicyDrift { .. } => false,
        }
    }
}

/// What an inbox item is about, as the item shows it: its repository, and the change when it is
/// one's (for a red main, the merge that turned it red). mek's server sends this with the item, so
/// a reader links an item to its subject without the ground truth.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Subject {
    pub repo: Option<RepoId>,
    pub change: Option<ChangeId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum InboxKind {
    NeedsYou(Decision),
    /// Red, and an agent is on it.
    HandledByAgents,
    Delegated,
    Merged,
    Info,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum BurstKind {
    ReleaseDay,
    Incident,
    CveWave,
    FlakyBurst,
}

/// What an agent's terminal reports, after the Program Status Protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Terminal {
    Working { progress: u8 },
    Blocked(crate::status::BlockKind),
    Idle,
    Done,
    Error,
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub enum EventKind {
    CauseOpened {
        cause: CauseId,
        kind: CauseKind,
    },
    CauseResolved {
        cause: CauseId,
        by: Actor,
    },

    ChangeOpened {
        repo: RepoId,
        change: ChangeId,
        author: Actor,
        below: Option<ChangeId>,
        fork: bool,
        hunks: u8,
        /// The high-risk rule its content matches, and which hunks.
        policy: Option<&'static str>,
        policy_mask: u64,
        docs_only: bool,
        issue: Option<IssueId>,
        fixes: Fixes,
    },
    PatchsetPushed {
        repo: RepoId,
        change: ChangeId,
        patchset: u16,
        changed: u64,
        approved: u64,
    },
    ProvenanceRecorded {
        change: ChangeId,
        patchset: u16,
        agent_lines: u32,
        unaccounted_lines: u32,
    },
    Restacked {
        change: ChangeId,
        below: Option<ChangeId>,
    },
    ReviewRequested {
        change: ChangeId,
        reviewer: PersonId,
        rule: Option<&'static str>,
    },
    ReviewHandedOff {
        change: ChangeId,
        from: PersonId,
        to: PersonId,
    },
    ReviewApproved {
        change: ChangeId,
        patchset: u16,
        by: Actor,
        mask: u64,
    },
    FindingRaised {
        change: ChangeId,
        finding: u32,
        by: Actor,
        blocking: bool,
        text: &'static str,
    },
    FindingDisputed {
        change: ChangeId,
        finding: u32,
        by: Actor,
    },
    FindingSettled {
        change: ChangeId,
        finding: u32,
        upheld: bool,
        by: Actor,
    },
    VerdictComputed {
        change: ChangeId,
        patchset: u16,
        verdict: Verdict,
    },
    ChangeEnqueued {
        repo: RepoId,
        change: ChangeId,
        basis: Basis,
    },
    QueueBatchFailed {
        repo: RepoId,
        batch: u8,
        culprit: ChangeId,
    },
    ChangeMerged {
        repo: RepoId,
        change: ChangeId,
        patchset: u16,
        commit: u64,
        basis: Basis,
    },
    ChangeStale {
        repo: RepoId,
        change: ChangeId,
        idle_days: u32,
        why: &'static str,
    },
    ChangeClosed {
        repo: RepoId,
        change: ChangeId,
        by: Actor,
    },

    RunStarted {
        repo: RepoId,
        run: RunId,
        change: ChangeId,
        patchset: u16,
        fork: bool,
        jobs: u8,
    },
    JobStarted {
        repo: RepoId,
        run: RunId,
        job: JobId,
        name: &'static str,
        grant: Option<AgentId>,
        reserve_millicents: u64,
    },
    JobReused {
        run: RunId,
        job: JobId,
        name: &'static str,
        from_run: RunId,
    },
    /// A fork's job: it goes to GitHub's runners, never to a machine of mek's.
    JobDeferred {
        run: RunId,
        job: JobId,
        name: &'static str,
    },
    JobWaiting {
        run: RunId,
        job: JobId,
        name: &'static str,
        why: Wait,
    },
    JobFinished {
        run: RunId,
        job: JobId,
        name: &'static str,
        outcome: Outcome,
        seconds: u32,
    },
    UsageMetered {
        repo: RepoId,
        job: JobId,
        grant: Option<AgentId>,
        millicents: u64,
    },
    RunFinished {
        run: RunId,
        verdict: Verdict,
    },
    MainRed {
        repo: RepoId,
        commit: u64,
        by_change: ChangeId,
        issue: IssueId,
        fixing: Option<AgentId>,
    },
    MainGreen {
        repo: RepoId,
        commit: u64,
    },
    FlakyTestNamed {
        repo: RepoId,
        test: u32,
        owner: PersonId,
    },

    IssueOpened {
        repo: RepoId,
        issue: IssueId,
        by: Actor,
        parent: Option<IssueId>,
        blocked_by: Option<IssueId>,
        milestone: Option<u8>,
        checks: bool,
        from_request: Option<RequestId>,
        title: &'static str,
    },
    IssueClaimed {
        issue: IssueId,
        agent: AgentId,
        lease_until_ms: u64,
    },
    ClaimRenewed {
        issue: IssueId,
        agent: AgentId,
        lease_until_ms: u64,
    },
    ClaimExpired {
        issue: IssueId,
        agent: AgentId,
    },
    IssueClosed {
        issue: IssueId,
        how: Closure,
    },
    RequestReceived {
        repo: RepoId,
        request: RequestId,
        from: OutsiderId,
    },
    RequestDeclined {
        request: RequestId,
        by: PersonId,
    },

    SecurityAlert {
        repo: RepoId,
        alert: AlertId,
        kind: AlertKind,
        interrupts: bool,
    },
    AlertDelegated {
        alert: AlertId,
        agent: AgentId,
        by: PersonId,
    },
    AlertResolved {
        alert: AlertId,
        change: Option<ChangeId>,
    },
    PushRefused {
        repo: RepoId,
        by: Actor,
        secret: &'static str,
        line: u32,
    },
    AdvisoryPublished {
        advisory: AdvisoryId,
        repo: RepoId,
        severity: Severity,
        summary: &'static str,
        report: Option<ReportId>,
    },
    PrivateReportOpened {
        repo: RepoId,
        report: ReportId,
        from: OutsiderId,
    },
    /// The fix of an embargoed advisory ran on mek's machines, results seen only by its members.
    EmbargoedRun {
        report: ReportId,
        passed: bool,
    },

    LimitNear {
        scope: Scope,
        percent: u8,
    },
    LimitReached {
        scope: Scope,
    },
    RaiseRequested {
        scope: Scope,
        by: AgentId,
    },
    LimitRaised {
        scope: Scope,
        by: PersonId,
        limit_millicents: u64,
    },
    RaiseDeclined {
        scope: Scope,
        by: PersonId,
    },
    MonthReset,

    SettingChanged {
        repo: Option<RepoId>,
        key: &'static str,
        value: &'static str,
        by: PersonId,
    },
    RoleChanged {
        person: PersonId,
        role: Role,
        by: PersonId,
    },
    GrantRenewed {
        agent: AgentId,
        by: PersonId,
    },
    InboxItem {
        item: InboxId,
        person: PersonId,
        kind: InboxKind,
        subject: Subject,
        notify: bool,
    },
    BurstStarted {
        kind: BurstKind,
        repo: RepoId,
        until_ms: u64,
    },
    BurstEnded {
        kind: BurstKind,
        repo: RepoId,
    },
    ReleaseTagged {
        repo: RepoId,
        version: u64,
    },
    Terminal {
        agent: AgentId,
        session: u32,
        state: Terminal,
        change: Option<ChangeId>,
    },
}

impl EventKind {
    /// The variant's name, for counting.
    pub fn name(&self) -> &'static str {
        match self {
            EventKind::CauseOpened { .. } => "cause_opened",
            EventKind::CauseResolved { .. } => "cause_resolved",
            EventKind::ChangeOpened { .. } => "change_opened",
            EventKind::PatchsetPushed { .. } => "patchset_pushed",
            EventKind::ProvenanceRecorded { .. } => "provenance_recorded",
            EventKind::Restacked { .. } => "restacked",
            EventKind::ReviewRequested { .. } => "review_requested",
            EventKind::ReviewHandedOff { .. } => "review_handed_off",
            EventKind::ReviewApproved { .. } => "review_approved",
            EventKind::FindingRaised { .. } => "finding_raised",
            EventKind::FindingDisputed { .. } => "finding_disputed",
            EventKind::FindingSettled { .. } => "finding_settled",
            EventKind::VerdictComputed { .. } => "verdict_computed",
            EventKind::ChangeEnqueued { .. } => "change_enqueued",
            EventKind::QueueBatchFailed { .. } => "queue_batch_failed",
            EventKind::ChangeMerged { .. } => "change_merged",
            EventKind::ChangeStale { .. } => "change_stale",
            EventKind::ChangeClosed { .. } => "change_closed",
            EventKind::RunStarted { .. } => "run_started",
            EventKind::JobStarted { .. } => "job_started",
            EventKind::JobReused { .. } => "job_reused",
            EventKind::JobDeferred { .. } => "job_deferred",
            EventKind::JobWaiting { .. } => "job_waiting",
            EventKind::JobFinished { .. } => "job_finished",
            EventKind::UsageMetered { .. } => "usage_metered",
            EventKind::RunFinished { .. } => "run_finished",
            EventKind::MainRed { .. } => "main_red",
            EventKind::MainGreen { .. } => "main_green",
            EventKind::FlakyTestNamed { .. } => "flaky_test_named",
            EventKind::IssueOpened { .. } => "issue_opened",
            EventKind::IssueClaimed { .. } => "issue_claimed",
            EventKind::ClaimRenewed { .. } => "claim_renewed",
            EventKind::ClaimExpired { .. } => "claim_expired",
            EventKind::IssueClosed { .. } => "issue_closed",
            EventKind::RequestReceived { .. } => "request_received",
            EventKind::RequestDeclined { .. } => "request_declined",
            EventKind::SecurityAlert { .. } => "security_alert",
            EventKind::AlertDelegated { .. } => "alert_delegated",
            EventKind::AlertResolved { .. } => "alert_resolved",
            EventKind::PushRefused { .. } => "push_refused",
            EventKind::AdvisoryPublished { .. } => "advisory_published",
            EventKind::PrivateReportOpened { .. } => "private_report_opened",
            EventKind::EmbargoedRun { .. } => "embargoed_run",
            EventKind::LimitNear { .. } => "limit_near",
            EventKind::LimitReached { .. } => "limit_reached",
            EventKind::RaiseRequested { .. } => "raise_requested",
            EventKind::LimitRaised { .. } => "limit_raised",
            EventKind::RaiseDeclined { .. } => "raise_declined",
            EventKind::MonthReset => "month_reset",
            EventKind::SettingChanged { .. } => "setting_changed",
            EventKind::RoleChanged { .. } => "role_changed",
            EventKind::GrantRenewed { .. } => "grant_renewed",
            EventKind::InboxItem { .. } => "inbox_item",
            EventKind::BurstStarted { .. } => "burst_started",
            EventKind::BurstEnded { .. } => "burst_ended",
            EventKind::ReleaseTagged { .. } => "release_tagged",
            EventKind::Terminal { .. } => "terminal",
        }
    }
}
