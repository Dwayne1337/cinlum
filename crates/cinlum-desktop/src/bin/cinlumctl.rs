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

fn usage() -> &'static str {
    "Usage:\n  cinlumctl [--dir PATH] [--timeout MS] ping\n  cinlumctl [--dir PATH] [--timeout MS] state\n  cinlumctl [--dir PATH] [--timeout MS] action NAME [JSON]\n  cinlumctl [--dir PATH] [--timeout MS] player NAME\n  cinlumctl [--dir PATH] [--timeout MS] quit\n\nJSON for action must be an object. Examples:\n  cinlumctl ping\n  cinlumctl state\n  cinlumctl action home\n  cinlumctl player pip\n  cinlumctl player seek_forward"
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

fn parse_action_payload(raw: Option<String>) -> Value {
    let Some(raw) = raw else {
        return Value::Object(Map::new());
    };
    serde_json::from_str(&raw).unwrap_or_else(|error| fail(format!("invalid action JSON: {error}")))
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
    let dir = debug_dir(dir);
    let request = match command.as_str() {
        "ping" => json!({"action":"ping"}),
        "state" => json!({"action":"state"}),
        "quit" => json!({"action":"quit"}),
        "player" => {
            let name = positional
                .first()
                .unwrap_or_else(|| fail("player requires a NAME"));
            json!({"action":"player_action", "name": name})
        }
        "action" => {
            let name = positional
                .first()
                .unwrap_or_else(|| fail("action requires a NAME"));
            let payload = parse_action_payload(positional.get(1).cloned());
            let mut object = payload
                .as_object()
                .cloned()
                .unwrap_or_else(|| fail("action JSON must be an object"));
            object.insert("action".into(), Value::String(name.clone()));
            Value::Object(object)
        }
        other => fail(format!("unknown command {other}")),
    };
    match send_command(&dir, request, timeout) {
        Ok(result) => print_value(&result, pretty),
        Err(error) => {
            eprintln!("cinlumctl: {error}");
            process::exit(1);
        }
    }
}
