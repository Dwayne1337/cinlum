//! Command-line control client for Cinlum's opt-in agent bridge.
//!
//! The desktop application must be built with the debug-bridge feature and
//! launched with VELORRA_DEBUG_DIR set. This client never starts the app.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

const ACTIONS: &[&str] = &[
    "activate",
    "admin",
    "apply_library_update",
    "audio_fixture",
    "back",
    "clear_queue",
    "click",
    "close_modal",
    "close_video",
    "deep_link",
    "detail",
    "discover",
    "downloads",
    "drag",
    "explore",
    "fixture_disconnect",
    "fixture_hold_profile_switch",
    "fixture_queue_next",
    "fixture_reject_profile_switch",
    "fixture_server",
    "fixture_switch_profile",
    "fixture_watchlist",
    "flush",
    "fullscreen",
    "hide",
    "home",
    "key",
    "library",
    "library_letter",
    "library_test_refresh_failure",
    "library_test_update",
    "live_tv",
    "mini_player",
    "move",
    "open_modal",
    "ping",
    "play",
    "play_queued",
    "player_action",
    "player_controls",
    "playlists",
    "quit",
    "refresh_library",
    "remove_queued",
    "resize",
    "scroll",
    "scroll_library",
    "scroll_settings",
    "search",
    "secondary_click",
    "seek",
    "settings",
    "show",
    "state",
    "switch_media",
    "theme",
    "type",
    "watch_together",
    "watchlist",
    "wt_configure",
    "wt_create",
    "wt_end",
    "wt_join",
    "wt_leave",
];
const PLAYER_ACTIONS: &[&str] = &[
    "cycle_audio",
    "cycle_subtitles",
    "fullscreen",
    "mute",
    "next_chapter",
    "next_episode",
    "pip",
    "play_pause",
    "previous_chapter",
    "previous_episode",
    "screenshot",
    "seek_backward",
    "seek_forward",
    "skip_marker",
    "speed_down",
    "speed_up",
    "volume_down",
    "volume_up",
    "zoom_in",
    "zoom_out",
    "zoom_reset",
];

fn usage() -> &'static str {
    r#"Usage: cinlumctl [--dir PATH] [--timeout MS] [--compact] COMMAND
  commands              List bridge and player commands as JSON (offline)
  NAME [JSON|-]         Send a bridge command, e.g. state or resize '{"width":960,"height":540}'
  action NAME [JSON|-]  Send a raw bridge action, including extensions
  player NAME           Run a player action, e.g. player pip or player seek_forward

JSON must be an object. Use - to read it from stdin. --dir defaults to VELORRA_DEBUG_DIR."#
}

fn fail(message: impl std::fmt::Display) -> ! {
    eprintln!("cinlumctl: {message}");
    eprintln!("\n{}", usage());
    process::exit(2);
}

fn next_argument(args: &mut impl Iterator<Item = String>, option: &str) -> String {
    args.next()
        .unwrap_or_else(|| fail(format!("missing value for {option}")))
}

fn debug_dir(explicit: Option<PathBuf>) -> PathBuf {
    explicit
        .or_else(|| env::var_os("VELORRA_DEBUG_DIR").map(PathBuf::from))
        .unwrap_or_else(|| fail("set VELORRA_DEBUG_DIR or pass --dir PATH"))
}

fn write_json_atomic(path: &Path, value: &Value) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let temporary = path.with_extension(format!("tmp-{}", process::id()));
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    fs::rename(temporary, path)
}

fn command_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!("{}-{nanos}", process::id())
}

fn send_command(dir: &Path, mut command: Value, timeout: Duration) -> Result<Value, String> {
    let id = command_id();
    command
        .as_object_mut()
        .ok_or_else(|| "command must be a JSON object".to_string())?
        .insert("id".into(), Value::String(id.clone()));
    let command_path = dir.join("command.json");
    let response_path = dir.join("response.json");
    let started = Instant::now();
    write_json_atomic(&command_path, &command)
        .map_err(|error| format!("could not write {}: {error}", command_path.display()))?;

    while started.elapsed() < timeout {
        if let Ok(raw) = fs::read_to_string(&response_path)
            && let Ok(response) = serde_json::from_str::<Value>(&raw)
            && response.get("id").and_then(Value::as_str) == Some(id.as_str())
        {
            if response.get("ok").and_then(Value::as_bool) == Some(true) {
                return Ok(response.get("result").cloned().unwrap_or(Value::Null));
            }
            return Err(response
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("bridge command failed")
                .to_string());
        }
        thread::sleep(POLL_INTERVAL);
    }
    Err(format!(
        "timed out after {} ms waiting for Cinlum at {}",
        timeout.as_millis(),
        dir.display()
    ))
}

