#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../apps/android"
if [[ -z "${ANDROID_HOME:-}" && ! -d "${ANDROID_SDK_ROOT:-}" && ! -f local.properties ]]; then
    case "$(uname -s)" in
        Darwin) export ANDROID_HOME="$HOME/Library/Android/sdk" ;;
        Linux) export ANDROID_HOME="$HOME/Android/Sdk" ;;
    esac
fi
exec ./gradlew :app:assembleDebug "$@"
