//! Clean-room pure-Rust parsers for TTML, Enhanced LRC, standard LRC, and plain lyrics.
//!
//! Hard invariant: NEVER fabricate word-level timestamps when the source only
//! provides line-level timing or plain text. Every `LyricWord` / `LyricSyllable`
//! timestamp originates strictly from explicit timing data in the input.

use super::{
    DuetSide, InstrumentalInterlude, LyricLine, LyricSyllable, LyricWord, LyricsSource,
    SyncedLyrics, TimingPrecision, VocalRole,
};

/// Minimum gap (ms) between consecutive timed lines to surface an explicit
/// instrumental interlude indicator when no explicit interlude marker exists.
pub const AUTO_INTERLUDE_GAP_MS: u32 = 8_000;

/// Format hint when importing a user file by extension or inspecting raw text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LyricsFormatHint {
    Auto,
    Ttml,
    Yrc,
    EnhancedLrc,
    Lrc,
    Plain,
}

impl LyricsFormatHint {
    pub fn from_extension(ext: &str) -> Self {
        match ext.trim().to_ascii_lowercase().as_str() {
            "ttml" | "xml" => Self::Ttml,
            "yrc" => Self::Yrc,
            "elrc" => Self::EnhancedLrc,
            "lrc" => Self::Lrc,
            "txt" => Self::Plain,
            _ => Self::Auto,
        }
    }
}

/// Parses lyrics from raw text using auto-detection or an explicit format hint.
/// Safely tolerates UTF-8 BOM, CRLF line endings, malformed timestamps, and
/// truncated XML without panicking.
pub fn parse_auto(raw: &str, hint: LyricsFormatHint, source: LyricsSource) -> Option<SyncedLyrics> {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return None;
    }

    match hint {
        LyricsFormatHint::Ttml => parse_ttml(trimmed, source),
        LyricsFormatHint::Yrc => parse_yrc(trimmed, source),
        LyricsFormatHint::EnhancedLrc => parse_lrc_or_elrc(trimmed, source),
        LyricsFormatHint::Lrc => parse_lrc_or_elrc(trimmed, source),
        LyricsFormatHint::Plain => Some(parse_plain(trimmed, source)),
        LyricsFormatHint::Auto => {
            if looks_like_ttml(trimmed) {
                if let Some(parsed) = parse_ttml(trimmed, source) {
                    return Some(parsed);
                }
            }
            if looks_like_yrc(trimmed) {
                if let Some(parsed) = parse_yrc(trimmed, source) {
                    return Some(parsed);
                }
            }
            if let Some(parsed) = parse_lrc_or_elrc(trimmed, source) {
                return Some(parsed);
            }
            Some(parse_plain(trimmed, source))
        }
    }
}

fn looks_like_ttml(text: &str) -> bool {
    let head: String = text.chars().take(512).collect();
    let lower = head.to_ascii_lowercase();
    lower.contains("<tt") || (lower.starts_with("<?xml") && lower.contains("<body"))
}

fn looks_like_yrc(text: &str) -> bool {
    text.lines().take(24).any(|raw_line| {
        let line = raw_line.trim();
        parse_yrc_line_header(line).is_some()
    })
}

// ---------------------------------------------------------------------------
// Plain Lyrics
// ---------------------------------------------------------------------------

pub fn parse_plain(raw: &str, source: LyricsSource) -> SyncedLyrics {
    let lines: Vec<LyricLine> = raw
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|l| LyricLine {
            start_ms: None,
            end_ms: None,
            text: l.trim_end().to_string(),
            words: Vec::new(),
            role: VocalRole::Lead,
            duet: DuetSide::Left,
            romanized: None,
            furigana: Vec::new(),
            translation: None,
            is_rtl: crate::bidi::is_rtl(l),
        })
        .collect();
    SyncedLyrics {
        lines,
        precision: TimingPrecision::Plain,
        instrumental: false,
        interludes: Vec::new(),
        source,
        offset_ms: 0,
        language: None,
        unison_credit: None,
    }
}

// ---------------------------------------------------------------------------
// Standard LRC & Enhanced LRC (ELRC)
// ---------------------------------------------------------------------------

/// Parses standard LRC (`[mm:ss.xx]`) and Enhanced LRC (`[mm:ss.xx] <mm:ss.xx>word`).
/// Respects `[offset:+/-ms]` metadata, `[v1:]`/`[v2:]` duet markers, and `[bg:...]`
/// background vocals. Never fabricates word timing if `<mm:ss.xx>` tags are absent.
pub fn parse_lrc_or_elrc(raw: &str, source: LyricsSource) -> Option<SyncedLyrics> {
    let text = raw.trim_start_matches('\u{feff}');
    let mut file_offset_ms: i32 = 0;
    let mut lines: Vec<LyricLine> = Vec::new();
    let mut any_word_timing = false;
    let mut any_syllable_timing = false;
    let mut instrumental_flag = false;

    for raw_line in text.lines() {
        let mut rest = raw_line.trim();
        if rest.is_empty() {
            continue;
        }

        // Metadata tags such as [offset:500], [ar:...], [ti:...]
        if let Some(meta) = rest.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if let Some((tag, val)) = meta.split_once(':') {
                let tag_l = tag.trim().to_ascii_lowercase();
                if tag_l == "offset" {
                    if let Ok(ms) = val.trim().parse::<i32>() {
                        file_offset_ms = ms.clamp(-60_000, 60_000);
                    }
                    continue;
                }
                if matches!(tag_l.as_str(), "ar" | "ti" | "al" | "by" | "re" | "ve" | "length" | "la") {
                    continue;
                }
            }
        }

        let mut stamps: Vec<u32> = Vec::new();
        while let Some((ms, consumed)) = parse_bracket_stamp(rest, '[', ']') {
            stamps.push(ms);
            rest = &rest[consumed..];
        }
        if stamps.is_empty() {
            continue;
        }

        let mut body = rest.trim();
        let mut role = VocalRole::Lead;
        let mut duet = DuetSide::Left;

        // Detect standard duet / background prefixes (`v1:`, `v2:`, `M:`, `F:`, `[bg:...]`)
        if let Some(after) = body.strip_prefix("v1:").or_else(|| body.strip_prefix("V1:")) {
            duet = DuetSide::Left;
            body = after.trim_start();
        } else if let Some(after) = body.strip_prefix("v2:").or_else(|| body.strip_prefix("V2:")) {
            duet = DuetSide::Right;
            body = after.trim_start();
        } else if let Some(inner) = body
            .strip_prefix("[bg:")
            .and_then(|s| s.strip_suffix(']'))
        {
            role = VocalRole::Background;
            body = inner.trim();
        } else if let Some(inner) = body
            .strip_prefix("(bg:")
            .and_then(|s| s.strip_suffix(')'))
        {
            role = VocalRole::Background;
            body = inner.trim();
        }

        let lower_body = body.to_ascii_lowercase();
        if lower_body == "[instrumental]" || lower_body == "instrumental" {
            instrumental_flag = true;
            continue;
        }

        for &line_start in &stamps {
            let (clean_text, words, has_syllables) = parse_elrc_inline_words(body, line_start);
            if !words.is_empty() {
                any_word_timing = true;
                if has_syllables {
                    any_syllable_timing = true;
                }
            }
            let display_text = if clean_text.is_empty() {
                String::new()
            } else {
                clean_text
            };
            lines.push(LyricLine {
                start_ms: Some(line_start),
                end_ms: words.last().and_then(|w| w.end_ms),
                is_rtl: crate::bidi::is_rtl(&display_text),
                text: display_text,
                words,
                role,
                duet,
                romanized: None,
                furigana: Vec::new(),
                translation: None,
            });
        }
    }

    if lines.is_empty() {
        if instrumental_flag {
            return Some(SyncedLyrics {
                lines: Vec::new(),
                precision: TimingPrecision::Line,
                instrumental: true,
                interludes: Vec::new(),
                source,
                offset_ms: file_offset_ms,
                language: None,
                unison_credit: None,
            });
        }
        return None;
    }

    lines.sort_by_key(|l| (l.start_ms.unwrap_or(u32::MAX), l.role == VocalRole::Background));

    // Infer missing line/word end times strictly from the next chronological boundary
    // (never creating word timestamps where none existed).
    fill_line_and_word_end_times(&mut lines);
    let interludes = extract_interludes(&mut lines);

    let precision = if any_syllable_timing {
        TimingPrecision::Syllable
    } else if any_word_timing {
        TimingPrecision::Word
    } else {
        TimingPrecision::Line
    };

    Some(SyncedLyrics {
        lines,
        precision,
        instrumental: false,
        interludes,
        source,
        offset_ms: file_offset_ms,
        language: None,
        unison_credit: None,
    })
}