fn print_value(value: &Value, pretty: bool) {
    let output = if pretty {
        serde_json::to_string_pretty(value)
    } else {
        serde_json::to_string(value)
    }
    .expect("JSON values are serializable");
    println!("{output}");
}

fn request(command: &str, args: &[String]) -> Result<Value, String> {
    let (name, args) = match command {
        "player" => {
            let [name] = args else {
                return Err("player requires exactly one NAME".into());
            };
            if !PLAYER_ACTIONS.contains(&name.as_str()) {
                return Err(format!("unknown player action {name}"));
            }
            return Ok(json!({"action":"player_action", "name":name}));
        }
        "action" => {
            let (name, args) = args.split_first().ok_or("action requires a NAME")?;
            (name.as_str(), args)
        }
        name if ACTIONS.contains(&name) => (name, args),
        _ => return Err(format!("unknown command {command}")),
    };
    let mut object: Map<String, Value> = match args {
        [] => Map::new(),
        [raw] if raw == "-" => serde_json::from_reader(io::stdin().lock())
            .map_err(|e| format!("invalid JSON object on stdin: {e}"))?,
        [raw] => serde_json::from_str(raw).map_err(|e| format!("invalid JSON object: {e}"))?,
        _ => return Err("expected at most one JSON object".into()),
    };
    if object.contains_key("action") || object.contains_key("id") {
        return Err("action and id are reserved bridge fields".into());
    }
    object.insert("action".into(), Value::String(name.into()));
    Ok(Value::Object(object))
}

fn main() {
    let mut args = env::args().skip(1);
    let mut dir = None;
    let mut timeout = DEFAULT_TIMEOUT;
    let mut pretty = true;
    let mut command = None;
    let mut positional = Vec::new();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dir" => dir = Some(PathBuf::from(next_argument(&mut args, "--dir"))),
            "--timeout" => {
                let milliseconds: u64 = next_argument(&mut args, "--timeout")
                    .parse()
                    .unwrap_or_else(|_| fail("--timeout must be integer milliseconds"));
                timeout = Duration::from_millis(milliseconds.max(1));
            }
            "--compact" => pretty = false,
            "-h" | "--help" => {
                println!("{}", usage());
                return;
            }
            value if command.is_none() => command = Some(value.to_string()),
            value => positional.push(value.to_string()),
        }
    }
    let command = command.unwrap_or_else(|| fail("missing command"));
    if command == "commands" && positional.is_empty() {
        print_value(&json!({"actions":ACTIONS, "player":PLAYER_ACTIONS}), pretty);
        return;
    }
    let request = request(&command, &positional).unwrap_or_else(|e| fail(e));
    let dir = debug_dir(dir);
    match send_command(&dir, request, timeout) {
        Ok(result) => print_value(&result, pretty),
        Err(error) => {
            eprintln!("cinlumctl: {error}");
            process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_commands_map_to_bridge_requests() {
        for &name in ACTIONS {
            assert_eq!(
                request(name, &[]).unwrap(),
                request("action", &[name.into()]).unwrap()
            );
        }
        for &name in PLAYER_ACTIONS {
            assert_eq!(
                request("player", &[name.into()]).unwrap(),
                json!({"action":"player_action","name":name})
            );
        }
        for binding in cinlum_core::default_hotkeys() {
            assert!(PLAYER_ACTIONS.contains(&binding.action.as_str()));
        }
    }

    #[test]
    fn payloads_preserve_types_and_reject_invalid_requests() {
        let data = json!({"server":{"is_owned":true,"urls":[]}, "count":2});
        let mut expected = data.clone();
        expected["action"] = json!("fixture_server");
        assert_eq!(
            request("fixture_server", &[data.to_string()]).unwrap(),
            expected
        );
        for bad in ["[]", "false", "{", r#"{"id":1}"#, r#"{"action":"quit"}"#] {
            assert!(request("home", &[bad.into()]).is_err());
        }
        assert!(request("player", &["typo".into()]).is_err());
        assert!(request("player", &["pip".into(), "extra".into()]).is_err());
        assert!(request("action", &[]).is_err());
    }
}
