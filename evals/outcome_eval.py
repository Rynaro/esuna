#!/usr/bin/env python3
"""Grade recorded task outcomes from an evaluator-held answer key."""

from __future__ import annotations

import argparse
from collections import defaultdict
from dataclasses import dataclass
import hashlib
import itertools
import json
import math
from pathlib import Path
import random
import re
import statistics


STATUSES = ("completed", "failed", "timeout", "aborted")
USAGE_KEYS = ("uncached_input", "cache_read", "cache_write", "output")
ANSWER_FIELDS = {
    "jest": ("suite", "test", "expected", "received", "location"),
    "search": ("path", "line", "text"),
}
IDENTITY_FIELDS = {"jest": ("suite", "test", "location"), "search": ("path", "line")}
COST = "cost_usd_micros"
ELAPSED = "elapsed_ms"
SHA256 = re.compile(r"[a-f0-9]{64}")
LOCATION = re.compile(r".+:[1-9][0-9]*:[1-9][0-9]*")
BOOTSTRAP_DRAWS = 1000


def require(condition, message):
    if not condition:
        raise ValueError(message)


def fields(value, required, context, optional=()):
    require(isinstance(value, dict), f"{context} must be an object")
    missing = set(required) - value.keys()
    extra = value.keys() - set(required) - set(optional)
    require(not missing and not extra,
            f"{context} has unexpected fields {sorted(extra)} or missing fields {sorted(missing)}")


def integer(value, minimum=0, maximum=10**15):
    return type(value) is int and minimum <= value <= maximum


def nonempty(value):
    return isinstance(value, str) and bool(value.strip())


def string_list(value):
    return isinstance(value, list) and bool(value) and all(nonempty(item) for item in value)


def unique_names(value):
    return string_list(value) and len(set(value)) == len(value)


def valid_digest(value):
    return isinstance(value, str) and SHA256.fullmatch(value) is not None


def require_schema(value, context):
    require(type(value["schema"]) is int and value["schema"] == 1,
            f"{context} schema must be 1")


def normalized_answer(kind, answer):
    """Keep facts associated by suite/test/frame or path/line, with exact values."""
    require(isinstance(answer, list) and bool(answer), "answer must contain evidence groups")
    groups = {}
    for group in answer:
        fields(group, ANSWER_FIELDS[kind], f"{kind} evidence group")
        identity = tuple(group[field] for field in IDENTITY_FIELDS[kind])
        if kind == "jest":
            require(nonempty(group["suite"]) and nonempty(group["test"])
                    and nonempty(group["location"]) and LOCATION.fullmatch(group["location"]),
                    "Jest evidence needs suite, test and path:line:column")
            for label in ("expected", "received"):
                value = group[label]
                require(isinstance(value, list) and bool(value)
                        and all(isinstance(line, str) for line in value),
                        f"Jest evidence needs exact {label} lines")
        else:
            require(nonempty(group["path"]) and integer(group["line"], 1)
                    and isinstance(group["text"], str),
                    "search evidence needs path, positive line number and exact text")
        require(identity not in groups, "duplicate evidence group")
        groups[identity] = group
    return groups


def verify_answer(kind, key, answer):
    try:
        return key == normalized_answer(kind, answer)
    except ValueError:
        return False


def task_arms(plan, task):
    return task.get("arms", list(plan["arms"]))


def shuffled_arms(plan, task, cache, block):
    salt = json.dumps([plan["seed"], task["id"], cache, block], ensure_ascii=True)
    order = sorted(task_arms(plan, task))
    random.Random(int.from_bytes(hashlib.sha256(salt.encode()).digest(), "big")).shuffle(order)
    return order


def arm_order(plan, task, cache, block):
    """Return the predeclared arm order for a task ID and matched block."""
    return shuffled_arms(plan, next(case for case in plan["tasks"] if case["id"] == task),
                         cache, block)