/// Parses inline `<mm:ss.xx>` Enhanced LRC word/syllable stamps.
/// Returns `(plain_line_text, words, has_subword_syllables)`.
/// If no `<mm:ss.xx>` tags exist, returns `(body, Vec::new(), false)`.
fn parse_elrc_inline_words(body: &str, line_start_ms: u32) -> (String, Vec<LyricWord>, bool) {
    if !body.contains('<') {
        return (body.to_string(), Vec::new(), false);
    }

    let mut segments: Vec<(u32, String)> = Vec::new();
    let mut cursor = body;
    let mut saw_angle_stamp = false;

    // Optional untimed prefix before first `<mm:ss.xx>` belongs to `line_start_ms`.
    while !cursor.is_empty() {
        if let Some((ms, consumed)) = parse_bracket_stamp(cursor, '<', '>') {
            saw_angle_stamp = true;
            cursor = &cursor[consumed..];
            // Read text until next `<mm:ss.xx>`
            let next_pos = find_next_angle_stamp(cursor).unwrap_or(cursor.len());
            let chunk = &cursor[..next_pos];
            segments.push((ms, chunk.to_string()));
            cursor = &cursor[next_pos..];
        } else {
            let next_pos = find_next_angle_stamp(cursor).unwrap_or(cursor.len());
            let chunk = &cursor[..next_pos];
            if !chunk.trim().is_empty() {
                segments.push((line_start_ms, chunk.to_string()));
            }
            cursor = &cursor[next_pos..];
            if next_pos == 0 {
                break;
            }
        }
    }

    if !saw_angle_stamp {
        return (body.to_string(), Vec::new(), false);
    }

    // Build words & detect sub-word syllables (consecutive timed segments without intervening whitespace).
    let mut words: Vec<LyricWord> = Vec::new();
    let mut full_text = String::new();
    let mut has_syllables = false;

    for i in 0..segments.len() {
        let (start_ms, ref seg_text) = segments[i];
        let next_start = segments.get(i + 1).map(|(ms, _)| *ms);
        if seg_text.is_empty() {
            // Trailing end-marker tag such as `<00:15.20>` closes the previous word/syllable.
            if let Some(prev) = words.last_mut() {
                prev.end_ms = Some(start_ms.max(prev.start_ms));
                if let Some(syl) = prev.syllables.last_mut() {
                    syl.end_ms = Some(start_ms.max(syl.start_ms));
                }
            }
            continue;
        }

        let starts_with_space = seg_text.starts_with(char::is_whitespace);
        let prev_ended_with_space = words
            .last()
            .is_some_and(|w| w.trailing_space || w.text.ends_with(char::is_whitespace));

        let trimmed = seg_text.trim();
        if trimmed.is_empty() {
            if let Some(prev) = words.last_mut() {
                prev.trailing_space = true;
            }
            continue;
        }
        let trailing_space = seg_text.ends_with(char::is_whitespace);

        let attached_to_prev = !words.is_empty() && !starts_with_space && !prev_ended_with_space;
        if attached_to_prev {
            has_syllables = true;
            if let Some(prev) = words.last_mut() {
                if prev.syllables.is_empty() {
                    prev.syllables.push(LyricSyllable {
                        text: prev.text.clone(),
                        start_ms: prev.start_ms,
                        end_ms: Some(start_ms.max(prev.start_ms)),
                    });
                }
                prev.syllables.push(LyricSyllable {
                    text: trimmed.to_string(),
                    start_ms,
                    end_ms: next_start.map(|n| n.max(start_ms)),
                });
                prev.text.push_str(trimmed);
                prev.end_ms = next_start.map(|n| n.max(prev.start_ms));
                prev.trailing_space = trailing_space;
            }
        } else {
            words.push(LyricWord {
                text: trimmed.to_string(),
                start_ms,
                end_ms: next_start.map(|n| n.max(start_ms)),
                trailing_space,
                syllables: Vec::new(),
            });
        }
    }

    for (idx, w) in words.iter().enumerate() {
        full_text.push_str(&w.text);
        if w.trailing_space && idx + 1 < words.len() {
            full_text.push(' ');
        }
    }

    (full_text.trim().to_string(), words, has_syllables)
}

fn find_next_angle_stamp(s: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(rel) = s[offset..].find('<') {
        let idx = offset + rel;
        if parse_bracket_stamp(&s[idx..], '<', '>').is_some() {
            return Some(idx);
        }
        offset = idx + 1;
    }
    None
}

fn parse_bracket_stamp(text: &str, open: char, close: char) -> Option<(u32, usize)> {
    let inner = text.strip_prefix(open)?;
    let end = inner.find(close)?;
    let stamp = inner[..end].trim();
    let ms = parse_clock_timestamp(stamp)?;
    Some((ms, open.len_utf8() + end + close.len_utf8()))
}

// ---------------------------------------------------------------------------
// W3C / Apple-style TTML Parser (Zero-dependency, panic-safe)
// ---------------------------------------------------------------------------

