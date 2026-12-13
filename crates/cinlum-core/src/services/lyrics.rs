use crate::models::LyricsLine;
use regex::Regex;

/// Parses both synced LRC lyrics (`[mm:ss.xx] Line`) and plain text lyrics.
pub fn parse_lyrics(input: &str) -> Vec<LyricsLine> {
    parse_for_codec(input, "lrc")
}

pub fn parse_for_codec(input: &str, codec: &str) -> Vec<LyricsLine> {
    if codec.eq_ignore_ascii_case("txt") {
        return input
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|text| LyricsLine {
                timestamp_ms: None,
                text: text.into(),
            })
            .collect();
    }
    let re = Regex::new(r"^\[([0-9]{1,2}):([0-9]{2})(?:\.([0-9]{1,3}))?\]\s*(.*)$").unwrap();
    let mut lines = Vec::new();
    for raw_line in input.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(caps) = re.captures(trimmed) {
            let mins: i64 = caps[1].parse().unwrap_or(0);
            let secs: i64 = caps[2].parse().unwrap_or(0);
            let frac_ms: i64 = caps
                .get(3)
                .map(|m| {
                    let s = m.as_str();
                    match s.len() {
                        1 => s.parse::<i64>().unwrap_or(0) * 100,
                        2 => s.parse::<i64>().unwrap_or(0) * 10,
                        _ => s.parse::<i64>().unwrap_or(0),
                    }
                })
                .unwrap_or(0);
            let text = caps[4].trim().to_string();
            lines.push(LyricsLine {
                timestamp_ms: Some((mins * 60 + secs) * 1000 + frac_ms),
                text,
            });
        } else if !trimmed.starts_with('[') {
            lines.push(LyricsLine {
                timestamp_ms: None,
                text: trimmed.to_string(),
            });
        }
    }
    lines
}

#[test]
fn lyrics_preserve_unicode_plain_sections_and_scale_fractions() {
    let lines =
        parse_lyrics("[ar:Artist]\n[00:00.1] α\n[00:00.12] β\n[00:00.123] γ\n[00:00.١٢] text");
    assert_eq!(
        lines
            .iter()
            .map(|line| line.timestamp_ms.unwrap())
            .collect::<Vec<_>>(),
        [100, 120, 123]
    );
    assert_eq!(lines[2].text, "γ");
    assert_eq!(
        parse_for_codec("[Chorus] Sing along", "txt")[0].text,
        "[Chorus] Sing along"
    );
}
