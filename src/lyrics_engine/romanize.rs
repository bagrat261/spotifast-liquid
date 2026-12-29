//! Clean-room MIT-licensed CJK & non-Latin romanization and Japanese furigana engine.
//!
//! Zero external dictionaries or network requests required:
//! - Korean (Hangul): exact algorithmic Unicode Jamo decomposition -> Revised Romanization.
//! - Japanese (Hiragana/Katakana + high-frequency lyrical Kanji vocabulary + ruby tags):
//!   Hepburn romaji AND structured `FuriganaSpan` readings for above-line rendering.
//! - Chinese (Han): compact high-frequency lyrical Pinyin mapping.
//! - Cyrillic: standard Latin transliteration.

use serde::{Deserialize, Serialize};

/// A surface text segment optionally annotated with a Japanese furigana reading above it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FuriganaSpan {
    pub surface: String,
    /// Hiragana reading placed above `surface` when `surface` contains Kanji.
    pub reading: Option<String>,
}

/// Primary writing script detected for a lyric line or song.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScriptKind {
    Latin,
    Japanese,
    Korean,
    Chinese,
    Cyrillic,
    Rtl,
}

/// Detects the dominant non-Latin script in `text`.
pub fn detect_script(text: &str) -> ScriptKind {
    let mut kana = 0usize;
    let mut han = 0usize;
    let mut hangul = 0usize;
    let mut cyrillic = 0usize;
    let mut rtl = 0usize;

    for c in text.chars() {
        let u = c as u32;
        if (0x3040..=0x309F).contains(&u) || (0x30A0..=0x30FF).contains(&u) {
            kana += 1;
        } else if (0xAC00..=0xD7A3).contains(&u) || (0x1100..=0x11FF).contains(&u) {
            hangul += 1;
        } else if (0x4E00..=0x9FFF).contains(&u) || (0x3400..=0x4DBF).contains(&u) {
            han += 1;
        } else if (0x0400..=0x04FF).contains(&u) {
            cyrillic += 1;
        } else if (0x0590..=0x08FF).contains(&u) {
            rtl += 1;
        }
    }

    if kana > 0 {
        ScriptKind::Japanese
    } else if hangul > 0 {
        ScriptKind::Korean
    } else if han > 0 {
        ScriptKind::Chinese
    } else if cyrillic > 0 {
        ScriptKind::Cyrillic
    } else if rtl > 0 {
        ScriptKind::Rtl
    } else {
        ScriptKind::Latin
    }
}

/// Returns whether a line benefits from romanization display.
pub fn needs_romanization(text: &str) -> bool {
    matches!(
        detect_script(text),
        ScriptKind::Japanese | ScriptKind::Korean | ScriptKind::Chinese | ScriptKind::Cyrillic
    )
}

/// Romanizes `text` into Latin letters when a supported non-Latin script is present.
/// Returns `None` for pure Latin/RTL lines without romanization mappings.
pub fn romanize_line(text: &str, song_script_hint: Option<ScriptKind>) -> Option<String> {
    let script = match detect_script(text) {
        ScriptKind::Chinese if song_script_hint == Some(ScriptKind::Japanese) => {
            ScriptKind::Japanese
        }
        other => other,
    };

    let out = match script {
        ScriptKind::Japanese => romanize_japanese(text),
        ScriptKind::Korean => romanize_korean(text),
        ScriptKind::Chinese => romanize_chinese(text),
        ScriptKind::Cyrillic => romanize_cyrillic(text),
        ScriptKind::Latin | ScriptKind::Rtl => return None,
    };
    let trimmed = out.trim().to_string();
    (!trimmed.is_empty() && trimmed != text.trim()).then_some(trimmed)
}