/// Parses TTML (`<tt>`) documents supporting:
/// - `<p begin="..." end="..." ttm:agent="v1|v2" itunes:key="L1">`
/// - Nested word & syllable `<span begin="..." end="...">`
/// - Background vocal spans (`ttm:role="x-bg"` or `role="background"`)
/// - Inline romanization (`ttm:role="x-roman"`) and translations (`ttm:role="x-translation"`)
/// - Head `<transliteration xml:lang="*-latn"><text for="L1">...</text></transliteration>`
/// - Never fabricates word timing when `<p>` has no timed child `<span>` elements.
pub fn parse_ttml(raw: &str, source: LyricsSource) -> Option<SyncedLyrics> {
    let cleaned = raw.trim_start_matches('\u{feff}');
    let tokens = tokenize_xml(cleaned);
    if tokens.is_empty() {
        return None;
    }

    // Pass 1: Collect optional `<head>` transliteration map keyed by `for="L1"`.
    let head_roman = collect_head_transliterations(&tokens);

    // Pass 2: Walk `<body>` `<p>` elements and their nested `<span>` trees.
    let mut lines: Vec<LyricLine> = Vec::new();
    let mut any_word_timing = false;
    let mut any_syllable_timing = false;
    let mut div_agent: Option<String> = None;
    let mut seen_agents: Vec<String> = Vec::new();

    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            XmlToken::Open { name, attrs, self_closing } => {
                let lname = xml_local_name(name);
                if lname == "div" && !self_closing {
                    if let Some(a) = attr_any(attrs, &["ttm:agent", "agent"]) {
                        div_agent = Some(a.to_string());
                    }
                } else if lname == "p" && !self_closing {
                    let p_begin = attr_any(attrs, &["begin"]).and_then(parse_clock_timestamp);
                    let p_end = attr_any(attrs, &["end"]).and_then(parse_clock_timestamp);
                    let p_key = attr_any(attrs, &["itunes:key", "key", "xml:id", "id"])
                        .map(str::to_string);
                    let p_agent = attr_any(attrs, &["ttm:agent", "agent"])
                        .map(str::to_string)
                        .or_else(|| div_agent.clone());
                    let p_role = attr_any(attrs, &["ttm:role", "role"])
                        .map(|r| r.to_ascii_lowercase());

                    // Find matching `</p>` respecting nested elements.
                    let start_inner = i + 1;
                    let mut depth = 1usize;
                    let mut j = start_inner;
                    while j < tokens.len() && depth > 0 {
                        match &tokens[j] {
                            XmlToken::Open { name: n, self_closing: false, .. }
                                if xml_local_name(n) == "p" =>
                            {
                                depth += 1;
                            }
                            XmlToken::Close { name: n } if xml_local_name(n) == "p" => {
                                depth -= 1;
                                if depth == 0 {
                                    break;
                                }
                            }
                            _ => {}
                        }
                        j += 1;
                    }
                    let inner = &tokens[start_inner..j.min(tokens.len())];

                    let duet = resolve_duet_side(p_agent.as_deref(), &mut seen_agents);
                    let default_role = if matches!(p_role.as_deref(), Some("x-bg" | "background")) {
                        VocalRole::Background
                    } else {
                        VocalRole::Lead
                    };

                    let extracted = parse_ttml_paragraph(
                        inner,
                        p_begin,
                        p_end,
                        default_role,
                        duet,
                        p_key.as_deref().and_then(|k| head_roman.get(k)).cloned(),
                    );
                    for line in extracted {
                        if !line.words.is_empty() {
                            any_word_timing = true;
                            if line.words.iter().any(|w| w.syllables.len() > 1) {
                                any_syllable_timing = true;
                            }
                        }
                        lines.push(line);
                    }
                    i = j;
                }
            }
            XmlToken::Close { name } => {
                if xml_local_name(name) == "div" {
                    div_agent = None;
                }
            }
            XmlToken::Text(_) => {}
        }
        i += 1;
    }

    if lines.is_empty() {
        return None;
    }

    let has_any_timing = lines.iter().any(|l| l.start_ms.is_some());
    if has_any_timing {
        lines.sort_by_key(|l| (l.start_ms.unwrap_or(u32::MAX), l.role == VocalRole::Background));
        fill_line_and_word_end_times(&mut lines);
    }
    let interludes = if has_any_timing {
        extract_interludes(&mut lines)
    } else {
        Vec::new()
    };

    let precision = if !has_any_timing {
        TimingPrecision::Plain
    } else if any_syllable_timing {
        TimingPrecision::Syllable
    } else if any_word_timing {
        TimingPrecision::Word
    } else {
        TimingPrecision::Line
    };

    Some(SyncedLyrics {
        lines,
        precision,
        instrumental: false,
        interludes,
        source,
        offset_ms: 0,
        language: None,
        unison_credit: None,
    })
}

fn resolve_duet_side(agent: Option<&str>, seen: &mut Vec<String>) -> DuetSide {
    let Some(a) = agent.map(str::trim).filter(|s| !s.is_empty()) else {
        return DuetSide::Left;
    };
    let lower = a.to_ascii_lowercase();
    if lower == "v2" || lower == "v1000" || lower.ends_with("2") && lower.starts_with('v') {
        return DuetSide::Right;
    }
    if lower == "v1" {
        return DuetSide::Left;
    }
    if let Some(pos) = seen.iter().position(|x| x.eq_ignore_ascii_case(a)) {
        if pos % 2 == 1 {
            DuetSide::Right
        } else {
            DuetSide::Left
        }
    } else {
        seen.push(a.to_string());
        if seen.len() % 2 == 0 {
            DuetSide::Right
        } else {
            DuetSide::Left
        }
    }
}

fn collect_head_transliterations(tokens: &[XmlToken]) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    let mut in_latn = false;
    let mut active_key: Option<String> = None;
    let mut buf = String::new();

    for tok in tokens {
        match tok {
            XmlToken::Open { name, attrs, self_closing } => {
                let lname = xml_local_name(name);
                if lname == "transliteration" && !self_closing {
                    let lang = attr_any(attrs, &["xml:lang", "lang"]).unwrap_or("");
                    in_latn = lang.is_empty() || lang.to_ascii_lowercase().ends_with("-latn");
                } else if in_latn && lname == "text" && !self_closing {
                    active_key = attr_any(attrs, &["for"]).map(str::to_string);
                    buf.clear();
                }
            }
            XmlToken::Close { name } => {
                let lname = xml_local_name(name);
                if lname == "transliteration" {
                    in_latn = false;
                    active_key = None;
                } else if lname == "text" {
                    if let Some(key) = active_key.take() {
                        let cleaned = collapse_ws(&buf);
                        if !cleaned.is_empty() {
                            map.insert(key, cleaned);
                        }
                    }
                    buf.clear();
                }
            }
            XmlToken::Text(t) => {
                if active_key.is_some() {
                    buf.push_str(t);
                }
            }
        }
    }
    map
}

