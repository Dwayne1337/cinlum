use crate::models::LyricsLine;
use regex::Regex;

// Limit the expanded result, including repeated timestamps and untimed lines.
// Stop before the first source line that cannot fit in full.
const MAX_CUES: usize = 16_384;
const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;

/// Parses both synced LRC lyrics (`[mm:ss.xx] Line`) and plain text lyrics.
pub fn parse_lyrics(input: &str) -> Vec<LyricsLine> {
    parse_for_codec(input, "lrc")
}

pub fn parse_for_codec(input: &str, codec: &str) -> Vec<LyricsLine> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut remaining = MAX_TEXT_BYTES;
    if codec.eq_ignore_ascii_case("txt") {
        return input
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(MAX_CUES)
            .take_while(|text| {
                let Some(left) = remaining.checked_sub(text.len()) else {
                    return false;
                };
                remaining = left;
                true
            })
            .map(|text| LyricsLine {
                timestamp_ms: None,
                text: text.into(),
            })
            .collect();
    }
    // LRC offsets are file-wide. Positive offsets bring the words forward.
    let offset = input
        .lines()
        .find_map(|line| {
            let (tag, value) = line
                .trim()
                .strip_prefix('[')?
                .strip_suffix(']')?
                .split_once(':')?;
            if !tag.eq_ignore_ascii_case("offset") {
                return None;
            }
            value.trim().parse::<i64>().ok()
        })
        .unwrap_or(0);
    let re = Regex::new(r"^\[([0-9]{1,2}):([0-9]{2})(?:\.([0-9]{1,3}))?\]\s*").unwrap();
    let mut lines = Vec::new();
    'source: for raw_line in input.lines() {
        if lines.len() == MAX_CUES {
            break;
        }
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut text = trimmed;
        let mut timestamps = Vec::new();
        while let Some(caps) = re.captures(text) {
            if timestamps.len() == MAX_CUES - lines.len() {
                break 'source;
            }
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
            timestamps.push((mins * 60 + secs) * 1000 + frac_ms);
            text = &text[caps[0].len()..];
        }
        if timestamps.is_empty() && is_lrc_tag(trimmed) {
            continue;
        }
        let bytes = text.len().saturating_mul(timestamps.len().max(1));
        let Some(left) = remaining.checked_sub(bytes) else {
            break;
        };
        remaining = left;
        if !timestamps.is_empty() {
            lines.extend(timestamps.into_iter().map(|timestamp_ms| LyricsLine {
                timestamp_ms: Some(timestamp_ms.saturating_sub(offset).max(0)),
                text: text.into(),
            }));
        } else {
            lines.push(LyricsLine {
                timestamp_ms: None,
                text: trimmed.to_string(),
            });
        }
    }
    // Keep headings and other plain text in their original slots.
    let mut timed = Vec::new();
    let mut plain = Vec::new();
    for (index, line) in lines.into_iter().enumerate() {
        if line.timestamp_ms.is_some() {
            timed.push(line);
        } else {
            plain.push((index, line));
        }
    }
    timed.sort_by_key(|line| line.timestamp_ms);
    let mut lines = Vec::with_capacity(timed.len() + plain.len());
    let mut timed = timed.into_iter();
    for (index, line) in plain {
        lines.extend(timed.by_ref().take(index - lines.len()));
        lines.push(line);
    }
    lines.extend(timed);
    lines
}

fn is_lrc_tag(line: &str) -> bool {
    let Some((label, suffix)) = line.strip_prefix('[').and_then(|s| s.split_once(']')) else {
        return false;
    };
    let Some((tag, _)) = label.split_once(':') else {
        return false;
    };
    // Malformed time codes should not appear as untimed lines either.
    if tag.parse::<u32>().is_ok() {
        return true;
    }
    suffix.is_empty()
        && matches!(
            tag.trim().to_ascii_lowercase().as_str(),
            "ar" | "al" | "ti" | "au" | "by" | "length" | "offset" | "re" | "tool" | "ve" | "la"
        )
}

