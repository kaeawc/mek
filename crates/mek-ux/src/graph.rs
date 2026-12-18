//! The pipeline as a graph: jobs in stages, left to right, each joined to the jobs it waits on.
//! A stage folds to one node, the slowest path can be marked, and the view zooms about the
//! pointer and pans. Pure layout and camera math: the app draws it, `mek pipeline view` names the
//! same stages, jobs and slowest path (PRODUCT.md, "The pipeline has its own page").

/// What happened to a job on the change shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Outcome {
    /// Failed: the change can't land until it passes.
    Failed,
    /// Failed, and passed before on the same inputs: named with its evidence, never retried.
    Flaky,
    /// Running now.
    Running,
    /// Ran and passed.
    Passed,
    /// Answered from an earlier run with the same inputs.
    Reused,
    /// Didn't run: nothing it reads changed.
    Skipped,
}

impl Outcome {
    /// The word a node shows.
    pub const fn word(self) -> &'static str {
        match self {
            Outcome::Failed => "failed",
            Outcome::Flaky => "flaky",
            Outcome::Running => "running",
            Outcome::Passed => "passed",
            Outcome::Reused => "reused",
            Outcome::Skipped => "skipped",
        }
    }

    /// Red: it keeps the change from landing.
    pub const fn red(self) -> bool {
        matches!(self, Outcome::Failed | Outcome::Flaky)
    }
}

impl Job {
    /// Machine seconds it took on this run: none when reused or skipped.
    pub const fn spent(&self) -> u32 {
        match self.outcome {
            Outcome::Reused | Outcome::Skipped => 0,
            _ => self.secs,
        }
    }
}

/// One job of the pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    pub name: &'static str,
    /// Its column: 0 runs first.
    pub stage: usize,
    /// The jobs it waits on, by name.
    pub after: &'static [&'static str],
    pub outcome: Outcome,
    /// Seconds it took, or takes as a rule when running, reused or skipped.
    pub secs: u32,
}

/// The sizes the layout uses, in points at zoom 1.
pub const COL_W: f32 = 236.0;
pub const NODE_W: f32 = 188.0;
pub const NODE_H: f32 = 48.0;
pub const ROW_H: f32 = 60.0;
/// Room above the first row for the stage's name.
pub const HEAD_H: f32 = 32.0;
pub const ZOOM_MIN: f32 = 0.5;
pub const ZOOM_MAX: f32 = 2.0;

/// What a node stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Node {
    /// A job, by its index.
    Job(usize),
    /// A folded stage: its index, how many jobs it holds, and its worst outcome.
    Stage { stage: usize, jobs: usize, worst: Outcome },
}

/// A node where it is drawn, at zoom 1: `[x, y, w, h]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub node: Node,
    pub rect: [f32; 4],
}

/// The graph laid out at zoom 1.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub nodes: Vec<Placed>,
    /// From the right edge of one node to the left edge of the next, and whether both ends are on
    /// the slowest path.
    pub edges: Vec<([f32; 2], [f32; 2], bool)>,
    pub size: [f32; 2],
}

/// How many stages the jobs fill.
pub fn stages(jobs: &[Job]) -> usize {
    jobs.iter().map(|j| j.stage + 1).max().unwrap_or(0)
}

/// The jobs on the slowest path of this run, first to last: the chain of `after` whose machine
/// time adds up to the most. A reused or skipped job took none. Ties go to the job listed first;
/// a job's `after` names jobs of earlier stages.
pub fn slowest(jobs: &[Job]) -> Vec<usize> {
    let index = |name: &str| jobs.iter().position(|j| j.name == name);
    // Longest time to finish each job, through the job before it on that path.
    let mut best: Vec<(u64, Option<usize>)> = vec![(0, None); jobs.len()];
    let mut order: Vec<usize> = (0..jobs.len()).collect();
    order.sort_by_key(|i| jobs[*i].stage);
    for &i in &order {
        let before = jobs[i].after.iter().filter_map(|a| index(a)).max_by(|a, b| best[*a].0.cmp(&best[*b].0).then(b.cmp(a)));
        let start = before.map_or(0, |b| best[b].0);
        best[i] = (start.saturating_add(u64::from(jobs[i].spent())), before);
    }
    let Some(mut at) = (0..jobs.len()).max_by(|a, b| best[*a].0.cmp(&best[*b].0).then(b.cmp(a))) else { return Vec::new() };
    let mut path = vec![at];
    while let Some(b) = best[at].1 {
        path.push(b);
        at = b;
    }
    path.reverse();
    path
}