/// Generates structured Japanese furigana spans (supporting both explicit ruby syntax
/// `漢字(かんじ)` / `漢字[かんじ]` / `<ruby>漢字<rt>かんじ</rt></ruby>` and built-in
/// common lyrical Kanji vocabulary readings).
pub fn furigana_spans(text: &str) -> Vec<FuriganaSpan> {
    let mut spans: Vec<FuriganaSpan> = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut i = 0;

    while i < len {
        // Explicit `<ruby>base<rt>reading</rt></ruby>` inline notation
        if chars[i] == '<' {
            let tail: String = chars[i..].iter().collect();
            if let Some(after) = tail.strip_prefix("<ruby>") {
                if let Some((body, rest)) = after.split_once("</ruby>") {
                    if let Some((base, rt_rest)) = body.split_once("<rt>") {
                        if let Some((reading, _)) = rt_rest.split_once("</rt>") {
                            spans.push(FuriganaSpan {
                                surface: base.to_string(),
                                reading: Some(reading.to_string()),
                            });
                            let consumed = tail.len() - rest.len();
                            i += tail[..consumed].chars().count();
                            continue;
                        }
                    }
                }
            }
        }

        // Match longest built-in Japanese Kanji word / okurigana stem first (up to 4 chars)
        if is_han(chars[i]) {
            // Check explicit `漢字(かな)` inline ruby immediately after a Kanji run
            let mut k_end = i;
            while k_end < len && is_han(chars[k_end]) {
                k_end += 1;
            }
            if k_end < len && (chars[k_end] == '(' || chars[k_end] == '（' || chars[k_end] == '[') {
                let closer = match chars[k_end] {
                    '(' => ')',
                    '（' => '）',
                    _ => ']',
                };
                if let Some(rel_close) = chars[k_end + 1..].iter().position(|&c| c == closer) {
                    let reading: String = chars[k_end + 1..k_end + 1 + rel_close].iter().collect();
                    if !reading.is_empty() && reading.chars().all(is_kana) {
                        let surface: String = chars[i..k_end].iter().collect();
                        spans.push(FuriganaSpan {
                            surface,
                            reading: Some(reading),
                        });
                        i = k_end + 1 + rel_close + 1;
                        continue;
                    }
                }
            }

            // Contextual digit + counter reading (e.g. `9時` -> `じ`, `3分` -> `ふん`).
            if i > 0
                && is_digit_char(chars[i - 1])
                && let Some(counter_reading) = super::jp_kanji::lookup_jp_digit_counter(chars[i])
            {
                spans.push(FuriganaSpan {
                    surface: chars[i].to_string(),
                    reading: Some(counter_reading.to_string()),
                });
                i += 1;
                continue;
            }

            // Longest compound / okurigana stem match (2..=4 chars)
            let mut matched = false;
            for take in (2..=4.min(len - i)).rev() {
                let cand: String = chars[i..i + take].iter().collect();
                if let Some(reading) = super::jp_kanji::lookup_jp_compound(&cand) {
                    // Trim any shared trailing okurigana kana from both surface and reading so
                    // furigana sits strictly above the Kanji prefix (e.g. `照ら` / `てら` -> `照`[て] + `ら`).
                    let mut surf_chars: Vec<char> = cand.chars().collect();
                    let mut read_chars: Vec<char> = reading.chars().collect();
                    while surf_chars.len() > 1
                        && read_chars.len() > 1
                        && is_kana(*surf_chars.last().unwrap())
                        && surf_chars.last() == read_chars.last()
                    {
                        surf_chars.pop();
                        read_chars.pop();
                    }
                    let consumed = surf_chars.len();
                    spans.push(FuriganaSpan {
                        surface: surf_chars.into_iter().collect(),
                        reading: Some(read_chars.into_iter().collect()),
                    });
                    i += consumed;
                    matched = true;
                    break;
                }
            }
            if matched {
                continue;
            }

            // Single Kanji Joyo/lyrical reading fallback
            if let Some(reading) = super::jp_kanji::lookup_jp_single_kanji(chars[i]) {
                spans.push(FuriganaSpan {
                    surface: chars[i].to_string(),
                    reading: Some(reading.to_string()),
                });
                i += 1;
                continue;
            }
        }

        // Japanese kanji iteration mark `々`: repeat the previous kanji reading when available.
        if chars[i] == '々'
            && let Some(prev_reading) = spans.last().and_then(|s| s.reading.clone())
        {
            spans.push(FuriganaSpan {
                surface: "々".to_string(),
                reading: Some(prev_reading),
            });
            i += 1;
            continue;
        }

        // Accumulate plain/kana characters into the previous unannotated span.
        if let Some(last) = spans.last_mut()
            && last.reading.is_none()
        {
            last.surface.push(chars[i]);
        } else {
            spans.push(FuriganaSpan {
                surface: chars[i].to_string(),
                reading: None,
            });
        }
        i += 1;
    }

    spans
}