#[derive(Clone, Debug)]
struct SpanFrame {
    role: SpanRole,
    begin_ms: Option<u32>,
    end_ms: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpanRole {
    Normal,
    Background,
    Roman,
    Translation,
}

fn parse_ttml_paragraph(
    inner: &[XmlToken],
    p_begin: Option<u32>,
    p_end: Option<u32>,
    default_role: VocalRole,
    duet: DuetSide,
    head_roman: Option<String>,
) -> Vec<LyricLine> {
    let mut stack: Vec<SpanFrame> = Vec::new();
    let mut lead_chunks: Vec<(Option<u32>, Option<u32>, String)> = Vec::new();
    let mut bg_chunks: Vec<(Option<u32>, Option<u32>, String)> = Vec::new();
    let mut inline_roman = String::new();
    let mut inline_translation = String::new();

    for tok in inner {
        match tok {
            XmlToken::Open { name, attrs, self_closing } => {
                let lname = xml_local_name(name);
                if lname == "br" {
                    lead_chunks.push((None, None, " ".into()));
                    continue;
                }
                if lname == "span" && !self_closing {
                    let role_str = attr_any(attrs, &["ttm:role", "role"])
                        .map(|r| r.to_ascii_lowercase());
                    let role = match role_str.as_deref() {
                        Some("x-bg" | "background") => SpanRole::Background,
                        Some("x-roman" | "romanization") => SpanRole::Roman,
                        Some("x-translation" | "translation") => SpanRole::Translation,
                        _ => stack.last().map(|f| f.role).unwrap_or(SpanRole::Normal),
                    };
                    let begin_ms = attr_any(attrs, &["begin"]).and_then(parse_clock_timestamp);
                    let end_ms = attr_any(attrs, &["end"]).and_then(parse_clock_timestamp);
                    stack.push(SpanFrame { role, begin_ms, end_ms });
                }
            }
            XmlToken::Close { name } => {
                if xml_local_name(name) == "span" {
                    stack.pop();
                }
            }
            XmlToken::Text(raw_text) => {
                let role = stack.last().map(|f| f.role).unwrap_or(SpanRole::Normal);
                let timing = stack
                    .iter()
                    .rev()
                    .find(|f| f.begin_ms.is_some())
                    .map(|f| (f.begin_ms, f.end_ms))
                    .unwrap_or((None, None));
                match role {
                    SpanRole::Roman => inline_roman.push_str(raw_text),
                    SpanRole::Translation => inline_translation.push_str(raw_text),
                    SpanRole::Background => bg_chunks.push((timing.0, timing.1, raw_text.clone())),
                    SpanRole::Normal => lead_chunks.push((timing.0, timing.1, raw_text.clone())),
                }
            }
        }
    }

    let mut out = Vec::new();
    if let Some(mut line) = build_line_from_chunks(&lead_chunks, p_begin, p_end, default_role, duet) {
        let roman = head_roman.or_else(|| {
            let r = collapse_ws(&inline_roman);
            (!r.is_empty()).then_some(r)
        });
        let trans = {
            let t = collapse_ws(&inline_translation);
            (!t.is_empty()).then_some(t)
        };
        line.romanized = roman;
        line.translation = trans;
        out.push(line);
    }
    if let Some(bg_line) =
        build_line_from_chunks(&bg_chunks, p_begin, p_end, VocalRole::Background, duet)
    {
        out.push(bg_line);
    }
    out
}

fn build_line_from_chunks(
    chunks: &[(Option<u32>, Option<u32>, String)],
    p_begin: Option<u32>,
    p_end: Option<u32>,
    role: VocalRole,
    duet: DuetSide,
) -> Option<LyricLine> {
    let any_timed_span = chunks.iter().any(|(b, _, t)| b.is_some() && !t.trim().is_empty());
    let mut words: Vec<LyricWord> = Vec::new();
    let mut full_text = String::new();

    if any_timed_span {
        let mut saw_gap_since_last = false;
        for (begin, end, raw) in chunks {
            if raw.trim().is_empty() {
                if !words.is_empty() {
                    saw_gap_since_last = true;
                    if let Some(last) = words.last_mut() {
                        last.trailing_space = true;
                    }
                }
                continue;
            }
            let starts_ws = raw.starts_with(char::is_whitespace);
            let ends_ws = raw.ends_with(char::is_whitespace);
            let piece = collapse_ws(raw);
            if piece.is_empty() {
                continue;
            }
            if let Some(start_ms) = *begin {
                let attached = !words.is_empty()
                    && !saw_gap_since_last
                    && !starts_ws
                    && !words.last().is_some_and(|w| w.trailing_space);
                if attached {
                    if let Some(prev) = words.last_mut() {
                        if prev.syllables.is_empty() {
                            prev.syllables.push(LyricSyllable {
                                text: prev.text.clone(),
                                start_ms: prev.start_ms,
                                end_ms: prev.end_ms.or(Some(start_ms.max(prev.start_ms))),
                            });
                        }
                        prev.syllables.push(LyricSyllable {
                            text: piece.clone(),
                            start_ms,
                            end_ms: *end,
                        });
                        prev.text.push_str(&piece);
                        prev.end_ms = (*end).or(prev.end_ms);
                        prev.trailing_space = ends_ws;
                    }
                } else {
                    words.push(LyricWord {
                        text: piece,
                        start_ms,
                        end_ms: *end,
                        trailing_space: ends_ws,
                        syllables: Vec::new(),
                    });
                }
                saw_gap_since_last = ends_ws;
            } else {
                // Untimed separator/punctuation chunk inside a timed paragraph: attach to text.
                let push_after = if let Some(prev) = words.last_mut() {
                    if !starts_ws && !saw_gap_since_last {
                        prev.text.push_str(&piece);
                        None
                    } else {
                        prev.trailing_space = true;
                        Some(prev.end_ms.unwrap_or(prev.start_ms))
                    }
                } else {
                    None
                };
                if let Some(start_ms) = push_after {
                    words.push(LyricWord {
                        text: piece,
                        start_ms,
                        end_ms: p_end,
                        trailing_space: ends_ws,
                        syllables: Vec::new(),
                    });
                }
                saw_gap_since_last = ends_ws;
            }
        }
        for (idx, w) in words.iter().enumerate() {
            full_text.push_str(&w.text);
            if w.trailing_space && idx + 1 < words.len() {
                full_text.push(' ');
            }
        }
    } else {
        for (_, _, raw) in chunks {
            full_text.push_str(raw);
        }
        full_text = collapse_ws(&full_text);
    }

    let trimmed = full_text.trim().to_string();
    if trimmed.is_empty() {
        return None;
    }

    let start_ms = p_begin.or_else(|| words.first().map(|w| w.start_ms));
    let end_ms = p_end.or_else(|| words.last().and_then(|w| w.end_ms));

    Some(LyricLine {
        start_ms,
        end_ms,
        is_rtl: crate::bidi::is_rtl(&trimmed),
        text: trimmed,
        words,
        role,
        duet,
        romanized: None,
        furigana: Vec::new(),
        translation: None,
    })
}

// ---------------------------------------------------------------------------
// Timestamp & Interlude Helpers
// ---------------------------------------------------------------------------

/// Parses standard LRC and TTML clock expressions:
/// - `HH:MM:SS.mmm`, `MM:SS.xx`, `MM:SS:xx`, `SS.mmm`
/// - Offset metrics: `500ms`, `12.5s`, `1.5m`, `0.5h`
pub fn parse_clock_timestamp(raw: &str) -> Option<u32> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }

    // Metric suffix forms (`ms`, `s`, `m`, `h`)
    if let Some(v) = s.strip_suffix("ms") {
        let num: f64 = v.trim().parse().ok()?;
        if num.is_finite() && num >= 0.0 && num <= u32::MAX as f64 {
            return Some(num.round() as u32);
        }
        return None;
    }
    if let Some((num_str, factor)) = s
        .strip_suffix('s')
        .map(|v| (v, 1_000.0))
        .or_else(|| s.strip_suffix('m').map(|v| (v, 60_000.0)))
        .or_else(|| s.strip_suffix('h').map(|v| (v, 3_600_000.0)))
    {
        if !num_str.contains(':') {
            let num: f64 = num_str.trim().parse().ok()?;
            let ms = num * factor;
            if ms.is_finite() && ms >= 0.0 && ms <= u32::MAX as f64 {
                return Some(ms.round() as u32);
            }
            return None;
        }
    }

    // Colon-separated forms: `mm:ss.xx`, `hh:mm:ss.xxx`, or `mm:ss:xx` (centiseconds)
    let parts: Vec<&str> = s.split(':').collect();
    match parts.as_slice() {
        [sec_part] => {
            let sec: f64 = sec_part.parse().ok()?;
            let ms = sec * 1_000.0;
            (ms.is_finite() && ms >= 0.0 && ms <= u32::MAX as f64).then_some(ms.round() as u32)
        }
        [min_part, sec_part] => {
            let mins: u64 = min_part.parse().ok()?;
            let (secs, frac_ms) = parse_sec_and_fraction(sec_part)?;
            u32::try_from(mins.checked_mul(60_000)?.checked_add(secs * 1_000)?.checked_add(frac_ms)?)
                .ok()
        }
        [first, second, third] => {
            // Distinguish `hh:mm:ss.xxx` vs LRC `mm:ss:xx` (when third has no dot and first <= 24?
            // Standard LRC uses `[mm:ss:cc]` only when `third` has 2 digits and no dot AND first < 60;
            // TTML `hh:mm:ss.mmm` or `00:01:23` has hours first. If third contains `.`, it is strictly hh:mm:ss.frac).
            if third.contains('.') {
                let hrs: u64 = first.parse().ok()?;
                let mins: u64 = second.parse().ok()?;
                let (secs, frac_ms) = parse_sec_and_fraction(third)?;
                let total = hrs
                    .checked_mul(3_600_000)?
                    .checked_add(mins.checked_mul(60_000)?)?
                    .checked_add(secs * 1_000)?
                    .checked_add(frac_ms)?;
                u32::try_from(total).ok()
            } else {
                let hrs: u64 = first.parse().ok()?;
                let mins: u64 = second.parse().ok()?;
                let secs: u64 = third.parse().ok()?;
                let total = hrs
                    .checked_mul(3_600_000)?
                    .checked_add(mins.checked_mul(60_000)?)?
                    .checked_add(secs * 1_000)?;
                u32::try_from(total).ok()
            }
        }
        _ => None,
    }
}

