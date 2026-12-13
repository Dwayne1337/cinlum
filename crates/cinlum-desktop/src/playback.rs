//! Pure playback rules shared by the GPUI controls and their regression checks.
use cinlum_core::{Chapter, MarkerKind, MediaMarker};

pub fn skip_markers(
    chapters: &[Chapter],
    markers: &[MediaMarker],
    duration: i64,
    episode: bool,
) -> Vec<MediaMarker> {
    let mut chapters: Vec<_> = chapters
        .iter()
        .filter(|c| c.start_ms >= 0 && (c.end_ms == 0 || c.end_ms > c.start_ms))
        .collect();
    chapters.sort_by_key(|c| c.start_ms);
    let runtime = if duration > 0 {
        duration
    } else {
        chapters.iter().map(|c| c.end_ms).max().unwrap_or(0)
    };
    let mut result: Vec<_> = markers
        .iter()
        .cloned()
        .map(|mut m| {
            m.end_ms = bounded_seek(m.end_ms, duration);
            m
        })
        .filter(|m| m.start_ms >= 0 && m.end_ms > m.start_ms)
        .collect();
    let server_kinds: Vec<_> = result.iter().map(|m| m.kind).collect();
    for (i, c) in chapters.iter().enumerate() {
        let end = if c.end_ms > c.start_ms {
            c.end_ms
        } else {
            chapters.get(i + 1).map(|c| c.start_ms).unwrap_or(runtime)
        };
        let end = end.min(runtime);
        if end <= c.start_ms {
            continue;
        }
        let length = end - c.start_ms;
        if length < 5_000 {
            continue;
        }
        let title = c.title.trim().to_lowercase();
        let words: Vec<_> = title
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        let has = |labels: &[&str]| words.iter().any(|w| labels.contains(w));
        let kind = if title == "recap" || title == "rückblick" || title.starts_with("previously on")
        {
            (length <= 300_000 && c.start_ms < runtime / 4).then_some(MarkerKind::Recap)
        } else if has(&["intro", "introduction", "opening", "vorspann"])
            || title == "op"
            || title
                .strip_prefix("op ")
                .is_some_and(|s| s.parse::<u32>().is_ok())
        {
            (length <= 180_000 && c.start_ms < runtime / 2).then_some(MarkerKind::Intro)
        } else if has(&["outro", "credits", "credit", "ending", "abspann"])
            || title == "ed"
            || title
                .strip_prefix("ed ")
                .is_some_and(|s| s.parse::<u32>().is_ok())
        {
            (i128::from(c.start_ms) >= i128::from(runtime) * 3 / 4).then_some(MarkerKind::Credits)
        } else {
            None
        };
        if let Some(kind) = kind
            && !server_kinds.contains(&kind)
        {
            result.push(MediaMarker {
                kind,
                start_ms: c.start_ms,
                end_ms: end,
            });
        }
    }
    if result
        .iter()
        .any(|m| matches!(m.kind, MarkerKind::Intro | MarkerKind::Recap))
    {
        result.retain(|m| m.kind != MarkerKind::OpeningChapter);
    } else if episode && runtime >= 900_000 && chapters.len() >= 2 {
        let first = chapters[0];
        let end = if first.end_ms > 0 {
            first.end_ms
        } else {
            chapters[1].start_ms
        };
        let title = first.title.trim().to_lowercase();
        let generic = title.is_empty()
            || title
                .chars()
                .all(|c| c.is_ascii_digit() || c == ':' || c == '.')
            || ["chapter", "kapitel"].iter().any(|prefix| {
                title
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.trim().chars().all(|c| c.is_ascii_digit()))
            });
        if first.start_ms == 0
            && generic
            && (5_000..=300_000).contains(&end)
            && end < runtime / 4
            && !result.iter().any(|m| m.kind == MarkerKind::OpeningChapter)
        {
            result.push(MediaMarker {
                kind: MarkerKind::OpeningChapter,
                start_ms: 0,
                end_ms: end,
            });
        }
    }
    result.sort_by_key(|m| m.start_ms);
    result
}

