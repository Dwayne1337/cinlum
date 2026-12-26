#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.."

out="$PWD/target/media-ci"
mkdir -p "$out"
{
  ffmpeg -version
  mpv --version
  rustc --version
} > "$out/toolchain.txt"

# These tests synthesize clips/subtitles locally; server-dependent tests stay separate.
tests=(
  app::stall_test::stalled_open_can_be_replaced_before_the_first_request_finishes
  mpv::native_render_tests::idle_callbacks_skip_readback_but_resize_and_invalidation_redraw
  mpv::native_render_tests::external_subtitles_are_selected_after_initial_load_and_media_replacement
  mpv::transition_tests::replaces_media_without_recreating_renderer_or_retaining_previous_start_offset
  mpv::transition_tests::redirected_audio_uses_only_the_destination_request_options
  mpv::transition_tests::stop_silences_audio_even_while_another_owner_keeps_the_player_alive
)
for test_name in "${tests[@]}"; do
  log="$out/${test_name##*::}.log"
  # Match the workspace feature set from the preceding test build while
  # selecting just the desktop harness and the exact ignored fixture.
  cargo test --workspace --bin cinlum --locked --profile ci "$test_name" -- \
    --ignored --exact --test-threads=1 --nocapture --color never 2>&1 | tee "$log"
  python3 - "$log" <<'PY'
from pathlib import Path
import re
import sys

text = Path(sys.argv[1]).read_text()
if not re.search(r"^test result: ok\. 1 passed; 0 failed;", text, re.MULTILINE):
    raise SystemExit("The expected native playback test did not execute successfully")
PY
done
