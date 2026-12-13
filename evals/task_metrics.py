"""Paired, task-clustered summaries for the executable benchmark."""

import random
import statistics


def matched_rows(rows, reference_arm, compared_arm):
    reference = {}
    comparison = {}
    for row in rows:
        arm = row["arm"]
        if arm not in (reference_arm, compared_arm):
            continue
        cohort = reference if arm == reference_arm else comparison
        key = row["task"], row["block"]
        if key in cohort:
            raise ValueError(f"duplicate measured attempt for {key} in {arm}")
        cohort[key] = row
    return [(reference[key], comparison[key])
            for key in sorted(reference.keys() & comparison.keys())]


def all_attempt_time(rows):
    passes = sum(row["scripted_pass"] for row in rows)
    return sum(row["wall_ms"] for row in rows) / passes if passes else None


def difference(pairs):
    reference, comparison = list(zip(*pairs))
    pass_delta = (sum(row["scripted_pass"] for row in comparison)
                  - sum(row["scripted_pass"] for row in reference)) / len(pairs)
    reference_time = all_attempt_time(reference)
    compared_time = all_attempt_time(comparison)
    return pass_delta, (compared_time / reference_time
                        if reference_time and compared_time is not None else None)


def bootstrap(clusters, seed):
    """Resample whole tasks, preserving matched blocks and failed attempts."""
    if len(clusters) < 5 or min(map(len, clusters)) < 5:
        return None
    generator = random.Random(seed)
    estimates = [[], []]
    for _ in range(1000):
        chosen = generator.choices(clusters, k=len(clusters))
        score = difference([pair for task in chosen for pair in task])
        for values, estimate in zip(estimates, score):
            if estimate is not None:
                values.append(estimate)
    intervals = {}
    fields = "scripted_pass_delta", "wall_time_per_scripted_pass_ratio"
    for field, values in zip(fields, estimates):
        if len(values) == 1000:
            bounds = statistics.quantiles(values, n=40, method="inclusive")
            intervals[field] = [round(bounds[0], 5), round(bounds[-1], 5)]
        else:
            intervals[field] = None
    return intervals


def paired_summary(rows, seed):
    comparisons = [
        ("native", "baseline"), ("native", "candidate"),
        ("baseline", "candidate"), ("native", "targeted"),
        ("rtk", "candidate"), ("tokf", "candidate"),
        ("candidate", "streaming"), ("passthrough", "streaming"),
    ]
    summary = []
    for reference, candidate in comparisons:
        pairs = matched_rows(rows, reference, candidate)
        if not pairs:
            continue
        grouped = {}
        for pair in pairs:
            grouped.setdefault(pair[0]["task"], []).append(pair)
        pass_delta, time_ratio = difference(pairs)
        tasks = []
        for task, task_pairs in grouped.items():
            left, right = list(zip(*task_pairs))
            arrival_deltas = [
                after["first_evidence_ms"] - before["first_evidence_ms"]
                for before_row, after_row in task_pairs
                for before, after in zip(before_row["calls"], after_row["calls"])
                if before["first_evidence_ms"] is not None
                and after["first_evidence_ms"] is not None
            ]
            tasks.append({
                "task": task, "blocks": len(task_pairs),
                "reference_passes": sum(row["scripted_pass"] for row in left),
                "compared_passes": sum(row["scripted_pass"] for row in right),
                "complete_first_view_delta": sum(
                    int(b["first_view_evidence"] == b["expected_evidence"])
                    - int(a["first_view_evidence"] == a["expected_evidence"])
                    for a, b in task_pairs
                ),
                "median_projected_bytes_delta": statistics.median(
                    b["projected_bytes"] - a["projected_bytes"] for a, b in task_pairs
                ),
                "median_first_evidence_ms_delta": statistics.median(arrival_deltas)
                if arrival_deltas else None,
            })
        summary.append({
            "reference": reference, "compared": candidate, "pairs": len(pairs),
            "task_count": len(grouped), "tasks": tasks,
            "scripted_pass_delta": round(pass_delta, 5),
            "wall_time_per_scripted_pass_ratio": round(time_ratio, 5)
            if time_ratio is not None else None,
            "exploratory_task_cluster_interval_95": bootstrap(list(grouped.values()), seed),
            "observed_provider_cost_per_solve_ratio": None,
        })
    return summary
