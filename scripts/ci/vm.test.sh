#!/usr/bin/env bash
# Tests for the VM pool without a VM or GitHub: whose runs vm.py trusts, what `serve` does step by
# step, that ci.yml asks for the labels vm.py registers, and the check inside the VM.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/vm-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

python3 -I - "$here/vm.py" <<'E'
import copy
import importlib.util
import re
import sys
import types
import unittest
from pathlib import Path

path = Path(sys.argv.pop(1))
spec = importlib.util.spec_from_file_location("vm", path)
vm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(vm)
vm.log = lambda message: None
REPO, ME = "home/repo", "me"


def a_run(number=1, **changes):
    run = {
        "id": number, "run_attempt": 1, "status": "queued", "conclusion": None, "head_branch": "topic",
        "event": "pull_request", "path": vm.WORKFLOW,
        "repository": {"full_name": REPO}, "head_repository": {"full_name": REPO},
        "actor": {"login": ME}, "triggering_actor": {"login": ME},
    }
    return run | changes


class FakeGitHub:
    repo = REPO

    def __init__(self):
        self.all, self.hosted, self.made, self.forgotten, self.head = [], set(), [], [], "a" * 40
        self.broken, self.waits = False, ["fmt", "lint", "test"]

    def runs(self):
        return copy.deepcopy(self.all)

    def run(self, run_id):
        return next(run for run in self.all if run["id"] == run_id)

    def jobs(self, run):
        return [
            {"status": "queued", "labels": ["ubuntu-latest"] if run["id"] in self.hosted else [vm.label(run, job)]}
            for job in self.waits
        ]

    def runner(self, run, job):
        if self.broken and job == "test":
            raise RuntimeError("no")
        self.made.append(vm.label(run, job))
        return f"config-{job}"

    def forget(self, run_id=None, jobs=vm.JOBS):
        self.forgotten.append(run_id if jobs == vm.JOBS else (run_id, jobs))

    def main(self):
        return self.head


class FakeLima:
    def __init__(self):
        self.booted, self.alive, self.started, self.at = 0, set(), {}, "a" * 12

    def commit(self):
        return self.at

    def build(self, commit, fresh):
        self.at = commit[:12]

    def boot(self):
        self.booted += 1
        self.alive.add(f"vm{self.booted}")
        return f"vm{self.booted}"

    def start_jobs(self, name, configs):
        self.started[name] = self.started.get(name, {}) | configs

    def delete(self, name):
        self.alive.remove(name)


class Trusted(unittest.TestCase):
    def test_only_my_pull_request_from_my_branch(self):
        self.assertTrue(vm.trusted(a_run(), REPO, ME))
        self.assertTrue(vm.trusted(a_run(path=vm.WORKFLOW + "@refs/pull/1/merge"), REPO, ME))
        for changes in (
            {"event": "push"},
            {"event": "pull_request_target"},
            {"path": ".github/workflows/other.yml"},
            {"repository": {"full_name": "someone/repo"}},
            {"head_repository": {"full_name": "someone/repo"}},
            {"head_repository": None},  # The fork was deleted.
            {"actor": {"login": "someone"}},
            {"triggering_actor": {"login": "someone"}},
        ):
            self.assertFalse(vm.trusted(a_run(**changes), REPO, ME), changes)