def validate_plan(plan, oracle_digest):
    fields(plan, ("schema", "evidence", "candidate", "arms", "runtime", "caches", "blocks",
                  "max_retries", "seed", "tasks"), "plan", ("confirmatory",))
    require_schema(plan, "plan")
    evidence = plan["evidence"]
    require(evidence in ("scripted", "synthetic", "host"), "unknown evidence source")
    arms = plan["arms"]
    require(isinstance(arms, dict) and len(arms) >= 2
            and all(nonempty(name) and nonempty(pin) for name, pin in arms.items()),
            "plan needs named arms with version and settings pins")
    require(nonempty(plan["candidate"]) and plan["candidate"] in arms,
            "candidate must name a planned arm")
    require(unique_names(plan["caches"]), "cache strata must be distinct names")
    require(integer(plan["blocks"], 1, 1000), "blocks must be an integer from 1 to 1000")
    require(integer(plan["max_retries"], 0, 20), "max_retries must be an integer from 0 to 20")
    require(integer(plan["seed"], 0, 2**64 - 1), "seed must be an unsigned 64-bit integer")

    runtime = plan["runtime"]
    fields(runtime, ("host", "model", "effort"), "runtime", ("display_limit",))
    require(nonempty(runtime["host"]), "runtime must pin the host")
    for key in ("model", "effort", "display_limit"):
        require(runtime.get(key) is None or nonempty(runtime[key]), f"invalid runtime {key}")
    if evidence == "host":
        require(all(nonempty(runtime.get(key)) for key in ("model", "effort", "display_limit")),
                "host evidence requires model, effort and display limit pins")
        confirm = plan.get("confirmatory")
        fields(confirm, ("min_tasks", "min_blocks", "oracle_sha256", "spend_cap_usd_micros"),
               "confirmatory plan")
        require(integer(confirm["min_tasks"], 20, 10_000)
                and integer(confirm["min_blocks"], 5, 1000),
                "confirmatory plan needs at least 20 distinct tasks and five blocks")
        require(confirm["oracle_sha256"] == oracle_digest,
                "oracle does not match the confirmatory plan pin")
        require(integer(confirm["spend_cap_usd_micros"], 1), "invalid confirmatory spend cap")
    else:
        require("confirmatory" not in plan, "confirmatory settings require host evidence")
        if evidence == "scripted":
            require(runtime["model"] is None and runtime["effort"] is None,
                    "scripted plans must omit model and effort measurements")

    tasks = plan["tasks"]
    require(isinstance(tasks, list) and bool(tasks), "plan needs at least one task")
    by_id = {}
    fixtures = set()
    for task in tasks:
        fields(task, ("id", "workflow", "kind"), "task", ("arms", "fixture_sha256"))
        require(nonempty(task["id"]) and task["id"] not in by_id and nonempty(task["workflow"]),
                "task IDs must be unique and tasks must name a workflow")
        require(isinstance(task["kind"], str) and task["kind"] in ANSWER_FIELDS,
                "task kind must be jest or search")
        selected = task_arms(plan, task)
        require(unique_names(selected) and len(selected) >= 2
                and plan["candidate"] in selected and set(selected) <= arms.keys(),
                f"task {task['id']} needs candidate and supported comparator arms")
        fixture = task.get("fixture_sha256")
        if evidence == "host" or fixture is not None:
            require(valid_digest(fixture), f"task {task['id']} needs a valid fixture_sha256")
        if evidence == "host":
            require(fixture not in fixtures, "duplicate host task fixture_sha256")
            fixtures.add(fixture)
        by_id[task["id"]] = task
    return by_id


def sum_known(values):
    values = list(values)
    return sum(values) if values and all(value is not None for value in values) else None


def divide(value, denominator):
    return value / denominator if value is not None and denominator else None


def ratio(value, reference):
    return divide(value, reference)


@dataclass(frozen=True)
class Slot:
    outcomes: list
    elapsed_ms: float
    cost_usd_micros: int | None
    model_turns: int | None
    tool_calls: int | None
    usage: dict

    @property
    def attempts(self):
        return len(self.outcomes)

    @property
    def solved(self):
        return self.outcomes[-1]["verified"]

    @property
    def first_attempt_solved(self):
        return self.outcomes[0]["verified"]

    @property
    def telemetry_complete(self):
        return (self.model_turns is not None and self.tool_calls is not None
                and all(value is not None for value in self.usage.values()))