// ---------------------------------------------------------------------------
// Japanese: Kanji -> Kana + Hepburn Romaji
// ---------------------------------------------------------------------------

pub fn romanize_japanese(text: &str) -> String {
    let spans = furigana_spans(text);
    // Flatten into tagged tokens so we know where kanji stems ended and can
    // distinguish topic particle `は` (`wa`) from word-internal `は` (`ha`).
    let mut kana_line = String::with_capacity(text.len() * 2);
    let mut prev_was_kanji = false;

    for (idx, span) in spans.iter().enumerate() {
        let is_kanji_span = span.reading.is_some();
        let piece = span.reading.as_deref().unwrap_or(span.surface.as_str());

        if idx > 0 && is_kanji_span && !kana_line.ends_with(' ') && !prev_was_kanji {
            // Add clean word spacing before a new kanji word following particles/spaces/digits.
            let prev_char = kana_line.chars().last();
            if prev_char.is_some_and(|c| {
                matches!(c, 'の' | 'が' | 'を' | 'に' | 'で' | 'と' | 'へ' | 'も' | 'は')
                    || c.is_ascii_alphanumeric()
            }) {
                kana_line.push(' ');
            }
        }

        if !is_kanji_span {
            let pchars: Vec<char> = piece.chars().collect();
            for (pi, &ch) in pchars.iter().enumerate() {
                // Convert topic particle `は` -> `わ` (`wa`) when immediately following a
                // kanji noun or nominalizer `の`/`に`/`で`/`と` and followed by a space,
                // another kanji span, or end of clause.
                let next_is_boundary = if pi + 1 < pchars.len() {
                    let nc = pchars[pi + 1];
                    nc.is_whitespace() || nc.is_ascii_punctuation() || matches!(nc, '、' | '。')
                } else {
                    spans
                        .get(idx + 1)
                        .is_none_or(|next| next.reading.is_some() || next.surface.starts_with(' '))
                };
                let prev_is_topic_host = if pi == 0 {
                    prev_was_kanji
                } else {
                    matches!(pchars[pi - 1], 'の' | 'に' | 'で' | 'と' | 'れ' | 'こ' | 'そ')
                };

                if ch == 'は' && prev_is_topic_host && next_is_boundary {
                    if !kana_line.ends_with(' ') && !kana_line.is_empty() {
                        kana_line.push(' ');
                    }
                    kana_line.push('わ');
                    kana_line.push(' ');
                } else if matches!(ch, 'を' | 'が' | 'の')
                    && pi == 0
                    && prev_was_kanji
                    && (pi + 1 == pchars.len()
                        || pchars[pi + 1].is_whitespace()
                        || spans.get(idx + 1).is_some_and(|n| n.reading.is_some()))
                {
                    if !kana_line.ends_with(' ') && !kana_line.is_empty() {
                        kana_line.push(' ');
                    }
                    kana_line.push(ch);
                } else {
                    kana_line.push(ch);
                }
            }
        } else {
            kana_line.push_str(piece);
        }
        prev_was_kanji = is_kanji_span;
    }
    let rom = kana_to_hepburn(&kana_line);
    // Collapse any double spaces produced by boundary normalization.
    let mut cleaned = String::with_capacity(rom.len());
    let mut last_space = false;
    for ch in rom.chars() {
        if ch == ' ' {
            if !last_space && !cleaned.is_empty() {
                cleaned.push(' ');
                last_space = true;
            }
        } else {
            cleaned.push(ch);
            last_space = false;
        }
    }
    cleaned.trim().to_string()
}