fn parse_sec_and_fraction(sec_part: &str) -> Option<(u64, u64)> {
    match sec_part.split_once('.') {
        Some((s, frac)) => {
            if frac.is_empty() || !frac.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let secs: u64 = s.parse().ok()?;
            let take: String = frac.chars().take(3).collect();
            let val: u64 = take.parse().ok()?;
            let mult = 10u64.pow(3u32.saturating_sub(take.len() as u32));
            Some((secs, val * mult))
        }
        None => Some((sec_part.parse().ok()?, 0)),
    }
}

fn fill_line_and_word_end_times(lines: &mut [LyricLine]) {
    let len = lines.len();
    for i in 0..len {
        let next_start = lines[i + 1..]
            .iter()
            .find(|l| l.role == lines[i].role)
            .and_then(|l| l.start_ms)
            .or_else(|| lines.get(i + 1).and_then(|l| l.start_ms));

        if lines[i].end_ms.is_none() {
            if let Some(start) = lines[i].start_ms {
                lines[i].end_ms = Some(
                    next_start
                        .map(|n| n.max(start + 250))
                        .unwrap_or(start + 4_000),
                );
            }
        }

        let line_end = lines[i].end_ms;
        let wlen = lines[i].words.len();
        for wi in 0..wlen {
            let next_w_start = lines[i].words.get(wi + 1).map(|w| w.start_ms);
            let word = &mut lines[i].words[wi];
            if word.end_ms.is_none() {
                word.end_ms = next_w_start
                    .or(line_end)
                    .map(|e| e.max(word.start_ms + 80));
            }
            let word_end = word.end_ms;
            let slen = word.syllables.len();
            for si in 0..slen {
                let next_s_start = word.syllables.get(si + 1).map(|s| s.start_ms);
                let syl = &mut word.syllables[si];
                if syl.end_ms.is_none() {
                    syl.end_ms = next_s_start
                        .or(word_end)
                        .map(|e| e.max(syl.start_ms + 50));
                }
            }
        }
    }
}

/// Detects explicit empty/music-note instrumental breaks and long silent gaps
/// (`>= AUTO_INTERLUDE_GAP_MS`) between lyric lines.
fn extract_interludes(lines: &mut Vec<LyricLine>) -> Vec<InstrumentalInterlude> {
    let mut interludes = Vec::new();
    let mut kept = Vec::with_capacity(lines.len());

    // Intro interlude before first line if first lyric begins >= 6s into the song.
    if let Some(first_start) = lines.iter().filter_map(|l| l.start_ms).min() {
        if first_start >= 6_000 {
            interludes.push(InstrumentalInterlude {
                start_ms: 0,
                end_ms: first_start,
            });
        }
    }

    for (idx, line) in lines.drain(..).enumerate() {
        let trimmed = line.text.trim();
        let is_break_marker = trimmed.is_empty()
            || trimmed == "\u{266a}"
            || trimmed == "\u{266b}"
            || trimmed == "..."
            || trimmed.eq_ignore_ascii_case("(instrumental)");
        if is_break_marker {
            if let Some(start) = line.start_ms {
                let end = line.end_ms.unwrap_or(start + 3_000);
                if end > start {
                    interludes.push(InstrumentalInterlude {
                        start_ms: start,
                        end_ms: end,
                    });
                }
            }
            let _ = idx;
            continue;
        }
        kept.push(line);
    }

    // Long instrumental gaps between consecutive vocal sections (accounting for overlapping background vocals).
    let mut running_end: Option<u32> = None;
    for line in &kept {
        if let Some(start) = line.start_ms {
            if let Some(prev_end) = running_end {
                if start.saturating_sub(prev_end) >= AUTO_INTERLUDE_GAP_MS {
                    interludes.push(InstrumentalInterlude {
                        start_ms: prev_end,
                        end_ms: start,
                    });
                }
            }
            if let Some(end) = line.end_ms {
                running_end = Some(running_end.map_or(end, |r| r.max(end)));
            }
        }
    }

    interludes.sort_by_key(|i| i.start_ms);
    *lines = kept;
    interludes
}