class Serve(unittest.TestCase):
    def setUp(self):
        self.github, self.lima = FakeGitHub(), FakeLima()
        self.pool = vm.Pool(self.github, self.lima, ME, lambda work: work())
        self.pool.step()

    def test_a_run_gets_its_own_vm_and_the_vm_goes_with_it(self):
        self.github.all = [a_run()]
        self.pool.step()
        self.assertEqual(list(self.lima.started), ["vm1"])
        self.assertEqual(list(self.lima.started["vm1"]), ["fmt", "lint", "test"])
        self.assertEqual(self.lima.alive, {"vm1", "vm2"})
        self.pool.step()
        self.assertEqual(len(self.github.made), 3)
        # `ci` waits for the others, so its runner comes when it does, in the same VM.
        self.github.waits = ["ci"]
        self.pool.step()
        self.assertEqual(self.github.made[3:], ["vm-1-1-ci"])
        self.assertIn("ci", self.lima.started["vm1"])
        self.github.all[0] |= {"status": "completed", "conclusion": "success"}
        self.pool.step()
        self.assertEqual(self.lima.alive, {"vm2"})
        self.assertEqual(self.github.forgotten, [1])

    def test_no_runner_for_a_run_that_is_not_trusted(self):
        self.github.all = [a_run(head_repository={"full_name": "someone/repo"})]
        self.pool.step()
        self.assertEqual((self.github.made, self.lima.started), ([], {}))

    def test_no_runner_for_a_run_on_githubs_machines(self):
        self.github.all, self.github.hosted = [a_run()], {1}
        self.pool.step()
        self.assertEqual(self.github.made, [])

    def test_a_run_started_again_gets_a_new_vm(self):
        self.github.all = [a_run()]
        self.pool.step()
        self.github.all[0]["run_attempt"] = 2
        self.pool.step()
        self.assertEqual(list(self.lima.started), ["vm1", "vm2"])
        self.assertIn("vm-1-2-test", self.github.made)
        self.assertNotIn("vm1", self.lima.alive)

    def test_at_most_max_runs_at_once(self):
        self.github.all = [a_run(number) for number in range(1, 5)]
        for _ in range(4):
            self.pool.step()
        self.assertEqual(len(self.pool.busy), vm.MAX_RUNS)
        self.assertEqual(len(self.lima.alive), vm.MAX_RUNS + 1)

    def test_a_failure_to_register_leaves_no_vm_behind(self):
        self.github.all, self.github.broken = [a_run()], True
        self.pool.step()
        self.assertEqual(self.pool.busy, {})
        self.assertEqual(self.lima.alive, {"vm2"})
        self.assertEqual(self.github.forgotten, [1])
        self.github.broken = False
        self.pool.step()
        self.assertEqual(list(self.lima.started), ["vm2"])

    def test_a_failure_spares_the_jobs_that_already_run(self):
        self.github.all, self.github.waits = [a_run()], ["lint"]
        self.pool.step()
        self.github.waits, self.github.broken = ["test"], True
        self.pool.step()
        self.assertIn("vm1", self.lima.alive)
        self.assertEqual(self.github.forgotten, [(1, ["test"])])
        self.github.broken = False
        self.pool.step()
        self.assertEqual(list(self.lima.started["vm1"]), ["lint", "test"])

    def test_a_run_that_never_works_is_given_up(self):
        self.github.all, self.github.broken = [a_run()], True
        for _ in range(vm.TRIES + 2):
            self.pool.step()
        self.assertEqual(self.lima.booted, vm.TRIES + 1)
        self.github.all.append(a_run(2))
        self.github.broken = False
        self.pool.step()
        self.assertEqual(list(self.pool.busy), [2])

    def test_a_run_without_an_end_gives_its_vm_back(self):
        self.github.all = [a_run()]
        self.pool.step(now=0)
        self.pool.step(now=vm.RUN_SECONDS + 1)
        self.pool.step(now=vm.RUN_SECONDS + 2)
        self.assertEqual((self.pool.busy, self.lima.alive), ({}, {"vm2"}))

    def test_the_base_follows_main_and_the_spare_follows_the_base(self):
        self.github.head = "b" * 40
        self.pool.step(now=vm.REFRESH_SECONDS - 1)
        self.assertEqual(self.lima.at, "a" * 12)
        self.pool.step(now=vm.REFRESH_SECONDS)
        self.assertEqual(self.lima.at, "b" * 12)
        self.pool.step(now=vm.REFRESH_SECONDS + 1)
        self.assertEqual(self.lima.alive, {"vm2"})


class Machines(unittest.TestCase):
    """The Lima class, on a `limactl` that records what it is asked."""

    def setUp(self):
        self.lima, self.calls, self.listed = vm.Lima(REPO, ME), [], []

        def ctl(*args, **_):
            self.calls.append(args[0])
            if args[0] == "start":
                raise RuntimeError("no boot")
            return types.SimpleNamespace(stdout="\n".join(self.listed))

        self.lima.ctl, self.lima.base = ctl, lambda: "ci-repo-base-" + "a" * 12
        self.lima.delete = lambda name: self.calls.append(("delete", name))

    def test_a_clone_that_does_not_boot_is_deleted(self):
        with self.assertRaises(RuntimeError):
            self.lima.boot()
        self.assertEqual(self.calls[:2], ["clone", "start"])
        self.assertEqual(self.calls[2][0], "delete")

    def test_clear_leaves_the_base_and_other_projects(self):
        self.listed = ["ci-repo-base-" + "a" * 12, "ci-repo-base-" + "b" * 12, "ci-repo-job-1-2", "ci-repo-two-job-1-2", "other"]
        self.lima.clear()
        self.assertEqual(self.calls[1:], [("delete", "ci-repo-base-" + "b" * 12), ("delete", "ci-repo-job-1-2")])


class Workflow(unittest.TestCase):
    def test_ci_yml_asks_for_the_labels_that_vm_py_registers(self):
        text = (path.parents[2] / vm.WORKFLOW).read_text()
        self.assertEqual(
            re.findall(r"format\('vm-\{0\}-\{1\}-(\w+)', github\.run_id, github\.run_attempt\)", text), list(vm.JOBS)
        )
        # Every job that can reach the pool has the whole condition.
        guard = (
            "vars.LINUX_VM_POOL && vars.LINUX_VM_POOL == github.event.pull_request.user.login"
            " && vars.LINUX_VM_POOL == github.actor && vars.LINUX_VM_POOL == github.triggering_actor"
            " && github.event.pull_request.head.repo.full_name == github.repository && format("
        )
        self.assertEqual(text.count(guard), len(vm.JOBS))
        self.assertEqual(text.count("LINUX_VM_POOL"), 4 * len(vm.JOBS))