/// Converts Hiragana and Katakana text into standard Hepburn romaji.
pub fn kana_to_hepburn(input: &str) -> String {
    // Normalize Katakana (U+30A1..=U+30F6) to Hiragana (U+3041..=U+3096) for unified lookup.
    let chars: Vec<char> = input
        .chars()
        .map(|c| {
            let u = c as u32;
            if (0x30A1..=0x30F6).contains(&u) {
                char::from_u32(u - 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect();

    let mut out = String::with_capacity(input.len() * 2);
    let len = chars.len();
    let mut i = 0;

    while i < len {
        let c = chars[i];
        // Small tsu (っ) doubles the following consonant (`ch` -> `tch`).
        if c == 'っ' {
            if let Some(next_rom) = peek_kana_romaji(&chars, i + 1) {
                if next_rom.starts_with("ch") {
                    out.push('t');
                } else if let Some(first) = next_rom.chars().next()
                    && first.is_ascii_alphabetic()
                {
                    out.push(first);
                }
            }
            i += 1;
            continue;
        }
        // Prolonged sound mark (ー) repeats preceding vowel.
        if c == 'ー' {
            if let Some(last) = out.chars().last()
                && matches!(last, 'a' | 'e' | 'i' | 'o' | 'u')
            {
                out.push(last);
            }
            i += 1;
            continue;
        }
        // Check 2-char digraph first (e.g. きゃ, しゅ, ちょ, ふぁ).
        if i + 1 < len {
            let pair = (c, chars[i + 1]);
            if let Some(rom) = lookup_kana_digraph(pair) {
                out.push_str(rom);
                i += 2;
                continue;
            }
        }
        if let Some(rom) = lookup_kana_single(c) {
            out.push_str(rom);
            i += 1;
            continue;
        }
        // Fullwidth space / punctuation normalization
        match c {
            '　' => out.push(' '),
            '、' => out.push_str(", "),
            '。' => out.push('.'),
            '「' | '」' => out.push('"'),
            '！' => out.push('!'),
            '？' => out.push('?'),
            _ => out.push(c),
        }
        i += 1;
    }
    out
}

fn peek_kana_romaji(chars: &[char], idx: usize) -> Option<&'static str> {
    if idx >= chars.len() {
        return None;
    }
    if idx + 1 < chars.len() {
        if let Some(d) = lookup_kana_digraph((chars[idx], chars[idx + 1])) {
            return Some(d);
        }
    }
    lookup_kana_single(chars[idx])
}

fn lookup_kana_digraph(pair: (char, char)) -> Option<&'static str> {
    Some(match pair {
        ('き', 'ゃ') => "kya", ('き', 'ゅ') => "kyu", ('き', 'ょ') => "kyo",
        ('し', 'ゃ') => "sha", ('し', 'ゅ') => "shu", ('し', 'ょ') => "sho",
        ('ち', 'ゃ') => "cha", ('ち', 'ゅ') => "chu", ('ち', 'ょ') => "cho",
        ('に', 'ゃ') => "nya", ('に', 'ゅ') => "nyu", ('に', 'ょ') => "nyo",
        ('ひ', 'ゃ') => "hya", ('ひ', 'ゅ') => "hyu", ('ひ', 'ょ') => "hyo",
        ('み', 'ゃ') => "mya", ('み', 'ゅ') => "myu", ('み', 'ょ') => "myo",
        ('り', 'ゃ') => "rya", ('り', 'ゅ') => "ryu", ('り', 'ょ') => "ryo",
        ('ぎ', 'ゃ') => "gya", ('ぎ', 'ゅ') => "gyu", ('ぎ', 'ょ') => "gyo",
        ('じ', 'ゃ') => "ja",  ('じ', 'ゅ') => "ju",  ('じ', 'ょ') => "jo",
        ('ぢ', 'ゃ') => "ja",  ('ぢ', 'ゅ') => "ju",  ('ぢ', 'ょ') => "jo",
        ('び', 'ゃ') => "bya", ('び', 'ゅ') => "byu", ('び', 'ょ') => "byo",
        ('ぴ', 'ゃ') => "pya", ('ぴ', 'ゅ') => "pyu", ('ぴ', 'ょ') => "pyo",
        ('ふ', 'ぁ') => "fa",  ('ふ', 'ぃ') => "fi",  ('ふ', 'ぇ') => "fe", ('ふ', 'ぉ') => "fo",
        ('て', 'ぃ') => "ti",  ('で', 'ぃ') => "di",  ('ゔ', 'ぁ') => "va", ('ゔ', 'ぃ') => "vi",
        ('ゔ', 'ぇ') => "ve",  ('ゔ', 'ぉ') => "vo",  ('う', 'ぃ') => "wi", ('う', 'ぇ') => "we",
        _ => return None,
    })
}

fn lookup_kana_single(c: char) -> Option<&'static str> {
    Some(match c {
        'あ' | 'ぁ' => "a",  'い' | 'ぃ' => "i",  'う' | 'ぅ' => "u",  'え' | 'ぇ' => "e",  'お' | 'ぉ' => "o",
        'か' => "ka", 'き' => "ki", 'く' => "ku", 'け' => "ke", 'こ' => "ko",
        'さ' => "sa", 'し' => "shi",'す' => "su", 'せ' => "se", 'そ' => "so",
        'た' => "ta", 'ち' => "chi",'つ' => "tsu",'て' => "te", 'と' => "to",
        'な' => "na", 'に' => "ni", 'ぬ' => "nu", 'ね' => "ne", 'の' => "no",
        'は' => "ha", 'ひ' => "hi", 'ふ' => "fu", 'へ' => "he", 'ほ' => "ho",
        'ま' => "ma", 'み' => "mi", 'む' => "mu", 'め' => "me", 'も' => "mo",
        'や' | 'ゃ' => "ya", 'ゆ' | 'ゅ' => "yu", 'よ' | 'ょ' => "yo",
        'ら' => "ra", 'り' => "ri", 'る' => "ru", 'れ' => "re", 'ろ' => "ro",
        'わ' | 'ゎ' => "wa", 'ゐ' => "wi", 'ゑ' => "we", 'を' => "o", 'ん' => "n",
        'が' => "ga", 'ぎ' => "gi", 'ぐ' => "gu", 'げ' => "ge", 'ご' => "go",
        'ざ' => "za", 'じ' => "ji", 'ず' => "zu", 'ぜ' => "ze", 'ぞ' => "zo",
        'だ' => "da", 'ぢ' => "ji", 'づ' => "zu", 'で' => "de", 'ど' => "do",
        'ば' => "ba", 'び' => "bi", 'ぶ' => "bu", 'べ' => "be", 'ぼ' => "bo",
        'ぱ' => "pa", 'ぴ' => "pi", 'ぷ' => "pu", 'ぺ' => "pe", 'ぽ' => "po",
        'ゔ' => "vu",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Korean: Algorithmic Unicode Hangul -> Revised Romanization
// ---------------------------------------------------------------------------

const HANGUL_INITIALS: [&str; 19] = [
    "g", "kk", "n", "d", "tt", "r", "m", "b", "pp", "s", "ss", "", "j", "jj", "ch", "k", "t",
    "p", "h",
];

const HANGUL_MEDIALS: [&str; 21] = [
    "a", "ae", "ya", "yae", "eo", "e", "yeo", "ye", "o", "wa", "wae", "oe", "yo", "u", "wo", "we",
    "wi", "yu", "eu", "ui", "i",
];

const HANGUL_FINALS: [&str; 28] = [
    "", "k", "k", "k", "n", "n", "n", "t", "l", "k", "m", "p", "l", "l", "p", "l", "m", "p", "p",
    "t", "t", "ng", "t", "t", "k", "t", "p", "t",
];

/// Converts Korean Hangul syllables (U+AC00..=U+D7A3) into Revised Romanization of Korean.
pub fn romanize_korean(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for c in input.chars() {
        let code = c as u32;
        if (0xAC00..=0xD7A3).contains(&code) {
            let s = code - 0xAC00;
            let initial = (s / 588) as usize;
            let medial = ((s % 588) / 28) as usize;
            let final_j = (s % 28) as usize;
            out.push_str(HANGUL_INITIALS[initial]);
            out.push_str(HANGUL_MEDIALS[medial]);
            out.push_str(HANGUL_FINALS[final_j]);
        } else {
            out.push(c);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Chinese: Compact High-Frequency Lyrical Hanzi -> Pinyin
// ---------------------------------------------------------------------------

pub fn romanize_chinese(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    let mut prev_pinyin = false;
    for c in input.chars() {
        if let Some(py) = lookup_zh_pinyin(c) {
            if prev_pinyin && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(py);
            prev_pinyin = true;
        } else {
            match c {
                '，' => {
                    out.push_str(", ");
                    prev_pinyin = false;
                }
                '。' => {
                    out.push('.');
                    prev_pinyin = false;
                }
                '！' => {
                    out.push('!');
                    prev_pinyin = false;
                }
                '？' => {
                    out.push('?');
                    prev_pinyin = false;
                }
                '　' => {
                    out.push(' ');
                    prev_pinyin = false;
                }
                _ => {
                    out.push(c);
                    prev_pinyin = false;
                }
            }
        }
    }
    out
}

fn lookup_zh_pinyin(c: char) -> Option<&'static str> {
    Some(match c {
        '我' => "wo", '你' => "ni", '他' => "ta", '她' => "ta", '们' | '們' => "men",
        '的' => "de", '是' => "shi", '不' => "bu", '在' => "zai", '有' => "you",
        '了' => "le", '就' => "jiu", '都' => "dou", '也' => "ye", '还' | '還' => "hai",
        '爱' | '愛' => "ai", '心' => "xin", '梦' | '夢' => "meng", '想' => "xiang",
        '念' => "nian", '忘' => "wang", '记' | '記' => "ji", '得' => "de",
        '天' => "tian", '空' => "kong", '星' => "xing", '月' => "yue", '亮' => "liang",
        '夜' => "ye", '晚' => "wan", '光' => "guang", '阳' | '陽' => "yang",
        '风' | '風' => "feng", '雨' => "yu", '雪' => "xue", '云' | '雲' => "yun",
        '花' => "hua", '海' => "hai", '山' => "shan", '水' => "shui", '火' => "huo",
        '泪' | '淚' => "lei", '笑' => "xiao", '哭' => "ku", '痛' => "tong",
        '说' | '說' => "shuo", '听' | '聽' => "ting", '看' => "kan", '见' | '見' => "jian",
        '走' => "zou", '来' | '來' => "lai", '去' => "qu", '回' => "hui", '留' => "liu",
        '等' => "deng", '待' => "dai", '给' | '給' => "gei", '让' | '讓' => "rang",
        '要' => "yao", '会' | '會' => "hui", '能' => "neng", '可' => "ke", '以' => "yi",
        '一' => "yi", '二' => "er", '三' => "san", '人' => "ren", '生' => "sheng",
        '世' => "shi", '界' => "jie", '时' | '時' => "shi", '间' | '間' => "jian",
        '年' => "nian", '日' => "ri", '今' => "jin", '明' => "ming", '昨' => "zuo",
        '永' => "yong", '远' | '遠' => "yuan", '近' => "jin", '长' | '長' => "chang",
        '手' => "shou", '眼' => "yan", '睛' => "jing", '声' | '聲' => "sheng",
        '音' => "yin", '歌' => "ge", '唱' => "chang", '路' => "lu", '城' => "cheng",
        '市' => "shi", '家' => "jia", '边' | '邊' => "bian", '里' | '裡' => "li",
        '中' => "zhong", '上' => "shang", '下' => "xia", '前' => "qian", '后' | '後' => "hou",
        '好' => "hao", '美' => "mei", '真' => "zhen", '假' => "jia", '大' => "da",
        '小' => "xiao", '多' => "duo", '少' => "shao", '太' => "tai", '很' => "hen",
        '最' => "zui", '再' => "zai", '只' => "zhi", '因' => "yin", '为' | '為' => "wei",
        '所' => "suo", '如' => "ru", '果' => "guo", '但' => "dan", '和' => "he",
        '与' | '與' => "yu", '无' | '無' => "wu", '法' => "fa", '懂' => "dong",
        '知' => "zhi", '道' => "dao", '怕' => "pa", '抱' => "bao", '紧' | '緊' => "jin",
        '放' => "fang", '开' | '開' => "kai", '关' | '關' => "guan", '飞' | '飛' => "fei",
        '落' => "luo", '碎' => "sui", '暖' => "nuan", '冷' => "leng", '黑' => "hei",
        '白' => "bai", '红' | '紅' => "hong", '蓝' | '藍' => "lan", '色' => "se",
        '春' => "chun", '夏' => "xia", '秋' => "qiu", '冬' => "dong", '谁' | '誰' => "shui",
        '什' => "shen", '么' | '麼' => "me", '那' => "na", '这' | '這' => "zhe",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// Cyrillic -> Standard Latin Transliteration
// ---------------------------------------------------------------------------

pub fn romanize_cyrillic(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for c in input.chars() {
        let rep = match c {
            'А' => "A", 'Б' => "B", 'В' => "V", 'Г' => "G", 'Д' => "D", 'Е' => "E", 'Ё' => "Yo",
            'Ж' => "Zh", 'З' => "Z", 'И' => "I", 'Й' => "Y", 'К' => "K", 'Л' => "L", 'М' => "M",
            'Н' => "N", 'О' => "O", 'П' => "P", 'Р' => "R", 'С' => "S", 'Т' => "T", 'У' => "U",
            'Ф' => "F", 'Х' => "Kh", 'Ц' => "Ts", 'Ч' => "Ch", 'Ш' => "Sh", 'Щ' => "Shch",
            'Ъ' => "", 'Ы' => "Y", 'Ь' => "", 'Э' => "E", 'Ю' => "Yu", 'Я' => "Ya",
            'а' => "a", 'б' => "b", 'в' => "v", 'г' => "g", 'д' => "d", 'е' => "e", 'ё' => "yo",
            'ж' => "zh", 'з' => "z", 'и' => "i", 'й' => "y", 'к' => "k", 'л' => "l", 'м' => "m",
            'н' => "n", 'о' => "o", 'п' => "p", 'р' => "r", 'с' => "s", 'т' => "t", 'у' => "u",
            'ф' => "f", 'х' => "kh", 'ц' => "ts", 'ч' => "ch", 'ш' => "sh", 'щ' => "shch",
            'ъ' => "", 'ы' => "y", 'ь' => "", 'э' => "e", 'ю' => "yu", 'я' => "ya",
            _ => {
                out.push(c);
                continue;
            }
        };
        out.push_str(rep);
    }
    out
}

fn is_han(c: char) -> bool {
    let u = c as u32;
    (0x4E00..=0x9FFF).contains(&u) || (0x3400..=0x4DBF).contains(&u)
}

fn is_kana(c: char) -> bool {
    let u = c as u32;
    (0x3040..=0x30FF).contains(&u) || c == 'ー'
}

fn is_digit_char(c: char) -> bool {
    c.is_ascii_digit() || ('０'..='９').contains(&c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn japanese_romanization_leaves_no_raw_kanji_on_real_lyrics() {
        let samples = [
            "照らしてって moonlight",
            "目を奪ってブルーライト",
            "ネオンサインが呼ぶ表裏",
            "連れ去って midnight",
            "血走った red eyes",
            "なんせ俺達の夜は忙しい",
            "さぁ鬼の居ぬ間に",
            "ガキの頃から夜が好きだった",
            "9時に寝るのは何か嫌だった",
            "なんと無くただ勿体無かった",
        ];
        for line in samples {
            let rom = romanize_japanese(line);
            assert!(
                !rom.chars().any(is_han),
                "raw Kanji remained in romanization of `{line}` -> `{rom}`"
            );
        }
        assert!(romanize_japanese("照らしてって moonlight").starts_with("terashitette"));
        assert!(romanize_japanese("目を奪ってブルーライト").contains("ubatte"));
        assert!(romanize_japanese("ネオンサインが呼ぶ表裏").contains("hyouri"));
        assert!(romanize_japanese("9時に寝るのは何か嫌だった").contains("9 ji"));
        assert!(romanize_japanese("なんせ俺達の夜は忙しい").contains("yoru wa isogashii"));
        assert!(romanize_japanese("なんと無くただ勿体無かった").contains("mottainakatta"));
    }
}