def validate_attempt(attempt, evidence):
    fields(attempt, ("status", "answer", ELAPSED, "tool_calls", "model_turns", COST),
           "attempt", ("source_sha256", "usage"))
    status = attempt["status"]
    require(status in STATUSES, "invalid attempt status")
    require(status == "completed" or attempt["answer"] is None,
            "failed, timed out or aborted attempts must have null answers")
    elapsed = attempt[ELAPSED]
    require(type(elapsed) in (float, int) and 0 <= elapsed <= 10**15,
            "elapsed_ms must be finite and nonnegative")
    for key in ("tool_calls", "model_turns", COST):
        require(attempt[key] is None or integer(attempt[key]),
                f"{key} must be a nonnegative integer or null")
    if evidence == "host" or "source_sha256" in attempt:
        require(valid_digest(attempt.get("source_sha256")), "invalid or missing attempt source_sha256")
    usage = attempt.get("usage")
    if usage is not None:
        fields(usage, USAGE_KEYS, "usage")
        for key, value in usage.items():
            require(value is None or integer(value), f"invalid usage count for {key}")
    if evidence == "scripted":
        require(attempt["model_turns"] is None and attempt[COST] is None and usage is None,
                "scripted attempts cannot include provider cost, usage or model turns")


def grade_slot(attempts, plan, task, key, sources):
    require(isinstance(attempts, list) and 1 <= len(attempts) <= 1 + plan["max_retries"],
            "attempt count is outside the planned retry limit")
    outcomes = []
    for attempt in attempts:
        validate_attempt(attempt, plan["evidence"])
        require(not outcomes or not outcomes[-1]["verified"],
                "a retry was submitted after a verified solve")
        source = attempt.get("source_sha256")
        if plan["evidence"] == "host":
            require(source not in sources, "duplicate host attempt source_sha256")
            sources.add(source)
        verified = (attempt["status"] == "completed"
                    and verify_answer(task["kind"], key, attempt["answer"]))
        outcomes.append({"status": attempt["status"], "verified": verified,
                         "source_sha256": source})
    return Slot(
        outcomes, sum(attempt[ELAPSED] for attempt in attempts),
        sum_known(attempt[COST] for attempt in attempts),
        sum_known(attempt["model_turns"] for attempt in attempts),
        sum_known(attempt["tool_calls"] for attempt in attempts),
        {name: sum_known((attempt.get("usage") or {}).get(name) for attempt in attempts)
         for name in USAGE_KEYS},
    )


def summarize(entries, planned):
    count = len(entries)
    attempts = sum(entry.attempts for entry in entries)
    solves = sum(entry.solved for entry in entries)
    elapsed = sum_known(entry.elapsed_ms for entry in entries)
    cost = sum_known(entry.cost_usd_micros for entry in entries)
    return {
        "planned_slots": planned, "recorded_slots": count, "attempts": attempts,
        "retries": attempts - count, "failed_attempts": attempts - solves, "solves": solves,
        "first_attempt_solves": sum(entry.first_attempt_solved for entry in entries),
        "tool_calls": sum_known(entry.tool_calls for entry in entries),
        "model_turns": sum_known(entry.model_turns for entry in entries),
        "usage": {name: sum_known(entry.usage[name] for entry in entries) for name in USAGE_KEYS},
        ELAPSED: elapsed, COST: cost,
        "elapsed_ms_per_solve": divide(elapsed, solves) if count == planned else None,
        "cost_usd_micros_per_solve": divide(cost, solves) if count == planned else None,
    }


def task_cluster(pairs):
    references, candidates = zip(*pairs)
    return (
        len(pairs), sum(ref.solved for ref in references), sum(cand.solved for cand in candidates),
        sum(ref.elapsed_ms for ref in references), sum(cand.elapsed_ms for cand in candidates),
        sum_known(ref.cost_usd_micros for ref in references),
        sum_known(cand.cost_usd_micros for cand in candidates),
    )