/// Lays the jobs out: one column per stage, a folded stage as one node, edges between what waits
/// and what it waits on.
pub fn layout(jobs: &[Job], folded: &[usize], path: &[usize]) -> Layout {
    let n = stages(jobs);
    let mut nodes = Vec::new();
    let mut rows = 0usize;
    for stage in 0..n {
        let x = stage as f32 * COL_W;
        let members: Vec<usize> = (0..jobs.len()).filter(|i| jobs[*i].stage == stage).collect();
        if folded.contains(&stage) && !members.is_empty() {
            let worst = members.iter().map(|i| jobs[*i].outcome).min().unwrap_or(Outcome::Skipped);
            nodes.push(Placed { node: Node::Stage { stage, jobs: members.len(), worst }, rect: [x, HEAD_H, NODE_W, NODE_H] });
            rows = rows.max(1);
        } else {
            for (row, i) in members.iter().enumerate() {
                nodes.push(Placed { node: Node::Job(*i), rect: [x, HEAD_H + row as f32 * ROW_H, NODE_W, NODE_H] });
            }
            rows = rows.max(members.len());
        }
    }
    // Where a job is drawn: its own node, or its folded stage's.
    let at = |i: usize| {
        nodes.iter().position(|p| match p.node {
            Node::Job(j) => j == i,
            Node::Stage { stage, .. } => stage == jobs[i].stage,
        })
    };
    // Edges by the nodes they join, so a folded stage is joined once.
    let mut joins: Vec<(usize, usize, bool)> = Vec::new();
    for (i, job) in jobs.iter().enumerate() {
        for name in job.after {
            let Some(from) = jobs.iter().position(|j| j.name == *name) else { continue };
            let (Some(a), Some(b)) = (at(from), at(i)) else { continue };
            if a == b {
                continue;
            }
            let on = path.contains(&from) && path.contains(&i);
            match joins.iter_mut().find(|e| e.0 == a && e.1 == b) {
                // It is on the path if any edge it stands for is.
                Some(e) => e.2 |= on,
                None => joins.push((a, b, on)),
            }
        }
    }
    let edges = joins
        .into_iter()
        .map(|(a, b, on)| {
            let (ra, rb) = (nodes[a].rect, nodes[b].rect);
            ([ra[0] + ra[2], ra[1] + ra[3] / 2.0], [rb[0], rb[1] + rb[3] / 2.0], on)
        })
        .collect();
    let w = if n == 0 { 0.0 } else { (n - 1) as f32 * COL_W + NODE_W };
    let h = HEAD_H + rows.saturating_sub(1) as f32 * ROW_H + NODE_H;
    Layout { nodes, edges, size: [w, h] }
}

/// The camera: zoom, and where the graph's top-left sits in the viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub zoom: f32,
    pub pan: [f32; 2],
}

impl Default for Camera {
    fn default() -> Self {
        Camera { zoom: 1.0, pan: [16.0, 8.0] }
    }
}

impl Camera {
    /// Zooms by `factor` about `point` in the viewport, so what is under the pointer stays there.
    #[must_use]
    pub fn zoom_at(self, factor: f32, point: [f32; 2]) -> Camera {
        let zoom = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        let k = zoom / self.zoom;
        let pan = [point[0] - (point[0] - self.pan[0]) * k, point[1] - (point[1] - self.pan[1]) * k];
        Camera { zoom, pan }
    }

    /// Moves the graph by `d` points.
    #[must_use]
    pub fn pan_by(self, d: [f32; 2]) -> Camera {
        Camera { pan: [self.pan[0] + d[0], self.pan[1] + d[1]], ..self }
    }

    /// The whole graph in a viewport of `view` points, with a margin, never above zoom 1.
    pub fn fit(size: [f32; 2], view: [f32; 2]) -> Camera {
        const M: f32 = 16.0;
        let room = [(view[0] - 2.0 * M).max(1.0), (view[1] - 2.0 * M).max(1.0)];
        let zoom = (room[0] / size[0].max(1.0)).min(room[1] / size[1].max(1.0)).clamp(ZOOM_MIN, 1.0);
        Camera { zoom, pan: [M, M / 2.0] }
    }
}

