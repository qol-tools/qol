#!/usr/bin/env python3

NO_RUNNER_MESSAGE = "was not acquired by Runner"
PASSED_JOB_CONCLUSIONS = {"success", "skipped", "neutral"}


def unstarted_by_github(job: dict, annotations_of) -> bool:
    return (
        job.get("conclusion") == "cancelled"
        and not job.get("steps")
        and not job.get("runner_id")
        and any(NO_RUNNER_MESSAGE in str(note.get("message", "")) for note in annotations_of(job))
    )


def failed_and_ran(jobs: list[dict], annotations_of) -> tuple[list[dict], list[dict]]:
    failed = [job for job in jobs if job.get("conclusion") not in PASSED_JOB_CONCLUSIONS]
    return failed, [job for job in failed if not unstarted_by_github(job, annotations_of)]