/// Validated BIF index. Decode only the hovered JPEG, not hundreds of video thumbnails at startup.
pub struct BifIndex {
    bytes: Vec<u8>,
    frames: Vec<(i64, usize, usize)>,
}
impl BifIndex {
    pub fn parse(bytes: Vec<u8>) -> Option<Self> {
        if bytes.get(..8)? != b"\x89BIF\r\n\x1a\n" {
            return None;
        }
        let word = |offset: usize| {
            Some(u32::from_le_bytes(
                bytes.get(offset..offset + 4)?.try_into().ok()?,
            ))
        };
        if word(8)? != 0 {
            return None;
        }
        let count = word(12)? as usize;
        if count == 0 || count > 100_000 {
            return None;
        }
        let multiplier = match word(16)? {
            0 => 1000,
            n => n,
        } as i64;
        let table_end = 64usize.checked_add((count + 1).checked_mul(8)?)?;
        if table_end > bytes.len() {
            return None;
        }
        let mut frames = Vec::with_capacity(count);
        for i in 0..count {
            let time = (word(64 + i * 8)? as i64).checked_mul(multiplier)?;
            let start = word(68 + i * 8)? as usize;
            let end = word(76 + i * 8)? as usize;
            if start < table_end
                || end <= start
                || end > bytes.len()
                || frames.last().is_some_and(|(t, _, _)| *t > time)
            {
                return None;
            }
            frames.push((time, start, end));
        }
        Some(Self { bytes, frames })
    }
    pub fn frame(&self, ms: i64) -> (usize, &[u8]) {
        let i = self
            .frames
            .partition_point(|(time, _, _)| *time <= ms)
            .saturating_sub(1);
        let (_, start, end) = self.frames[i];
        (i, &self.bytes[start..end])
    }
}

pub fn bounded_seek(target: i64, duration: i64) -> i64 {
    if duration > 0 {
        target.clamp(0, duration)
    } else {
        target.max(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chapter(title: &str, start_ms: i64, end_ms: i64) -> Chapter {
        Chapter {
            id: title.into(),
            title: title.into(),
            start_ms,
            end_ms,
            thumb_url: None,
        }
    }
    #[test]
    fn dexter_long_opening_is_offered_manually_but_never_for_a_movie() {
        let chapters = [
            chapter("Chapter 1", 0, 213_213),
            chapter("Chapter 2", 213_213, 656_239),
        ];
        let markers = skip_markers(&chapters, &[], 3_064_096, true);
        assert_eq!(markers[0].kind, MarkerKind::OpeningChapter);
        assert_eq!(markers[0].end_ms, 213_213);
        assert!(skip_markers(&chapters, &[], 3_064_096, false).is_empty());
    }
    #[test]
    fn explicit_markers_win_and_unrelated_chapters_do_not_become_intros() {
        let chapters = [
            chapter("Chapter 1", 0, 213_213),
            chapter("Opening the case", 213_213, 656_239),
            chapter("Credits", 2_999_620, 0),
        ];
        let intro = MediaMarker {
            kind: MarkerKind::Intro,
            start_ms: 120_000,
            end_ms: 213_213,
        };
        let markers = skip_markers(&chapters, &[intro], 3_064_096, true);
        assert_eq!(markers.len(), 2);
        assert_eq!(markers[0].kind, MarkerKind::Intro);
        assert_eq!(markers[1].kind, MarkerKind::Credits);
        assert_eq!(markers[1].end_ms, 3_064_096);
    }
    #[test]
    fn skip_intervals_respect_duration_and_extreme_chapter_offsets() {
        let marker = MediaMarker {
            kind: MarkerKind::Intro,
            start_ms: 10_000,
            end_ms: 40_000,
        };
        let markers = std::slice::from_ref(&marker);
        assert_eq!(skip_markers(&[], markers, 30_000, false)[0].end_ms, 30_000);
        assert!(skip_markers(&[], markers, 10_000, false).is_empty());
        assert_eq!(skip_markers(&[], markers, 0, false)[0].end_ms, 40_000);
        let chapters = [
            chapter("Intro", i64::MIN, 5_000),
            chapter("Opening", 10_000, 1_000),
            chapter("Credits", 20_000, i64::MAX),
        ];
        assert!(skip_markers(&chapters, &[], 0, false).is_empty());
        assert_eq!(
            skip_markers(&[chapter("Credits", 25_000, i64::MAX)], &[], 30_000, false)[0].end_ms,
            30_000
        );
    }
    #[test]
    fn seek_never_goes_past_the_end() {
        assert_eq!(bounded_seek(120_000, 30_000), 30_000);
        assert_eq!(bounded_seek(-1, 30_000), 0);
        assert_eq!(bounded_seek(15_000, 0), 15_000);
    }
    #[test]
    fn bif_rejects_truncated_or_malicious_offsets() {
        assert!(BifIndex::parse(vec![0; 64]).is_none());
        let mut bytes = vec![0; 90];
        bytes[..8].copy_from_slice(b"\x89BIF\r\n\x1a\n");
        bytes[12..16].copy_from_slice(&1u32.to_le_bytes());
        bytes[68..72].copy_from_slice(&80u32.to_le_bytes());
        bytes[76..80].copy_from_slice(&90u32.to_le_bytes());
        let index = BifIndex::parse(bytes.clone()).unwrap();
        assert_eq!(index.frame(1000).1.len(), 10);
        bytes[76..80].copy_from_slice(&999u32.to_le_bytes());
        assert!(BifIndex::parse(bytes).is_none());
    }
}
