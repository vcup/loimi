"""Run unittest discovery suites in isolated Linux processes, one per module."""

import argparse
import multiprocessing
import os
import sys
import unittest
from multiprocessing.connection import wait
from pathlib import Path


def run_suite(suite, verbose):
    result = unittest.TextTestRunner(verbosity=2 if verbose else 1).run(suite)
    sys.exit(0 if result.wasSuccessful() else 1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("-s", "--start-directory", default="tests")
    parser.add_argument("-p", "--pattern", default="test*.py")
    parser.add_argument("-v", "--verbose", action="store_true")
    parser.add_argument("-j", "--jobs", type=int, default=min(4, os.cpu_count() or 1))
    args = parser.parse_args()
    if args.jobs < 1:
        parser.error("jobs must be positive")

    # Match python -m unittest imports and retain discovery errors and load_tests suites.
    sys.path.insert(0, str(Path.cwd()))
    discovered = unittest.TestLoader().discover(args.start_directory, args.pattern)
    suites = [suite for suite in discovered if suite.countTestCases()]
    if not suites:
        parser.error("no tests discovered")

    # Fork the original suites so dynamic test classes need no serialization.
    context = multiprocessing.get_context("fork")
    running = {}
    failed = False
    print(f"Running {discovered.countTestCases()} tests with up to {args.jobs} workers", flush=True)
    while suites or running:
        while suites and len(running) < args.jobs:
            worker = context.Process(target=run_suite, args=(suites.pop(), args.verbose))
            worker.start()
            running[worker.sentinel] = worker
        for sentinel in wait(running):
            worker = running.pop(sentinel)
            worker.join()
            if worker.exitcode != 0:
                failed = True
            worker.close()
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
