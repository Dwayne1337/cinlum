#!/usr/bin/env bash
# Shared by the desktop packager and its fast fixture tests. Bash 3.2 compatible.

CINLUM_BUILD_SUPPORT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

verify_no_debug_bridge() {
    # The helper returns 0 only for a clean binary. Preserve all failures,
    # including a missing interpreter; these are not grep's exit semantics.
    python3 "$CINLUM_BUILD_SUPPORT_DIR/verify-no-debug-bridge.py" "$1"
}

# Invoke normally, never as an if/&&/|| condition: Bash disables errexit within
# functions used as conditions. The subshell preserves both failures and the
# caller's traps. Timings are emitted to the job log without host-specific paths.
cinlum_phase() (
    set -e
    phase_name="$1"
    phase_start=$SECONDS
    shift
    # Leave stdout available for commands returning a value to the caller.
    printf 'BENCH_PHASE_BEGIN %s\n' "$phase_name" >&2 || true
    trap 'phase_status=$?; printf "BENCH_PHASE_END %s seconds=%s status=%s\n" "$phase_name" "$((SECONDS - phase_start))" "$phase_status" >&2 || true; exit "$phase_status"' EXIT
    "$@"
)

cinlum_icon_cache_valid() {
    local icon="$1" checksum="$2" expected actual
    [[ -s "$icon" && -r "$checksum" ]] || return 1
    IFS= read -r expected < "$checksum" || return 1
    [[ "$expected" =~ ^[0-9a-f]{64}$ ]] || return 1
    actual="$(shasum -a 256 "$icon")" || return 1
    [[ "${actual%% *}" == "$expected" ]]
}

cinlum_macos_icon() (
    set -e
    local source="$1" destination="$2" cache="$3"
    local sips_tool iconutil_tool recipe source_hash tool_hash os_build key
    local cached_icon cached_checksum size double_size output_hash
    if [[ ! -f "$source" || ! -s "$source" ]] || ! command -v sips >/dev/null || ! command -v iconutil >/dev/null; then
        if [[ "${4:-}" == "--allow-missing" ]]; then
            echo "BENCH_ICON_CACHE skipped (source or macOS icon tools unavailable)"
            return 0
        fi
        echo "ERROR: AppIcon.icns requires $source, sips and iconutil." >&2
        return 1
    fi

    sips_tool="$(command -v sips)"
    iconutil_tool="$(command -v iconutil)"
    mkdir -p "$cache"
    # Keep trap state in this private subshell: Bash 3.2 unwinds function locals
    # before an EXIT trap runs after an errexit failure.
    stage="$(mktemp -d "$cache/.icon-tmp.XXXXXX")"
    trap 'icon_status=$?; rm -rf -- "$stage" || true; exit "$icon_status"' EXIT
    # Hash and convert the same private snapshot, even if the source is edited.
    cp "$source" "$stage/source.png"
    # Bump this recipe when conversion options or the representation set change.
    recipe='cinlum-icon-v1;sips-z;16,32,128,256,512;1x,2x;iconutil-icns'
    source_hash="$(shasum -a 256 "$stage/source.png")"
    source_hash="${source_hash%% *}"
    tool_hash="$(shasum -a 256 "$sips_tool" "$iconutil_tool")"
    os_build="$(sw_vers -buildVersion)"
    key="$(printf '%s\n' "$recipe" "$source_hash" "$tool_hash" "$os_build" | shasum -a 256)"
    key="${key%% *}"
    cached_icon="$cache/$key.icns"
    cached_checksum="$cache/$key.sha256"
    if cinlum_icon_cache_valid "$cached_icon" "$cached_checksum"; then
        echo "BENCH_ICON_CACHE hit key=$key"
        cp "$cached_icon" "$destination"
        return 0
    fi

    echo "BENCH_ICON_CACHE miss key=$key"
    mkdir "$stage/AppIcon.iconset"
    for size in 16 32 128 256 512; do
        "$sips_tool" -z "$size" "$size" "$stage/source.png" \
            --out "$stage/AppIcon.iconset/icon_${size}x${size}.png" >/dev/null
        double_size=$((size * 2))
        "$sips_tool" -z "$double_size" "$double_size" "$stage/source.png" \
            --out "$stage/AppIcon.iconset/icon_${size}x${size}@2x.png" >/dev/null
    done
    "$iconutil_tool" -c icns "$stage/AppIcon.iconset" -o "$stage/AppIcon.icns"
    [[ -s "$stage/AppIcon.icns" ]] || {
        echo "ERROR: Icon conversion did not produce an icon." >&2
        exit 1
    }
    output_hash="$(shasum -a 256 "$stage/AppIcon.icns")"
    printf '%s\n' "${output_hash%% *}" > "$stage/AppIcon.sha256"
    cp "$stage/AppIcon.icns" "$destination"
    # Each file is published atomically on this filesystem; publish the checksum
    # last. An interrupted or concurrent update is a cache miss, never a partial icon.
    mv -f "$stage/AppIcon.icns" "$cached_icon"
    mv -f "$stage/AppIcon.sha256" "$cached_checksum"
)