unittest.main(argv=["vm.py"], verbosity=0)
E

# What provision.sh writes into the VM: the hook, and what starts the runners.
awk '/\/job-started.sh <<H$/ { on = 1; next } on && /^H$/ { exit } on' "$here/../../ci/vm/provision.sh" >"$tmp/body"
[[ -s "$tmp/body" ]] || fail "no job-started.sh in provision.sh"
{ echo 'repo=home/repo login=me; cat <<H'; cat "$tmp/body"; echo H; } >"$tmp/write"
grep -q 'kill -KILL -1;' "$tmp/body" || fail "job-started.sh must kill the runners: a failed hook doesn't stop a job"
bash "$tmp/write" | sed "s|/usr/bin/jq|$(command -v jq)|; s/kill -KILL -1/echo killed/" >"$tmp/job-started.sh"
event() { printf '{"repository":{"full_name":"home/repo"},"sender":{"login":"%s"},"pull_request":{"user":{"login":"%s"},"head":{"repo":{"full_name":"%s"}}}}' "$@" >"$tmp/event"; }
started() { GITHUB_EVENT_PATH="$tmp/event" bash "$tmp/job-started.sh" >"$tmp/out"; }
event me me home/repo
started || fail "job-started refused the owner's pull request"
for who in "me me someone/repo" "me someone home/repo" "someone me home/repo" push; do
  read -r -a args <<<"$who"
  if [[ $who == push ]]; then echo '{"ref":"refs/heads/main"}' >"$tmp/event"; else event "${args[@]}"; fi
  if started; then fail "job-started let through: $who"; fi
  grep -q '^::error' "$tmp/out" || fail "job-started gave no reason"
  grep -qx killed "$tmp/out" || fail "job-started didn't kill the runners: $who"
done

# start-jobs gives a runner the tools' PATH and a hook that the runner accepts: it takes .sh, not a bare name.
awk "/\/start-jobs <<'H'\$/ { on = 1; next } on && /^H\$/ { exit } on" "$here/../../ci/vm/provision.sh" |
  sed "s|/home/runner|$tmp/home|g; s/setsid //" >"$tmp/start-jobs"
mkdir -p "$tmp/home/lint"
# shellcheck disable=SC2016 # Expands when the fake runner runs.
printf '#!/bin/bash\necho "$ACTIONS_RUNNER_HOOK_JOB_STARTED $2 $PATH" >"%s"\n' "$tmp/ran.new" >"$tmp/home/lint/run.sh"
echo "mv '$tmp/ran.new' '$tmp/ran'" >>"$tmp/home/lint/run.sh"
chmod +x "$tmp/home/lint/run.sh"
echo "lint a-config" | bash "$tmp/start-jobs"
for _ in $(seq 100); do [[ -e "$tmp/ran" ]] && break; sleep 0.05; done
read -r hook config path <"$tmp/ran"
[[ $hook == /usr/local/lib/ci-vm/job-started.sh && $config == a-config ]] || fail "start-jobs: $hook $config"
grep -qF "cat >$hook <<H" "$here/../../ci/vm/provision.sh" || fail "provision.sh doesn't write $hook"
[[ $path == "$tmp/home/.cargo/bin:$tmp/home/.local/bin:"* ]] || fail "start-jobs: PATH is $path"

# The pins are the VM's: nothing to install. A changed pin installs once.
mkdir -p "$tmp/repo/scripts/ci" "$tmp/repo/ci"
cp "$here/vm-tools.sh" "$tmp/repo/scripts/ci/"
touch "$tmp/repo/rust-toolchain.toml" "$tmp/repo/ci/tools.txt" "$tmp/repo/ci/tools.sha256"
printf '#!/bin/sh\necho "$@" >>"%s/installs"\n' "$tmp" >"$tmp/repo/scripts/cloud-env-setup.sh"
chmod +x "$tmp/repo/scripts/cloud-env-setup.sh"
if command -v flock >/dev/null && command -v sha256sum >/dev/null; then
  tools() { VM_TOOLS_STAMP="$tmp/stamp" "$tmp/repo/scripts/ci/vm-tools.sh" "$@"; }
  tools --stamp && tools
  [[ ! -e "$tmp/installs" ]] || fail "vm-tools installed pins the VM has"
  echo new >"$tmp/repo/ci/tools.txt"
  tools && tools
  [[ "$(cat "$tmp/installs")" == "--strict --no-warm" ]] || fail "vm-tools: a changed pin should install once"
else
  echo "vm-tools.sh: skipped (needs flock and sha256sum)"
fi
echo "vm.py: ok"
