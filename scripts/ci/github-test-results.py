#!/usr/bin/env python3
"""Fail closed when a native test command produced no tests or reported failures."""

import json
from pathlib import Path
import sys
import xml.etree.ElementTree as ET


def xctest_counts(path):
    summary = json.loads(path.read_text(encoding="utf-8"))
    passed = int(summary.get("passedTests", 0))
    failed = int(summary.get("failedTests", 0))
    # Xcode's summary schema includes these fields across supported runner images.
    total = int(summary.get("totalTestCount", passed + failed))
    if total < 1 or passed < 1 or failed or summary.get("result") not in ("Passed", "Success", None):
        raise ValueError(f"XCTest did not pass: total={total}, passed={passed}, failed={failed}")
    return passed


def ios_launch_timeout(path):
    """Only Xcode failing to launch the app qualifies for a fresh simulator."""
    summary = json.loads(path.read_text(encoding="utf-8"))
    failures = summary.get("testFailures", [])
    if summary.get("result") != "Failed" or summary.get("failedTests") != 1 or len(failures) != 1:
        return False
    failure = failures[0]
    message = failure.get("failureText", "")
    return (failure.get("targetName") == "Cinlum-iOSUITests"
            and message.startswith("Failed to launch <XCUIApplicationImpl:")
            and message.endswith("via Xcode: Timed out while launching application via Xcode."))


def junit_counts(folder):
    total = passed = failures = 0
    for path in folder.rglob("*.xml"):
        root = ET.parse(path).getroot()
        if root.tag not in ("testsuite", "testsuites"):
            continue
        # A device or runner failure can be reported at suite level with no
        # failing testcase. A passing sibling report must not hide it.
        for suite in root.iter():
            if suite.tag not in ("testsuite", "testsuites"):
                continue
            if (any(int(suite.get(key, "0")) != 0 for key in ("errors", "failures"))
                    or suite.find("error") is not None or suite.find("failure") is not None):
                raise ValueError(f"JUnit suite reported a failure in {path}")
        # Count actual cases instead of summing nested suite totals twice.
        for case in root.iter("testcase"):
            total += 1
            if case.find("failure") is not None or case.find("error") is not None:
                failures += 1
            elif case.find("skipped") is None:
                passed += 1
    if total < 1 or passed < 1 or failures:
        raise ValueError(f"JUnit did not pass: total={total}, passed={passed}, failed={failures}")
    return passed


def main(argv):
    if len(argv) != 2 or argv[0] not in ("xctest", "junit", "ios-launch-timeout"):
        raise ValueError("Usage: github-test-results.py xctest summary.json | ios-launch-timeout summary.json | junit results-directory")
    mode, raw_path = argv
    path = Path(raw_path)
    if mode == "ios-launch-timeout":
        if not ios_launch_timeout(path):
            raise SystemExit(1)
        return
    passed = xctest_counts(path) if mode == "xctest" else junit_counts(path)
    print(f"Verified {passed} passing {mode} tests.")


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (ValueError, OSError, ET.ParseError) as error:
        raise SystemExit(str(error)) from error