/// The page's question: what is red, what runs, what was reused. "#412: 2 red, 1 running, 3 reused."
pub fn question(change: u32, jobs: &[Job]) -> String {
    let count = |f: fn(Outcome) -> bool| jobs.iter().filter(|j| f(j.outcome)).count();
    let (red, running, reused) = (count(Outcome::red), count(|o| o == Outcome::Running), count(|o| o == Outcome::Reused));
    if red == 0 && running == 0 {
        return format!("#{change}: every job passed, {reused} reused.");
    }
    format!("#{change}: {red} red, {running} running, {reused} reused.")
}

#[cfg(test)]
mod tests {
    use super::*;

    const JOBS: &[Job] = &[
        Job { name: "plan", stage: 0, after: &[], outcome: Outcome::Passed, secs: 1 },
        Job { name: "build", stage: 1, after: &["plan"], outcome: Outcome::Reused, secs: 70 },
        Job { name: "docs", stage: 1, after: &["plan"], outcome: Outcome::Skipped, secs: 20 },
        Job { name: "lint", stage: 2, after: &["build"], outcome: Outcome::Failed, secs: 38 },
        Job { name: "e2e", stage: 2, after: &["build"], outcome: Outcome::Running, secs: 160 },
    ];

    #[test]
    fn the_slowest_path_adds_the_most_seconds() {
        assert_eq!(slowest(JOBS), [0, 1, 4]);
        assert_eq!(JOBS[1].spent(), 0, "reused: no machine time");
        assert_eq!(slowest(&[]), Vec::<usize>::new());
    }

    #[test]
    fn stages_are_columns_and_edges_join_what_waits_to_what_it_waits_on() {
        let l = layout(JOBS, &[], &slowest(JOBS));
        assert_eq!(l.nodes.len(), 5);
        assert_eq!(l.nodes[3].rect, [2.0 * COL_W, HEAD_H, NODE_W, NODE_H]);
        assert_eq!(l.edges.len(), 4);
        assert_eq!(l.edges.iter().filter(|e| e.2).count(), 2, "plan to build, build to e2e");
        assert_eq!(l.size, [2.0 * COL_W + NODE_W, HEAD_H + ROW_H + NODE_H]);
    }

    #[test]
    fn a_folded_stage_is_one_node_with_its_worst_outcome() {
        let l = layout(JOBS, &[2], &[]);
        assert_eq!(l.nodes.len(), 4);
        assert_eq!(l.nodes[3].node, Node::Stage { stage: 2, jobs: 2, worst: Outcome::Failed });
        assert_eq!(l.edges.len(), 3, "build joins the folded stage once");
        let l = layout(JOBS, &[2], &slowest(JOBS));
        assert_eq!(l.edges.iter().filter(|e| e.2).count(), 2, "the folded stage keeps the path through e2e");
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer_and_stays_in_range() {
        let c = Camera { zoom: 1.0, pan: [0.0, 0.0] };
        let z = c.zoom_at(2.0, [100.0, 50.0]);
        assert_eq!(z, Camera { zoom: 2.0, pan: [-100.0, -50.0] });
        // The graph point under the pointer is the same before and after.
        let under = |c: Camera| [(100.0 - c.pan[0]) / c.zoom, (50.0 - c.pan[1]) / c.zoom];
        assert_eq!(under(c), under(z));
        assert_eq!(z.zoom_at(4.0, [0.0, 0.0]).zoom, ZOOM_MAX);
        assert_eq!(c.zoom_at(0.1, [0.0, 0.0]).zoom, ZOOM_MIN);
        assert_eq!(c.pan_by([5.0, -3.0]).pan, [5.0, -3.0]);
        assert_eq!(Camera::fit([1000.0, 100.0], [532.0, 400.0]).zoom, 0.5);
        assert_eq!(Camera::fit([100.0, 100.0], [800.0, 400.0]).zoom, 1.0);
    }

    #[test]
    fn the_question_counts_red_running_and_reused() {
        assert_eq!(question(412, JOBS), "#412: 1 red, 1 running, 1 reused.");
        let green = [Job { outcome: Outcome::Reused, ..JOBS[1] }];
        assert_eq!(question(7, &green), "#7: every job passed, 1 reused.");
    }
}