def contrast(clusters):
    totals = [sum_known(column) for column in zip(*clusters)]
    pairs, ref_solves, cand_solves, ref_ms, cand_ms, ref_cost, cand_cost = totals
    return (
        divide(cand_solves - ref_solves, pairs),
        ratio(divide(cand_ms, cand_solves), divide(ref_ms, ref_solves)),
        ratio(divide(cand_cost, cand_solves), divide(ref_cost, ref_solves)),
    )


METRICS = ("success_delta", "elapsed_per_solve_ratio", "cost_per_solve_ratio")


def adverse_cluster_upper(adverse, count):
    """Clopper-Pearson upper limit with a 2.5% binomial tail."""
    if adverse == count:
        return 1.0
    log_tail = math.log(0.025)
    if adverse == 0:
        return -math.expm1(log_tail / count)

    def cdf_above_tail(probability):
        log_failure = math.log1p(-probability)
        log_odds = math.log(probability) - log_failure
        # Sum the binomial masses in log space to preserve sparse tail values.
        log_mass = log_sum = count * log_failure
        for seen in range(1, adverse + 1):
            if log_sum > log_tail:
                return True
            log_mass += math.log((count - seen + 1) / seen) + log_odds
            larger, smaller = max(log_sum, log_mass), min(log_sum, log_mass)
            log_sum = larger + math.log1p(math.exp(smaller - larger))
        return log_sum > log_tail

    low, high = 0.0, 1.0
    for _ in range(54):
        middle = (low + high) / 2
        if low == middle or high == middle:
            break
        if cdf_above_tail(middle):
            low = middle
        else:
            high = middle
    return high


def confidence_intervals(clusters, seed):
    rng = random.Random(seed)
    values = [[], [], []]
    for _ in range(BOOTSTRAP_DRAWS):
        scores = contrast(rng.choices(clusters, k=len(clusters)))
        for metric, value in zip(values, scores):
            metric.append(value)
    intervals = {}
    for name, draws in zip(METRICS, values):
        if any(value is None for value in draws):
            intervals[name] = None
            continue
        quantiles = statistics.quantiles(draws, n=40, method="inclusive")
        intervals[name] = [quantiles[0], quantiles[-1]]

    # Each task delta is at least -1 when adverse and nonnegative otherwise.
    # Equal predeclared block counts give each task the same weight.
    adverse = sum(cand < ref for _, ref, cand, *_ in clusters)
    quality = intervals["success_delta"]
    quality[0] = min(quality[0], -adverse_cluster_upper(adverse, len(clusters)))
    return intervals


def decision(intervals, protected):
    if protected is False:
        return "failed", "thresholds_not_met", ["protected_checks_failed"]
    if protected is None:
        return "inconclusive", "inconclusive", ["protected_checks_missing"]
    if intervals["success_delta"][0] <= -0.05:
        label = "failed" if intervals["success_delta"][1] <= -0.05 else "inconclusive"
        verdict = "thresholds_not_met" if label == "failed" else "inconclusive"
        return label, verdict, ["success_noninferiority_not_established"]
    elapsed = intervals["elapsed_per_solve_ratio"]
    cost = intervals["cost_per_solve_ratio"]
    if elapsed is None or cost is None:
        return "passed", "inconclusive", ["undefined_economic_or_time_ratio"]
    if (cost[1] <= 0.95 and elapsed[1] <= 1.05) or (elapsed[1] <= 0.90 and cost[1] <= 1.05):
        return "passed", "advantage_in_sample", []
    if cost[1] <= 1.05 and elapsed[1] <= 1.05:
        return "passed", "parity_in_sample", []
    if cost[0] > 1.05 or elapsed[0] > 1.05:
        return "passed", "thresholds_not_met", ["time_or_cost_bound_exceeds_threshold"]
    return "passed", "inconclusive", ["time_or_cost_bound_exceeds_threshold"]


