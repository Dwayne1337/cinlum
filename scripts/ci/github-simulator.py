#!/usr/bin/env python3
"""Create an isolated device using an installed Apple runtime; print only its UDID."""

import json
import subprocess
import sys
import uuid


def select_runtime(runtimes, platform):
    candidates = [
        runtime for runtime in runtimes
        if runtime.get("isAvailable") and runtime.get("identifier", "").startswith(
            "com.apple.CoreSimulator.SimRuntime." + platform + "-"
        )
    ]
    if not candidates:
        raise ValueError(f"No installed {platform} Simulator runtime is available")
    # Xcode can list a single-model runtime ahead of the general release
    # with the same version. Prefer the latter for the iPhone and iPad jobs.
    return max(candidates, key=lambda value: (
        tuple(int(n) for n in value["version"].split(".")),
        len(value.get("supportedDeviceTypes", [])),
    ))


def select_device_type(device_types, runtime, family):
    preferred = {
        "iPhone": ["iPhone 16", "iPhone 17", "iPhone 15"],
        "iPad": ["iPad (10th generation)", "iPad (A16)", "iPad Air 11-inch (M2)"],
        "AppleTV": ["Apple TV 4K (3rd generation)", "Apple TV 4K (4th generation)"],
    }
    if family not in preferred:
        raise ValueError(f"Unknown Simulator family: {family}")
    supported = {device["identifier"] for device in runtime.get("supportedDeviceTypes", [])}
    choices = [device for device in device_types if not supported or device["identifier"] in supported]
    for name in preferred[family]:
        for device in choices:
            if device["name"] == name:
                return device
    prefix = "Apple TV" if family == "AppleTV" else family
    for device in choices:
        if device["name"].startswith(prefix):
            return device
    raise ValueError(f"No {family} device type supports {runtime['name']}")


def main(argv):
    if len(argv) != 2 or (argv[0], argv[1]) not in {
        ("iOS", "iPhone"), ("iOS", "iPad"), ("tvOS", "AppleTV")
    }:
        raise ValueError("Usage: github-simulator.py iOS iPhone|iPad, or tvOS AppleTV")
    platform, family = argv
    inventory = json.loads(subprocess.check_output(["xcrun", "simctl", "list", "--json"]))
    runtime = select_runtime(inventory["runtimes"], platform)
    device = select_device_type(inventory["devicetypes"], runtime, family)
    print(f"Creating {device['name']} on {runtime['name']}", file=sys.stderr)
    udid = subprocess.check_output([
        "xcrun", "simctl", "create", f"Cinlum CI {family} {uuid.uuid4()}",
        device["identifier"], runtime["identifier"],
    ], text=True, encoding="utf-8").strip()
    uuid.UUID(udid)
    print(udid)


if __name__ == "__main__":
    try:
        main(sys.argv[1:])
    except (ValueError, KeyError) as error:
        raise SystemExit(str(error)) from error
