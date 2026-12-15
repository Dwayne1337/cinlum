"""Check the interpreter before running repository tooling."""
import sys
import tarfile


def require_python() -> None:
    if sys.version_info < (3, 11) or not callable(getattr(tarfile, "data_filter", None)):
        raise ValueError("Repository tools require Python 3.11+ with tarfile extraction filters "
                         "(CPython 3.11.4+ or a build with the backport)")


if __name__ == "__main__":
    try:
        require_python()
    except ValueError as error:
        sys.exit(str(error))