// ---------------------------------------------------------------------------
// Minimal Panic-Safe XML Tokenizer for TTML
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
enum XmlToken {
    Open {
        name: String,
        attrs: Vec<(String, String)>,
        self_closing: bool,
    },
    Close {
        name: String,
    },
    Text(String),
}

fn tokenize_xml(input: &str) -> Vec<XmlToken> {
    let mut tokens = Vec::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if bytes[i] == b'<' {
            // Comment `<!-- ... -->`
            if input[i..].starts_with("<!--") {
                if let Some(end) = input[i + 4..].find("-->") {
                    i = i + 4 + end + 3;
                    continue;
                } else {
                    break;
                }
            }
            // CDATA `<![CDATA[ ... ]]>`
            if input[i..].starts_with("<![CDATA[") {
                if let Some(end) = input[i + 9..].find("]]>") {
                    tokens.push(XmlToken::Text(input[i + 9..i + 9 + end].to_string()));
                    i = i + 9 + end + 3;
                    continue;
                } else {
                    break;
                }
            }
            // Processing instruction `<?...?>` or DOCTYPE `<!...>`
            if input[i..].starts_with("<?") || input[i..].starts_with("<!") {
                if let Some(end) = input[i..].find('>') {
                    i += end + 1;
                    continue;
                } else {
                    break;
                }
            }
            // Find closing `>` respecting quotes
            let Some(close_rel) = find_tag_close(&input[i + 1..]) else {
                break;
            };
            let tag_inner = input[i + 1..i + 1 + close_rel].trim();
            i = i + 1 + close_rel + 1;

            if let Some(close_name) = tag_inner.strip_prefix('/') {
                let name = close_name.trim().to_string();
                if !name.is_empty() {
                    tokens.push(XmlToken::Close { name });
                }
            } else if !tag_inner.is_empty() {
                let (self_closing, body) = match tag_inner.strip_suffix('/') {
                    Some(b) => (true, b.trim()),
                    None => (false, tag_inner),
                };
                if let Some((name, attrs)) = parse_tag_name_and_attrs(body) {
                    tokens.push(XmlToken::Open {
                        name,
                        attrs,
                        self_closing,
                    });
                }
            }
        } else {
            let next_lt = input[i..].find('<').map(|p| i + p).unwrap_or(len);
            let decoded = decode_xml_entities(&input[i..next_lt]);
            if !decoded.is_empty() {
                tokens.push(XmlToken::Text(decoded));
            }
            i = next_lt;
        }
    }
    tokens
}

fn find_tag_close(s: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (idx, c) in s.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return Some(idx),
            None => {}
        }
    }
    None
}

fn parse_tag_name_and_attrs(body: &str) -> Option<(String, Vec<(String, String)>)> {
    let name_end = body
        .find(|c: char| c.is_whitespace())
        .unwrap_or(body.len());
    let name = body[..name_end].trim().to_string();
    if name.is_empty() {
        return None;
    }
    let mut attrs = Vec::new();
    let mut rest = body[name_end..].trim_start();
    while !rest.is_empty() {
        let eq = match rest.find('=') {
            Some(p) => p,
            None => break,
        };
        let key = rest[..eq].trim().to_string();
        rest = rest[eq + 1..].trim_start();
        let (val, consumed) = if let Some(after) = rest.strip_prefix('"') {
            let Some(end) = after.find('"') else { break };
            (decode_xml_entities(&after[..end]), end + 2)
        } else if let Some(after) = rest.strip_prefix('\'') {
            let Some(end) = after.find('\'') else { break };
            (decode_xml_entities(&after[..end]), end + 2)
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            (decode_xml_entities(&rest[..end]), end)
        };
        if !key.is_empty() {
            attrs.push((key, val));
        }
        rest = rest[consumed..].trim_start();
    }
    Some((name, attrs))
}

fn xml_local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn attr_any<'a>(attrs: &'a [(String, String)], names: &[&str]) -> Option<&'a str> {
    for want in names {
        if let Some((_, v)) = attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(want)) {
            return Some(v.as_str());
        }
    }
    None
}

fn decode_xml_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let ent = &after[..semi];
            let decoded = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(c) = decoded {
                out.push(c);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_ws = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(c);
            prev_ws = false;
        }
    }
    out.trim().to_string()
}

// ---------------------------------------------------------------------------
// NetEase Cloud Music YRC (Word/Syllable-Synced) & Technical Line Filtering
// ---------------------------------------------------------------------------

/// Returns `true` when `line` is a technical credit, composer/lyricist/producer
/// attribution, or NetEase JSON metadata line rather than singable lyric content.
pub fn is_technical_metadata_line(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Embedded NetEase JSON credit object: `{"t":0,"c":[{"tx":"作词: "},{"tx":"..."}]}`
    if trimmed.starts_with('{') && trimmed.ends_with('}') && trimmed.contains("\"c\"") {
        return true;
    }

    // Check explicit `<credit_label>[:：]` prefixes (Chinese, Japanese, Korean, English).
    if let Some((head, _tail)) = split_credit_colon(trimmed) {
        let label = head
            .trim()
            .trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')' | '【' | '】' | '（' | '）'))
            .trim();
        let compact: String = label.chars().filter(|c| !c.is_whitespace()).collect();
        let lower = label.to_ascii_lowercase();
        const CJK_CREDIT_LABELS: &[&str] = &[
            "作词", "作詞", "作曲", "编曲", "編曲", "词", "詞", "曲", "词曲", "詞曲",
            "词/曲", "詞/曲", "制作人", "製作人", "制作", "製作", "混音", "混音师", "混音師",
            "母带", "母帶", "母带处理", "母帶處理", "母带工程师", "母帶工程師", "录音", "錄音",
            "录音师", "錄音師", "录音室", "錄音室", "混音室", "主人声", "主人聲", "和声",
            "和聲", "和声编写", "和聲編寫", "监制", "監製", "出品", "出品人", "发行", "發行",
            "统筹", "統籌", "企划", "企劃", "文案", "封面", "吉他", "贝斯", "貝斯", "键盘", "鍵盤",
            "鼓", "弦乐", "弦樂", "演唱", "原唱", "翻唱", "版权", "版權", "策划",
            "策划人", "后期", "後期", "人声编辑", "音频编辑", "特别鸣谢",
        ];
        if CJK_CREDIT_LABELS.contains(&compact.as_str()) {
            return true;
        }
        const EN_CREDIT_LABELS: &[&str] = &[
            "lyricist",
            "lyrics",
            "lyrics by",
            "words",
            "words by",
            "composer",
            "composed by",
            "music",
            "music by",
            "written by",
            "songwriter",
            "arranger",
            "arranged by",
            "arrangement",
            "producer",
            "produced by",
            "executive producer",
            "co-producer",
            "mixed by",
            "mixing",
            "mixing engineer",
            "mastered by",
            "mastering",
            "mastering engineer",
            "recorded by",
            "recording",
            "recording engineer",
            "engineer",
            "vocals",
            "lead vocal",
            "lead vocals",
            "backing vocals",
            "background vocals",
            "rap",
            "guitar",
            "bass",
            "drums",
            "keyboards",
            "piano",
            "strings",
            "studio",
            "label",
            "publisher",
            "copyright",
            "license",
            "op",
            "sp",
            "isrc",
        ];
        if EN_CREDIT_LABELS.contains(&lower.as_str()) {
            return true;
        }
    }

    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("produced by ")
        || lower.starts_with("written by ")
        || lower.starts_with("composed by ")
        || lower.starts_with("arranged by ")
        || lower.starts_with("mixed by ")
        || lower.starts_with("mastered by ")
        || lower.starts_with("lyrics by ")
    {
        return true;
    }

    false
}

