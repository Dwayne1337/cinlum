#!/usr/bin/env python3
"""Audit exact resolved Maven versions against OSV, without build credentials."""

import json
from pathlib import Path
import sys
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[2]
ENDPOINT = "https://api.osv.dev/v1/querybatch"


def coordinates(inventory):
    packages = inventory.get("packages")
    if inventory.get("format_version") != 1 or not isinstance(packages, list) or not packages:
        raise ValueError("Android dependency inventory is missing or has an unsupported format")
    queries = []
    identifiers = []
    for package in packages:
        fields = [package.get(key) for key in ("group", "name", "version")]
        if not all(isinstance(value, str) and value.strip() for value in fields):
            raise ValueError("Android dependency inventory contains an incomplete Maven coordinate")
        group, name, version = fields
        identifier = ":".join(fields)
        if package.get("id") != identifier or identifier in identifiers:
            raise ValueError("Android dependency inventory contains a mismatched or duplicate coordinate")
        identifiers.append(identifier)
        queries.append({"package": {"ecosystem": "Maven", "name": f"{group}:{name}"}, "version": version})
    return identifiers, queries


def request_batch(queries):
    request = urllib.request.Request(
        ENDPOINT,
        data=json.dumps({"queries": queries}).encode(),
        headers={"Content-Type": "application/json", "User-Agent": "Cinlum dependency audit"},
        method="POST",
    )
    for attempt in range(3):
        try:
            with urllib.request.urlopen(request, timeout=45) as response:
                body = response.read(8 * 1024 * 1024 + 1)
                if len(body) > 8 * 1024 * 1024:
                    raise ValueError("OSV returned an unexpectedly large response")
                return json.loads(body)
        except (urllib.error.URLError, TimeoutError) as error:
            if isinstance(error, urllib.error.HTTPError) and error.code not in (429, 500, 502, 503, 504):
                raise
            if attempt == 2:
                raise
            time.sleep(2 ** (attempt + 1))
    raise RuntimeError("OSV request did not complete")


def audit(inventory, query=request_batch):
    identifiers, queries = coordinates(inventory)
    findings = {identifier: set() for identifier in identifiers}
    pending = list(enumerate(queries))
    seen_pages = set()
    while pending:
        batch, pending = pending[:100], pending[100:]
        response = query([item[1] for item in batch])
        results = response.get("results") if isinstance(response, dict) else None
        if not isinstance(results, list) or len(results) != len(batch):
            raise ValueError("OSV did not return one result for every requested Maven version")
        for (index, original), result in zip(batch, results):
            if not isinstance(result, dict) or set(result) - {"vulns", "next_page_token"}:
                raise ValueError("OSV returned an invalid package result")
            vulnerabilities = result.get("vulns", [])
            if not isinstance(vulnerabilities, list):
                raise ValueError("OSV returned an invalid advisory list")
            for vulnerability in vulnerabilities:
                identifier = vulnerability.get("id") if isinstance(vulnerability, dict) else None
                if not isinstance(identifier, str) or not identifier:
                    raise ValueError("OSV returned an advisory without an identifier")
                findings[identifiers[index]].add(identifier)
            token = result.get("next_page_token")
            if token is not None and not isinstance(token, str):
                raise ValueError("OSV returned invalid pagination token")
            if token:
                if (index, token) in seen_pages:
                    raise ValueError("OSV returned invalid or repeated pagination")
                seen_pages.add((index, token))
                pending.append((index, {**original, "page_token": token}))
    return findings


def main():
    inventory = json.loads((ROOT / "licenses/android-dependencies.json").read_text(encoding="utf-8"))
    findings = audit(inventory)
    affected = {coordinate: ids for coordinate, ids in findings.items() if ids}
    for coordinate, identifiers in sorted(affected.items()):
        print(f"Vulnerable dependency: {coordinate}")
        for identifier in sorted(identifiers):
            print(f"  {identifier}: https://osv.dev/vulnerability/{identifier}")
    if affected:
        raise SystemExit(f"Android vulnerability audit failed for {len(affected)} resolved dependencies")
    print(f"OSV found no known vulnerabilities in {len(findings)} exact resolved Maven versions.")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, OSError, urllib.error.URLError) as error:
        raise SystemExit(f"Android vulnerability audit could not complete: {error}") from error