def comparisons(plan, tasks, slots, protected, spending):
    candidate = plan["candidate"]
    planned = defaultdict(list)
    for task in tasks.values():
        for arm in task_arms(plan, task):
            if arm != candidate:
                planned[task["workflow"], arm].append(task["id"])

    results = []
    for ((workflow, reference), ids), cache in itertools.product(sorted(planned.items()),
                                                                  plan["caches"]):
        clusters = []
        missing = 0
        unknown_telemetry = False
        for task in ids:
            pairs = []
            for block in range(plan["blocks"]):
                left = slots.get((task, cache, block, reference))
                right = slots.get((task, cache, block, candidate))
                if left is None or right is None:
                    missing += 1
                else:
                    pairs.append((left, right))
                    unknown_telemetry |= not (left.telemetry_complete and right.telemetry_complete)
            if pairs:
                clusters.append(task_cluster(pairs))
        point = dict(zip(METRICS, contrast(clusters))) if not missing else None
        intervals = None
        reasons = []
        if missing:
            reasons.append("missing_slots")
        if plan["evidence"] != "host":
            reasons.append("non_host_evidence")
        else:
            design = plan["confirmatory"]
            if len(ids) < design["min_tasks"]:
                reasons.append("insufficient_tasks")
            if plan["blocks"] < design["min_blocks"]:
                reasons.append("insufficient_blocks")
        quality, verdict = "inconclusive", "inconclusive"
        if not reasons:
            intervals = confidence_intervals(clusters, plan["seed"])
            quality, verdict, reasons = decision(intervals, protected)
        if plan["evidence"] == "host" and unknown_telemetry:
            reasons.append("telemetry_missing")
            if verdict in ("advantage_in_sample", "parity_in_sample"):
                verdict = "inconclusive"
        if plan["evidence"] == "host" and spending != "within_cap":
            reasons.append("spend_cap_exceeded" if spending == "exceeded" else "spend_unknown")
            if verdict in ("advantage_in_sample", "parity_in_sample"):
                verdict = "inconclusive"
        results.append({
            "workflow": workflow, "cache": cache, "reference": reference, "candidate": candidate,
            "planned_tasks": len(ids), "matched_slots": sum(cluster[0] for cluster in clusters),
            "points": point, "confidence_95": intervals, "quality": quality,
            "interval_method": "exploratory_task_cluster_bootstrap_with_exact_success_lower_bound"
            if intervals else None,
            "decision": verdict, "reasons": reasons,
        })
    return results


