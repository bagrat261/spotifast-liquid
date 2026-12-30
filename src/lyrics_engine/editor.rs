//! Clean-room native lyrics synchronization editor core (Phase 0.4).
//!
//! Provides non-destructive editing of line & word timestamps, tap-to-sync,
//! bounded undo/redo history, multi-format export (TTML, Enhanced LRC, LRC, Plain),
//! and local persistence isolated from cached provider originals.

use crate::lyrics_engine::{
    DuetSide, LyricLine, LyricWord, LyricsSource, SyncedLyrics, TimingPrecision, VocalRole,
};

const MAX_UNDO_HISTORY: usize = 64;

/// Supported lyrics export formats from the native sync editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LyricsExportFormat {
    Ttml,
    EnhancedLrc,
    Lrc,
    Plain,
}

impl LyricsExportFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Ttml => "ttml",
            Self::EnhancedLrc => "elrc",
            Self::Lrc => "lrc",
            Self::Plain => "txt",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ttml => "TTML (.ttml)",
            Self::EnhancedLrc => "Enhanced LRC (.elrc)",
            Self::Lrc => "Standard LRC (.lrc)",
            Self::Plain => "Plain Text (.txt)",
        }
    }
}

/// Interactive state for the native lyrics synchronization editor.
#[derive(Clone, Debug)]
pub struct LyricsEditorSession {
    pub track_uri: String,
    pub track_title: String,
    pub track_artist: String,
    pub working: SyncedLyrics,
    /// Immutable snapshot of the original provider lyrics (never overwritten on save).
    pub provider_original: Option<SyncedLyrics>,
    pub selected_line: usize,
    pub selected_word: Option<usize>,
    pub tap_sync_active: bool,
    pub tap_sync_word_mode: bool,
    pub dirty: bool,
    pub status_message: Option<String>,
    undo_stack: Vec<SyncedLyrics>,
    redo_stack: Vec<SyncedLyrics>,
}

