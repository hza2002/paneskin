"""Packaged resources and bounded frame work for the explicit builder."""

from collections import deque
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from operator import call


@contextmanager
def frame_jobs(workers=4):
    """Bound both running and queued frames, and surface errors in submission order."""
    if workers == 1:
        yield call
        return
    pending = deque()
    with ThreadPoolExecutor(max_workers=workers) as pool:

        def submit(function, *args, **kwargs):
            pending.append(pool.submit(function, *args, **kwargs))
            if len(pending) == workers:
                pending.popleft().result()

        yield submit
        for job in pending:
            job.result()
