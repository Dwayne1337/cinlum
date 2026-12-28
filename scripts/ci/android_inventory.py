"""Validate the exact Maven inventory shared by dependency submission and OSV."""

import re

MAVEN_PART = re.compile(r"[A-Za-z0-9_][A-Za-z0-9._-]{0,255}\Z")
MAVEN_VERSION = re.compile(r"[A-Za-z0-9][A-Za-z0-9._+~-]{0,255}\Z")


def coordinate_parts(identifier):
    if not isinstance(identifier, str):
        raise ValueError("Maven coordinates must be strings")
    fields = identifier.split(":")
    if (len(fields) != 3 or not all(MAVEN_PART.fullmatch(value) for value in fields[:2])
            or not MAVEN_VERSION.fullmatch(fields[2]) or fields[2].endswith("+")
            or fields[2] in {"latest.release", "latest.integration"}):
        raise ValueError(f"Invalid or unresolved Maven coordinate: {identifier!r}")
    return fields


def inventory_packages(inventory):
    if (not isinstance(inventory, dict) or type(inventory.get("format_version")) is not int
            or inventory["format_version"] != 1 or not isinstance(inventory.get("packages"), list)
            or not inventory["packages"]):
        raise ValueError("Android dependency inventory is missing or has an unsupported format")
    seen = set()
    for package in inventory["packages"]:
        if not isinstance(package, dict):
            raise ValueError("Android dependency inventory contains an invalid package")
        fields = [package.get(key) for key in ("group", "name", "version")]
        if not all(isinstance(value, str) for value in fields):
            raise ValueError("Android dependency inventory contains incomplete coordinates")
        identifier = ":".join(fields)
        coordinate_parts(identifier)
        if package.get("id") != identifier or identifier in seen:
            raise ValueError("Android dependency inventory contains mismatched or duplicate coordinates")
        seen.add(identifier)
        yield identifier, fields, package