impl LyricsEditorSession {
    pub fn open(
        track_uri: String,
        track_title: String,
        track_artist: String,
        current: Option<SyncedLyrics>,
        provider_original: Option<SyncedLyrics>,
    ) -> Self {
        let working = current.unwrap_or_else(|| SyncedLyrics {
            lines: vec![LyricLine {
                start_ms: Some(0),
                end_ms: Some(3_000),
                text: String::new(),
                ..Default::default()
            }],
            precision: TimingPrecision::Line,
            instrumental: false,
            interludes: Vec::new(),
            source: LyricsSource::UserImport,
            offset_ms: 0,
            language: None,
            unison_credit: None,
        });
        Self {
            track_uri,
            track_title,
            track_artist,
            working,
            provider_original,
            selected_line: 0,
            selected_word: None,
            tap_sync_active: false,
            tap_sync_word_mode: false,
            dirty: false,
            status_message: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    fn push_undo(&mut self) {
        self.undo_stack.push(self.working.clone());
        if self.undo_stack.len() > MAX_UNDO_HISTORY {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        self.dirty = true;
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(self.working.clone());
        self.working = prev;
        self.clamp_selection();
        self.dirty = true;
        self.status_message = Some("Undid last change".into());
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(self.working.clone());
        self.working = next;
        self.clamp_selection();
        self.dirty = true;
        self.status_message = Some("Redid change".into());
        true
    }

    pub fn revert_to_provider_original(&mut self) -> bool {
        let Some(orig) = self.provider_original.clone() else {
            return false;
        };
        self.push_undo();
        self.working = orig;
        self.clamp_selection();
        self.status_message = Some("Restored original provider lyrics (click Save to apply)".into());
        true
    }

    pub fn edit_line_text(&mut self, line_idx: usize, new_text: String) {
        if line_idx >= self.working.lines.len() || self.working.lines[line_idx].text == new_text {
            return;
        }
        self.push_undo();
        self.working.lines[line_idx].is_rtl = crate::bidi::is_rtl(&new_text);
        self.working.lines[line_idx].text = new_text;
        self.finalize_working();
    }

    pub fn edit_line_timing(
        &mut self,
        line_idx: usize,
        start_ms: Option<u32>,
        end_ms: Option<u32>,
    ) {
        if line_idx >= self.working.lines.len() {
            return;
        }
        let cleaned_end = match (start_ms, end_ms) {
            (Some(s), Some(e)) if e <= s => Some(s + 100),
            (_, e) => e,
        };
        if self.working.lines[line_idx].start_ms == start_ms
            && self.working.lines[line_idx].end_ms == cleaned_end
        {
            return;
        }
        self.push_undo();
        self.working.lines[line_idx].start_ms = start_ms;
        self.working.lines[line_idx].end_ms = cleaned_end;
        self.finalize_working();
    }

    pub fn nudge_line_timing(&mut self, line_idx: usize, delta_ms: i32) {
        if line_idx >= self.working.lines.len() || delta_ms == 0 {
            return;
        }
        self.push_undo();
        let line = &mut self.working.lines[line_idx];
        if let Some(s) = line.start_ms {
            line.start_ms = Some(apply_delta_u32(s, delta_ms));
        }
        if let Some(e) = line.end_ms {
            line.end_ms = Some(apply_delta_u32(e, delta_ms));
        }
        for w in &mut line.words {
            w.start_ms = apply_delta_u32(w.start_ms, delta_ms);
            if let Some(we) = w.end_ms {
                w.end_ms = Some(apply_delta_u32(we, delta_ms));
            }
            for syl in &mut w.syllables {
                syl.start_ms = apply_delta_u32(syl.start_ms, delta_ms);
                if let Some(se) = syl.end_ms {
                    syl.end_ms = Some(apply_delta_u32(se, delta_ms));
                }
            }
        }
        self.finalize_working();
    }

    pub fn edit_word_timing(
        &mut self,
        line_idx: usize,
        word_idx: usize,
        start_ms: u32,
        end_ms: Option<u32>,
    ) {
        let Some(line) = self.working.lines.get(line_idx) else {
            return;
        };
        if word_idx >= line.words.len() {
            return;
        }
        let cleaned_end = end_ms.map(|e| e.max(start_ms + 40));
        if line.words[word_idx].start_ms == start_ms && line.words[word_idx].end_ms == cleaned_end {
            return;
        }
        self.push_undo();
        let line = &mut self.working.lines[line_idx];
        line.words[word_idx].start_ms = start_ms;
        line.words[word_idx].end_ms = cleaned_end;
        if word_idx == 0 && line.start_ms.is_none_or(|s| start_ms < s) {
            line.start_ms = Some(start_ms);
        }
        if let Some(we) = cleaned_end
            && line.end_ms.is_none_or(|e| we > e)
        {
            line.end_ms = Some(we);
        }
        self.finalize_working();
    }

    /// Initializes editable word slots on `line_idx` from the line's whitespace-delimited words
    /// ONLY when explicitly invoked by the user in the editor so they can tap-sync or edit each word.
    pub fn prepare_line_for_word_editing(&mut self, line_idx: usize) {
        let Some(line) = self.working.lines.get(line_idx) else {
            return;
        };
        if !line.words.is_empty() {
            self.selected_line = line_idx;
            self.selected_word = Some(0);
            return;
        }
        let tokens: Vec<String> = line.text.split_whitespace().map(str::to_string).collect();
        if tokens.is_empty() {
            return;
        }
        self.push_undo();
        let line = &mut self.working.lines[line_idx];
        let base_start = line.start_ms.unwrap_or(0);
        let len = tokens.len();
        line.words = tokens
            .into_iter()
            .enumerate()
            .map(|(i, tok)| LyricWord {
                text: tok,
                start_ms: base_start,
                end_ms: None,
                trailing_space: i + 1 < len,
                syllables: Vec::new(),
            })
            .collect();
        self.selected_line = line_idx;
        self.selected_word = Some(0);
        self.finalize_working();
    }

    /// Stamps `position_ms` onto the currently selected line (or word when `tap_sync_word_mode` is on)
    /// and auto-advances the cursor so the user can tap Space/Button in rhythm with live playback.
    pub fn tap_stamp_at(&mut self, position_ms: u32) {
        if self.working.lines.is_empty() {
            return;
        }
        self.clamp_selection();
        self.push_undo();

        if self.tap_sync_word_mode {
            let line_idx = self.selected_line;
            if self.working.lines[line_idx].words.is_empty() {
                let tokens: Vec<String> = self.working.lines[line_idx]
                    .text
                    .split_whitespace()
                    .map(str::to_string)
                    .collect();
                let len = tokens.len();
                self.working.lines[line_idx].words = tokens
                    .into_iter()
                    .enumerate()
                    .map(|(i, t)| LyricWord {
                        text: t,
                        start_ms: position_ms,
                        end_ms: None,
                        trailing_space: i + 1 < len,
                        syllables: Vec::new(),
                    })
                    .collect();
            }
            let word_idx = self.selected_word.unwrap_or(0);
            let line = &mut self.working.lines[line_idx];
            if word_idx < line.words.len() {
                if word_idx > 0 && line.words[word_idx - 1].end_ms.is_none() {
                    let prev_s = line.words[word_idx - 1].start_ms;
                    line.words[word_idx - 1].end_ms = Some(position_ms.max(prev_s + 40));
                }
                line.words[word_idx].start_ms = position_ms;
                if word_idx == 0 {
                    line.start_ms = Some(position_ms);
                }
                if word_idx + 1 < line.words.len() {
                    self.selected_word = Some(word_idx + 1);
                } else {
                    // Close last word and advance to next line
                    line.words[word_idx].end_ms = Some(position_ms + 350);
                    line.end_ms = Some(position_ms + 350);
                    if line_idx + 1 < self.working.lines.len() {
                        self.selected_line = line_idx + 1;
                        self.selected_word = Some(0);
                    } else {
                        self.tap_sync_active = false;
                    }
                }
            }
        } else {
            let line_idx = self.selected_line;
            if line_idx > 0
                && let Some(prev_start) = self.working.lines[line_idx - 1].start_ms
            {
                self.working.lines[line_idx - 1].end_ms = Some(position_ms.max(prev_start + 150));
            }
            self.working.lines[line_idx].start_ms = Some(position_ms);
            if self.working.lines[line_idx].end_ms.is_none_or(|e| e <= position_ms) {
                self.working.lines[line_idx].end_ms = Some(position_ms + 3_000);
            }
            if line_idx + 1 < self.working.lines.len() {
                self.selected_line = line_idx + 1;
            } else {
                self.tap_sync_active = false;
            }
        }

        self.finalize_working();
        self.status_message = Some(format!("Stamped at {}", format_lrc_clock(position_ms)));
    }

    pub fn add_line_after(&mut self, after_idx: usize, start_ms: Option<u32>, text: String) {
        self.push_undo();
        let insert_at = (after_idx + 1).min(self.working.lines.len());
        let is_rtl = crate::bidi::is_rtl(&text);
        self.working.lines.insert(
            insert_at,
            LyricLine {
                start_ms,
                end_ms: start_ms.map(|s| s + 3_000),
                text,
                is_rtl,
                ..Default::default()
            },
        );
        self.selected_line = insert_at;
        self.selected_word = None;
        self.finalize_working();
    }

    pub fn delete_line(&mut self, idx: usize) {
        if idx >= self.working.lines.len() || self.working.lines.len() <= 1 {
            return;
        }
        self.push_undo();
        self.working.lines.remove(idx);
        self.clamp_selection();
        self.finalize_working();
    }

    pub fn toggle_vocal_role(&mut self, idx: usize) {
        let Some(line) = self.working.lines.get(idx) else {
            return;
        };
        let next = match line.role {
            VocalRole::Lead => VocalRole::Background,
            VocalRole::Background => VocalRole::Lead,
        };
        self.push_undo();
        self.working.lines[idx].role = next;
        self.finalize_working();
    }

    pub fn toggle_duet_side(&mut self, idx: usize) {
        let Some(line) = self.working.lines.get(idx) else {
            return;
        };
        let next = match line.duet {
            DuetSide::Left => DuetSide::Right,
            DuetSide::Right => DuetSide::Left,
        };
        self.push_undo();
        self.working.lines[idx].duet = next;
        self.finalize_working();
    }

    pub fn shift_all_timestamps(&mut self, delta_ms: i32) {
        if delta_ms == 0 {
            return;
        }
        self.push_undo();
        for line in &mut self.working.lines {
            if let Some(s) = line.start_ms {
                line.start_ms = Some(apply_delta_u32(s, delta_ms));
            }
            if let Some(e) = line.end_ms {
                line.end_ms = Some(apply_delta_u32(e, delta_ms));
            }
            for w in &mut line.words {
                w.start_ms = apply_delta_u32(w.start_ms, delta_ms);
                if let Some(we) = w.end_ms {
                    w.end_ms = Some(apply_delta_u32(we, delta_ms));
                }
                for syl in &mut w.syllables {
                    syl.start_ms = apply_delta_u32(syl.start_ms, delta_ms);
                    if let Some(se) = syl.end_ms {
                        syl.end_ms = Some(apply_delta_u32(se, delta_ms));
                    }
                }
            }
        }
        self.finalize_working();
        self.status_message = Some(format!("Shifted all timestamps by {delta_ms:+} ms"));
    }

    pub fn export(&self, format: LyricsExportFormat) -> String {
        export_lyrics(&self.working, format, &self.track_title, &self.track_artist)
    }

    fn clamp_selection(&mut self) {
        if self.working.lines.is_empty() {
            self.selected_line = 0;
            self.selected_word = None;
        } else {
            self.selected_line = self.selected_line.min(self.working.lines.len() - 1);
            if let Some(w) = self.selected_word {
                let wlen = self.working.lines[self.selected_line].words.len();
                self.selected_word = if wlen == 0 { None } else { Some(w.min(wlen - 1)) };
            }
        }
    }

    fn finalize_working(&mut self) {
        self.working.source = LyricsSource::UserImport;
        let has_syl = self
            .working
            .lines
            .iter()
            .any(|l| l.words.iter().any(|w| !w.syllables.is_empty()));
        let has_word = self.working.lines.iter().any(|l| !l.words.is_empty());
        let has_line = self.working.lines.iter().any(|l| l.start_ms.is_some());
        self.working.precision = if has_syl {
            TimingPrecision::Syllable
        } else if has_word {
            TimingPrecision::Word
        } else if has_line {
            TimingPrecision::Line
        } else {
            TimingPrecision::Plain
        };
        self.working.recompute_interludes();
        self.working.annotate_language();
    }
}

fn apply_delta_u32(base: u32, delta_ms: i32) -> u32 {
    let v = i64::from(base) + i64::from(delta_ms);
    v.clamp(0, i64::from(u32::MAX)) as u32
}

/// Formats milliseconds as `MM:SS.xx` for LRC/Enhanced LRC.
pub fn format_lrc_clock(ms: u32) -> String {
    let mins = ms / 60_000;
    let secs = (ms % 60_000) / 1_000;
    let cs = (ms % 1_000) / 10;
    format!("{mins:02}:{secs:02}.{cs:02}")
}

/// Formats milliseconds as `HH:MM:SS.mmm` for W3C TTML.
pub fn format_ttml_clock(ms: u32) -> String {
    let hours = ms / 3_600_000;
    let mins = (ms % 3_600_000) / 60_000;
    let secs = (ms % 60_000) / 1_000;
    let rem = ms % 1_000;
    format!("{hours:02}:{mins:02}:{secs:02}.{rem:03}")
}

/// Serializes `SyncedLyrics` into TTML, Enhanced LRC, standard LRC, or plain UTF-8 text.
pub fn export_lyrics(
    lyrics: &SyncedLyrics,
    format: LyricsExportFormat,
    title: &str,
    artist: &str,
) -> String {
    match format {
        LyricsExportFormat::Plain => lyrics
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        LyricsExportFormat::Lrc => {
            let mut out = String::new();
            if !title.trim().is_empty() {
                out.push_str(&format!("[ti:{}]\n", title.trim()));
            }
            if !artist.trim().is_empty() {
                out.push_str(&format!("[ar:{}]\n", artist.trim()));
            }
            if lyrics.offset_ms != 0 {
                out.push_str(&format!("[offset:{}]\n", lyrics.offset_ms));
            }
            for line in &lyrics.lines {
                if let Some(s) = line.start_ms {
                    out.push_str(&format!("[{}]{}\n", format_lrc_clock(s), line.text));
                } else {
                    out.push_str(&format!("{}\n", line.text));
                }
            }
            out
        }
        LyricsExportFormat::EnhancedLrc => {
            let mut out = String::new();
            if !title.trim().is_empty() {
                out.push_str(&format!("[ti:{}]\n", title.trim()));
            }
            if !artist.trim().is_empty() {
                out.push_str(&format!("[ar:{}]\n", artist.trim()));
            }
            if lyrics.offset_ms != 0 {
                out.push_str(&format!("[offset:{}]\n", lyrics.offset_ms));
            }
            for line in &lyrics.lines {
                let prefix = match line.start_ms {
                    Some(s) => format!("[{}]", format_lrc_clock(s)),
                    None => String::new(),
                };
                let duet_prefix = if line.duet == DuetSide::Right {
                    "v2: "
                } else {
                    ""
                };
                let bg_prefix = if line.role == VocalRole::Background {
                    "[bg:] "
                } else {
                    ""
                };
                if !line.words.is_empty() {
                    out.push_str(&prefix);
                    out.push_str(duet_prefix);
                    out.push_str(bg_prefix);
                    for (i, w) in line.words.iter().enumerate() {
                        if i > 0 {
                            out.push(' ');
                        }
                        out.push_str(&format!("<{}>{}", format_lrc_clock(w.start_ms), w.text));
                    }
                    out.push('\n');
                } else {
                    out.push_str(&format!("{prefix}{duet_prefix}{bg_prefix}{}\n", line.text));
                }
            }
            out
        }
        LyricsExportFormat::Ttml => {
            let mut out = String::from(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <tt xmlns=\"http://www.w3.org/ns/ttml\" xmlns:ttm=\"http://www.w3.org/ns/ttml#metadata\">\n\
                   <head>\n\
                     <metadata>\n\
                       <ttm:agent type=\"person\" xml:id=\"v1\"/>\n\
                       <ttm:agent type=\"other\" xml:id=\"v2\"/>\n\
                     </metadata>\n\
                   </head>\n\
                   <body>\n\
                     <div>\n",
            );
            for line in &lyrics.lines {
                let begin = format_ttml_clock(line.start_ms.unwrap_or(0));
                let end = format_ttml_clock(
                    line.end_ms
                        .unwrap_or_else(|| line.start_ms.unwrap_or(0).saturating_add(3_000)),
                );
                let agent = match line.duet {
                    DuetSide::Left => "v1",
                    DuetSide::Right => "v2",
                };
                let role_attr = if line.role == VocalRole::Background {
                    " ttm:role=\"x-bg\""
                } else {
                    ""
                };
                if !line.words.is_empty() {
                    out.push_str(&format!(
                        "      <p begin=\"{begin}\" end=\"{end}\" ttm:agent=\"{agent}\"{role_attr}>"
                    ));
                    for (i, w) in line.words.iter().enumerate() {
                        let wb = format_ttml_clock(w.start_ms);
                        let we = format_ttml_clock(w.end_ms.unwrap_or(w.start_ms + 300));
                        let space = if w.trailing_space || i + 1 < line.words.len() {
                            " "
                        } else {
                            ""
                        };
                        out.push_str(&format!(
                            "<span begin=\"{wb}\" end=\"{we}\">{}{}</span>",
                            xml_escape(&w.text),
                            space
                        ));
                    }
                    out.push_str("</p>\n");
                } else {
                    out.push_str(&format!(
                        "      <p begin=\"{begin}\" end=\"{end}\" ttm:agent=\"{agent}\"{role_attr}>{}</p>\n",
                        xml_escape(&line.text)
                    ));
                }
            }
            out.push_str("    </div>\n  </body>\n</tt>\n");
            out
        }
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}