def evaluate(plan, oracle, ledger, *, plan_sha256, oracle_sha256):
    require(valid_digest(plan_sha256) and valid_digest(oracle_sha256),
            "plan and oracle must have valid SHA-256 digests")
    tasks = validate_plan(plan, oracle_sha256)
    fields(oracle, ("schema", "answers"), "oracle")
    require_schema(oracle, "oracle")
    require(isinstance(oracle["answers"], dict) and oracle["answers"].keys() == tasks.keys(),
            "oracle must have exactly one answer per planned task")
    keys = {name: normalized_answer(task["kind"], oracle["answers"][name])
            for name, task in tasks.items()}

    fields(ledger, ("schema", "plan_sha256", "oracle_sha256", "records"), "ledger",
           ("protected_checks",))
    require_schema(ledger, "ledger")
    require(ledger["plan_sha256"] == plan_sha256, "ledger does not match the plan digest")
    require(ledger["oracle_sha256"] == oracle_sha256, "ledger does not match the oracle digest")
    require(isinstance(ledger["records"], list), "records must be an array")
    protected = ledger.get("protected_checks")
    if protected is not None:
        fields(protected, ("passed", "sha256"), "protected checks")
        require(type(protected["passed"]) is bool and valid_digest(protected["sha256"]),
                "invalid protected-check evidence")

    planned_order = {
        (name, cache, block, arm): order
        for (name, task), cache, block in itertools.product(tasks.items(), plan["caches"],
                                                             range(plan["blocks"]))
        for order, arm in enumerate(shuffled_arms(plan, task, cache, block))
    }
    slots = {}
    sources = set()
    for record in ledger["records"]:
        fields(record, ("task", "cache", "block", "arm", "attempts"), "record", ("order",))
        require(all(nonempty(record[key]) for key in ("task", "cache", "arm"))
                and integer(record["block"], 0, plan["blocks"] - 1),
                "invalid slot identity")
        slot = (record["task"], record["cache"], record["block"], record["arm"])
        require(slot in planned_order, f"unplanned slot {slot}")
        require(slot not in slots, f"duplicate slot {slot}")
        if plan["evidence"] == "host" or "order" in record:
            require(integer(record.get("order")) and record["order"] == planned_order[slot],
                    f"incorrect or missing arm order for {slot}")
        name = record["task"]
        slots[slot] = grade_slot(record["attempts"], plan, tasks[name], keys[name], sources)

    slots_per_arm = defaultdict(list)
    for task, cache, block, arm in planned_order:
        slots_per_arm[tasks[task]["workflow"], cache, arm].append((task, cache, block, arm))
    summaries = []
    for (workflow, cache, arm), expected in sorted(slots_per_arm.items()):
        summary = summarize([slots[slot] for slot in expected if slot in slots], len(expected))
        summaries.append(dict(summary, workflow=workflow, cache=cache, arm=arm))
    missing = sorted(planned_order.keys() - slots.keys())
    known_spend = sum_known(slot.cost_usd_micros for slot in slots.values())
    spending = None
    if plan["evidence"] == "host":
        cap = plan["confirmatory"]["spend_cap_usd_micros"]
        observed_charges = sum(attempt[COST] or 0 for record in ledger["records"]
                               for attempt in record["attempts"])
        if observed_charges > cap:
            spending = "exceeded"
        elif known_spend is None or missing:
            spending = "unknown"
        else:
            spending = "within_cap"
    return {
        "schema": 1, "evidence": plan["evidence"], "plan_sha256": plan_sha256,
        "oracle_sha256": oracle_sha256, "complete": not missing,
        "cost_basis": {"host": "imported", "synthetic": "synthetic"}.get(plan["evidence"]),
        "missing": [dict(zip(("task", "cache", "block", "arm"), slot)) for slot in missing],
        "runtime": plan["runtime"], "arm_pins": plan["arms"], "spend_status": spending,
        "task_fixture_pins": {name: task["fixture_sha256"] for name, task in tasks.items()
                              if task.get("fixture_sha256") is not None},
        "observed_spend_usd_micros": known_spend if plan["evidence"] == "host" and not missing else None,
        "protected_checks": protected, "arms": summaries,
        "slots": [
            dict(task=task, cache=cache, block=block, arm=arm, solved=slot.solved,
                 attempts=slot.outcomes)
            for (task, cache, block, arm), slot in sorted(slots.items())
        ],
        "comparisons": comparisons(plan, tasks, slots,
                                   protected["passed"] if protected else None, spending),
    }


def load_json(path):
    def pairs(entries):
        result = dict(entries)
        require(len(result) == len(entries), f"{path} has duplicate JSON object fields")
        return result

    def invalid_constant(value):
        raise ValueError(f"{path} contains invalid JSON number {value}")

    raw = path.read_bytes()
    return json.loads(raw, object_pairs_hook=pairs, parse_constant=invalid_constant), hashlib.sha256(
        raw).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for label in ("plan", "oracle", "records"):
        parser.add_argument(label, type=Path)
    parser.add_argument("--output", type=Path, help="write report here instead of stdout")
    args = parser.parse_args()
    try:
        plan, plan_sha = load_json(args.plan)
        oracle, oracle_sha = load_json(args.oracle)
        ledger, _ = load_json(args.records)
        report = evaluate(plan, oracle, ledger, plan_sha256=plan_sha, oracle_sha256=oracle_sha)
        rendered = json.dumps(report, indent=2, allow_nan=False)
        if args.output:
            args.output.write_text(rendered + "\n", encoding="utf-8")
        else:
            print(rendered)
    except (ValueError, OSError) as exc:
        parser.error(str(exc))
    return 0 if report["complete"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