fn split_credit_colon(s: &str) -> Option<(&str, &str)> {
    let ascii = s.find(':');
    let fullwidth = s.find('：');
    let idx = match (ascii, fullwidth) {
        (Some(a), Some(b)) => a.min(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    let head = &s[..idx];
    // Avoid mistaking long lyric sentences containing a colon for a credit header.
    if head.chars().count() > 28 {
        return None;
    }
    let delim_len = if s[idx..].starts_with('：') {
        '：'.len_utf8()
    } else {
        1
    };
    Some((head, &s[idx + delim_len..]))
}

/// Returns `true` for NetEase instrumental notice lines (e.g. `纯音乐，请欣赏`).
pub fn is_netease_instrumental_notice(raw: &str) -> bool {
    let t = raw.trim();
    t.contains("纯音乐，请欣赏")
        || t.contains("纯音乐, 请欣赏")
        || t.contains("纯音乐，请您欣赏")
        || t.contains("没有填词的纯音乐")
        || t.eq_ignore_ascii_case("instrumental")
        || t.eq_ignore_ascii_case("[instrumental]")
}

/// Returns `true` for NetEase placeholder lines indicating no lyrics exist yet.
pub fn is_netease_no_lyrics_placeholder(raw: &str) -> bool {
    let t = raw.trim();
    t == "暂无歌词" || t.contains("暂时没有歌词") || t.contains("暂无歌词，请您欣赏")
}

/// Parses NetEase Cloud Music YRC word/syllable-timed lyrics:
/// `[line_start_ms,line_duration_ms](word_start_ms,word_duration_ms,flags)text...`
///
/// Filters embedded JSON credit objects and technical attribution lines.
/// Never fabricates word timestamps when none exist in the input.
pub fn parse_yrc(raw: &str, source: LyricsSource) -> Option<SyncedLyrics> {
    let text = raw.trim_start_matches('\u{feff}');
    let mut lines: Vec<LyricLine> = Vec::new();
    let mut any_word_timing = false;
    let mut any_syllable_timing = false;
    let mut saw_instrumental_notice = false;
    let mut saw_no_lyrics_placeholder = false;

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Skip JSON metadata lines such as `{"t":0,"c":[{"tx":"作词: "},...]}`
        if trimmed.starts_with('{') && trimmed.ends_with('}') {
            continue;
        }
        let Some((line_start_ms, line_dur_ms, body)) = parse_yrc_line_header(trimmed) else {
            continue;
        };
        let line_end_ms = line_start_ms.saturating_add(line_dur_ms);

        let (display_text, words, has_syllables) = parse_yrc_word_spans(body);
        let clean = display_text.trim();
        if clean.is_empty() {
            continue;
        }
        if is_netease_no_lyrics_placeholder(clean) {
            saw_no_lyrics_placeholder = true;
            continue;
        }
        if is_netease_instrumental_notice(clean) {
            saw_instrumental_notice = true;
            continue;
        }
        if is_technical_metadata_line(clean) {
            continue;
        }

        if !words.is_empty() {
            any_word_timing = true;
            if has_syllables {
                any_syllable_timing = true;
            }
        }
        let end_ms = if line_dur_ms > 0 {
            Some(line_end_ms)
        } else {
            words.last().and_then(|w| w.end_ms)
        };
        lines.push(LyricLine {
            start_ms: Some(line_start_ms),
            end_ms,
            is_rtl: crate::bidi::is_rtl(clean),
            text: clean.to_string(),
            words,
            role: VocalRole::Lead,
            duet: DuetSide::Left,
            romanized: None,
            furigana: Vec::new(),
            translation: None,
        });
    }

    if lines.is_empty() {
        if saw_instrumental_notice && !saw_no_lyrics_placeholder {
            return Some(SyncedLyrics {
                lines: Vec::new(),
                precision: TimingPrecision::Line,
                instrumental: true,
                interludes: Vec::new(),
                source,
                offset_ms: 0,
                language: None,
                unison_credit: None,
            });
        }
        return None;
    }

    lines.sort_by_key(|l| (l.start_ms.unwrap_or(u32::MAX), l.role == VocalRole::Background));
    fill_line_and_word_end_times(&mut lines);
    let interludes = extract_interludes(&mut lines);

    if lines.is_empty() {
        return None;
    }

    let precision = if any_syllable_timing {
        TimingPrecision::Syllable
    } else if any_word_timing {
        TimingPrecision::Word
    } else {
        TimingPrecision::Line
    };

    Some(SyncedLyrics {
        lines,
        precision,
        instrumental: false,
        interludes,
        source,
        offset_ms: 0,
        language: None,
        unison_credit: None,
    })
}

/// Parses NetEase standard LRC while stripping JSON credit lines, technical credit
/// attributions, `暂无歌词` placeholders, and optional `t == 0` `Title - Artist` header lines.
pub fn parse_netease_lrc(
    raw: &str,
    query_title: &str,
    query_artist: &str,
) -> Option<SyncedLyrics> {
    let mut parsed = parse_lrc_or_elrc(raw, LyricsSource::Netease)?;
    let mut saw_instrumental_notice = parsed.instrumental;
    let mut saw_no_lyrics_placeholder = false;

    let norm_title = query_title.trim().to_ascii_lowercase();
    let norm_artist = query_artist.trim().to_ascii_lowercase();

    parsed.lines.retain(|line| {
        let t = line.text.trim();
        if t.is_empty() {
            return false;
        }
        if is_netease_no_lyrics_placeholder(t) {
            saw_no_lyrics_placeholder = true;
            return false;
        }
        if is_netease_instrumental_notice(t) {
            saw_instrumental_notice = true;
            return false;
        }
        if is_technical_metadata_line(t) {
            return false;
        }
        // Strip leading `00:00.00 Title - Artist` / `Artist - Title` title-card lines.
        if line.start_ms.unwrap_or(u32::MAX) <= 1_500 && !norm_title.is_empty() {
            let low = t.to_ascii_lowercase();
            if let Some((left, right)) = low.split_once(" - ") {
                let l = left.trim();
                let r = right.trim();
                let title_artist_match = (l == norm_title && !norm_artist.is_empty() && norm_artist.contains(r))
                    || (r == norm_title && !norm_artist.is_empty() && norm_artist.contains(l))
                    || (l == norm_title && r == norm_artist)
                    || (r == norm_title && l == norm_artist);
                if title_artist_match {
                    return false;
                }
            }
        }
        true
    });

    if parsed.lines.is_empty() {
        if saw_instrumental_notice && !saw_no_lyrics_placeholder {
            return Some(SyncedLyrics {
                lines: Vec::new(),
                precision: TimingPrecision::Line,
                instrumental: true,
                interludes: Vec::new(),
                source: LyricsSource::Netease,
                offset_ms: parsed.offset_ms,
                language: None,
                unison_credit: None,
            });
        }
        return None;
    }

    parsed.recompute_interludes();
    Some(parsed)
}

/// Parses `[start_ms,duration_ms]rest` at the beginning of a YRC line.
fn parse_yrc_line_header(line: &str) -> Option<(u32, u32, &str)> {
    let inner = line.strip_prefix('[')?;
    let close = inner.find(']')?;
    let header = inner[..close].trim();
    let (start_s, dur_s) = header.split_once(',')?;
    let start_ms: u32 = start_s.trim().parse().ok()?;
    let dur_ms: u32 = dur_s.trim().parse().ok()?;
    Some((start_ms, dur_ms, &inner[close + 1..]))
}

/// Parses `(start_ms,duration_ms[,flags])` at the beginning of `s`.
fn parse_yrc_word_tag(s: &str) -> Option<(u32, u32, usize)> {
    let inner = s.strip_prefix('(')?;
    let close = inner.find(')')?;
    let tag = inner[..close].trim();
    let mut parts = tag.split(',');
    let start_ms: u32 = parts.next()?.trim().parse().ok()?;
    let dur_ms: u32 = parts.next()?.trim().parse().ok()?;
    if let Some(flags) = parts.next() {
        let f = flags.trim();
        if !f.is_empty() && !f.chars().all(|c| c.is_ascii_digit() || c == '-') {
            return None;
        }
    }
    if parts.next().is_some() {
        return None;
    }
    Some((start_ms, dur_ms, 1 + close + 1))
}

fn find_next_yrc_word_tag(s: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(rel) = s[offset..].find('(') {
        let idx = offset + rel;
        if parse_yrc_word_tag(&s[idx..]).is_some() {
            return Some(idx);
        }
        offset = idx + 1;
    }
    None
}

fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3040..=0x30FF // Hiragana / Katakana
            | 0x3400..=0x4DBF // CJK Ext A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xAC00..=0xD7AF // Hangul Syllables
            | 0xF900..=0xFAFF // CJK Compatibility Ideographs
    )
}