#[test]
fn bracketed_lyrics_survive_metadata_filtering() {
    let rows =
        parse_lyrics("[AR:Artist]\n[Chorus]\n[offset:500]\n[00:05] Sing along\n[Voice: harmony]");
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].text, "[Chorus]");
    assert_eq!(rows[0].timestamp_ms, None);
    assert_eq!(rows[1].timestamp_ms, Some(4500));
    assert_eq!(rows[2].text, "[Voice: harmony]");
}

#[test]
fn lyric_text_after_a_metadata_prefix_survives_without_applying_an_offset() {
    let rows = parse_lyrics(
        "[offset:500] Sing along\n[ar:Artist] [Chorus]\n[00:bad] broken\n[00:03] line",
    );
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].text, "[offset:500] Sing along");
    assert_eq!(rows[1].text, "[ar:Artist] [Chorus]");
    assert_eq!(rows[2].timestamp_ms, Some(3000));
}

#[test]
fn repeated_lyric_timestamps_share_text_in_chronological_order() {
    let lines = parse_lyrics("[00:01.00][00:05.00] Refrain\n[00:03.5] Verse");
    let actual: Vec<_> = lines
        .iter()
        .map(|line| (line.timestamp_ms.unwrap(), line.text.as_str()))
        .collect();
    assert_eq!(
        actual,
        [(1000, "Refrain"), (3500, "Verse"), (5000, "Refrain")]
    );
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

#[test]
fn mixed_lyrics_sort_timed_slots_and_strip_only_the_initial_bom() {
    let source = "\u{feff}[00:01][00:10] Refrain\nIntro\n[00:05] Ve\u{feff}rse";
    let lines = parse_lyrics(source);
    assert_eq!(
        lines.iter().map(|l| l.timestamp_ms).collect::<Vec<_>>(),
        [Some(1000), Some(5000), None, Some(10000)]
    );
    assert_eq!(lines[1].text, "Ve\u{feff}rse");
    assert_eq!(lines[2].text, "Intro");
    let plain = parse_for_codec(source, "txt");
    assert_eq!(plain[0].text, "[00:01][00:10] Refrain");
    assert_eq!(plain[1].text, "Intro");
    assert_eq!(plain[2].text, "[00:05] Ve\u{feff}rse");
}

#[test]
fn late_signed_offset_adjusts_all_cues_but_not_plain_lyrics() {
    let source = "[00:00.2][00:03] chorus\n[offset:+500]";
    let cues = parse_lyrics(source);
    assert_eq!(cues[0].timestamp_ms, Some(0));
    assert_eq!(cues[1].timestamp_ms, Some(2500));
    assert_eq!(
        parse_lyrics("[offset:-250]\n[00:03] line")[0].timestamp_ms,
        Some(3250)
    );
    assert_eq!(
        parse_lyrics("[offset:bad]\n[00:03] line")[0].timestamp_ms,
        Some(3000)
    );
    let plain = parse_for_codec(source, "txt");
    assert_eq!(plain[1].text, "[offset:+500]");
    assert!(plain.iter().all(|line| line.timestamp_ms.is_none()));
}

#[test]
fn lyric_budgets_include_plain_lines_and_all_refrain_copies() {
    let repeated = "[00:01]".repeat(1024);
    let text = "é".repeat(MAX_TEXT_BYTES / (1024 * 2));
    let rows = parse_lyrics(&format!("Intro\n{repeated}{text}"));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text, "Intro");
    let rows = parse_lyrics(&format!("{repeated}{text}\nOutro"));
    assert_eq!(rows.len(), 1024);
    assert_eq!(rows.last().unwrap().text, text);
    let rows = parse_lyrics(&format!("Intro\n{}Repeat", "[00:01]".repeat(MAX_CUES)));
    assert_eq!(rows.len(), 1);
    assert_eq!(
        parse_for_codec(&"line\n".repeat(MAX_CUES + 1), "txt").len(),
        MAX_CUES
    );
    let txt = format!("Intro\n{}", "x".repeat(MAX_TEXT_BYTES));
    assert_eq!(parse_for_codec(&txt, "txt").len(), 1);
}