fn should_merge_yrc_syllable(prev_text: &str, cur_text: &str) -> bool {
    let Some(prev_last) = prev_text.chars().last() else {
        return false;
    };
    let Some(cur_first) = cur_text.chars().next() else {
        return false;
    };
    if is_cjk_char(prev_last) || is_cjk_char(cur_first) {
        return false;
    }
    (prev_last.is_alphabetic() || matches!(prev_last, '\'' | '’' | '-'))
        && (cur_first.is_alphabetic() || matches!(cur_first, '\'' | '’' | '-'))
}

fn parse_yrc_word_spans(body: &str) -> (String, Vec<LyricWord>, bool) {
    let mut raw_spans: Vec<(u32, u32, &str)> = Vec::new();
    let mut cursor = body;
    while let Some(tag_pos) = find_next_yrc_word_tag(cursor) {
        cursor = &cursor[tag_pos..];
        let Some((start_ms, dur_ms, consumed)) = parse_yrc_word_tag(cursor) else {
            break;
        };
        cursor = &cursor[consumed..];
        let next_pos = find_next_yrc_word_tag(cursor).unwrap_or(cursor.len());
        let piece = &cursor[..next_pos];
        raw_spans.push((start_ms, dur_ms, piece));
        cursor = &cursor[next_pos..];
    }

    if raw_spans.is_empty() {
        return (body.trim().to_string(), Vec::new(), false);
    }

    let mut words: Vec<LyricWord> = Vec::new();
    let mut has_syllables = false;

    for (start_ms, dur_ms, piece) in raw_spans {
        let end_ms = Some(start_ms.saturating_add(dur_ms.max(1)));
        let starts_ws = piece.starts_with(char::is_whitespace);
        let ends_ws = piece.ends_with(char::is_whitespace);
        let trimmed = piece.trim();
        if trimmed.is_empty() {
            if let Some(prev) = words.last_mut() {
                prev.trailing_space = true;
            }
            continue;
        }

        if starts_ws && let Some(prev) = words.last_mut() {
            prev.trailing_space = true;
        }

        let prev_ended_ws = words.last().is_some_and(|w| w.trailing_space);
        let merge_as_syllable = !starts_ws
            && !prev_ended_ws
            && words
                .last()
                .is_some_and(|w| should_merge_yrc_syllable(&w.text, trimmed));

        if merge_as_syllable {
            has_syllables = true;
            if let Some(prev) = words.last_mut() {
                if prev.syllables.is_empty() {
                    prev.syllables.push(LyricSyllable {
                        text: prev.text.clone(),
                        start_ms: prev.start_ms,
                        end_ms: prev.end_ms.or(Some(start_ms.max(prev.start_ms))),
                    });
                }
                prev.syllables.push(LyricSyllable {
                    text: trimmed.to_string(),
                    start_ms,
                    end_ms,
                });
                prev.text.push_str(trimmed);
                if let Some(e) = end_ms {
                    prev.end_ms = Some(prev.end_ms.map_or(e, |cur| cur.max(e)));
                }
                prev.trailing_space = ends_ws;
            }
        } else {
            words.push(LyricWord {
                text: trimmed.to_string(),
                start_ms,
                end_ms,
                trailing_space: ends_ws,
                syllables: Vec::new(),
            });
        }
    }

    let mut full_text = String::new();
    for (idx, w) in words.iter().enumerate() {
        full_text.push_str(&w.text);
        if w.trailing_space && idx + 1 < words.len() {
            full_text.push(' ');
        }
    }

    (full_text.trim().to_string(), words, has_syllables)
}
