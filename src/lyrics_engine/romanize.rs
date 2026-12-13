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

        // Match longest built-in Japanese Kanji word first (up to 4 chars)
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

            let mut matched = false;
            for take in (1..=4.min(len - i)).rev() {
                let cand: String = chars[i..i + take].iter().collect();
                if let Some(reading) = lookup_jp_kanji(&cand) {
                    spans.push(FuriganaSpan {
                        surface: cand,
                        reading: Some(reading.to_string()),
                    });
                    i += take;
                    matched = true;
                    break;
                }
            }
            if matched {
                continue;
            }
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
    let mut kana_line = String::with_capacity(text.len() * 2);
    for (idx, span) in spans.iter().enumerate() {
        let piece = span.reading.as_deref().unwrap_or(span.surface.as_str());
        if idx > 0 && span.reading.is_some() && !kana_line.ends_with(' ') {
            kana_line.push(' ');
        }
        kana_line.push_str(piece);
    }
    kana_to_hepburn(&kana_line)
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
        'わ' | 'ゎ' => "wa", 'ゐ' => "wi", 'ゑ' => "we", 'を' => "wo", 'ん' => "n",
        'が' => "ga", 'ぎ' => "gi", 'ぐ' => "gu", 'げ' => "ge", 'ご' => "go",
        'ざ' => "za", 'じ' => "ji", 'ず' => "zu", 'ぜ' => "ze", 'ぞ' => "zo",
        'だ' => "da", 'ぢ' => "ji", 'づ' => "zu", 'で' => "de", 'ど' => "do",
        'ば' => "ba", 'び' => "bi", 'ぶ' => "bu", 'べ' => "be", 'ぼ' => "bo",
        'ぱ' => "pa", 'ぴ' => "pi", 'ぷ' => "pu", 'ぺ' => "pe", 'ぽ' => "po",
        'ゔ' => "vu",
        _ => return None,
    })
}

/// Compact built-in high-frequency lyrical Japanese Kanji -> Hiragana reading table.
fn lookup_jp_kanji(word: &str) -> Option<&'static str> {
    Some(match word {
        // Common multi-kanji lyric words
        "世界" => "せかい",
        "未来" => "みらい",
        "過去" => "かこ",
        "現在" => "げんざい",
        "記憶" => "きおく",
        "笑顔" => "えがお",
        "言葉" => "ことば",
        "約束" => "やくそく",
        "奇跡" => "きせき",
        "運命" => "うんめい",
        "永遠" => "えいえん",
        "孤独" => "こどく",
        "希望" => "きぼう",
        "音楽" => "おんがく",
        "太陽" => "たいよう",
        "星空" => "ほしぞら",
        "夜空" => "よぞら",
        "青空" => "あおぞら",
        "夕焼け" => "ゆうやけ",
        "明日" => "あした",
        "昨日" => "きのう",
        "今日" => "きょう",
        "時間" => "じかん",
        "瞬間" => "しゅんかん",
        "季節" => "きせつ",
        "気持ち" => "きもち",
        "大切" => "たいせつ",
        "本当" => "ほんとう",
        "大丈夫" => "だいじょうぶ",
        "ありがとう" => "ありがとう",
        "さよなら" => "さよなら",
        "一人" => "ひとり",
        "二人" => "ふたり",
        "全部" => "ぜんぶ",
        "一緒" => "いっしょ",
        "魔法" => "まほう",
        "物語" => "ものがたり",
        "感情" => "かんじょう",
        "鼓動" => "こどう",
        "呼吸" => "こきゅう",
        "景色" => "けしき",
        "東京" => "とうきょう",
        "青春" => "せいしゅん",
        "恋愛" => "れんあい",
        "秘密" => "ひみつ",
        "理由" => "りゆう",
        "答え" => "こたえ",
        "名前" => "なまえ",
        "場所" => "ばしょ",
        "部屋" => "へや",
        "電車" => "でんしゃ",
        "階段" => "かいだん",
        "花火" => "はなび",
        // High-frequency single kanji in lyrics
        "愛" => "あい",
        "恋" => "こい",
        "心" => "こころ",
        "夢" => "ゆめ",
        "空" => "そら",
        "星" => "ほし",
        "月" => "つき",
        "夜" => "よる",
        "朝" => "あさ",
        "光" => "ひかり",
        "闇" => "やみ",
        "影" => "かげ",
        "風" => "かぜ",
        "雨" => "あめ",
        "雪" => "ゆき",
        "雲" => "くも",
        "花" => "はな",
        "桜" => "さくら",
        "海" => "うみ",
        "波" => "なみ",
        "川" => "かわ",
        "山" => "やま",
        "森" => "もり",
        "火" => "ひ",
        "水" => "みず",
        "涙" => "なみだ",
        "声" => "こえ",
        "歌" => "うた",
        "音" => "おと",
        "君" => "きみ",
        "僕" => "ぼく",
        "私" => "わたし",
        "俺" => "おれ",
        "誰" => "だれ",
        "何" => "なに",
        "人" => "ひと",
        "手" => "て",
        "目" => "め",
        "瞳" => "ひとみ",
        "唇" => "くちびる",
        "胸" => "むね",
        "肩" => "かた",
        "指" => "ゆび",
        "足" => "あし",
        "道" => "みち",
        "街" => "まち",
        "町" => "まち",
        "家" => "いえ",
        "窓" => "まど",
        "扉" => "とびら",
        "鍵" => "かぎ",
        "橋" => "はし",
        "時" => "とき",
        "今" => "いま",
        "日" => "ひ",
        "春" => "はる",
        "夏" => "なつ",
        "秋" => "あき",
        "冬" => "ふゆ",
        "白" => "しろ",
        "黒" => "くろ",
        "赤" => "あか",
        "青" => "あお",
        "色" => "いろ",
        "虹" => "にじ",
        "翼" => "つばさ",
        "鳥" => "とり",
        "命" => "いのち",
        "神" => "かみ",
        "嘘" => "うそ",
        "罪" => "つみ",
        "傷" => "きず",
        "痛" => "いた",
        "想" => "おも",
        "思" => "おも",
        "見" => "み",
        "聞" => "き",
        "運ぶ" => "はこぶ",
        "運" => "はこ",
        "聴" => "き",
        "言" => "い",
        "話" => "はな",
        "叫" => "さけ",
        "響" => "ひび",
        "輝" => "かがや",
        "咲" => "さ",
        "散" => "ち",
        "降" => "ふ",
        "吹" => "ふ",
        "流" => "なが",
        "走" => "はし",
        "歩" => "ある",
        "飛" => "と",
        "落" => "お",
        "消" => "き",
        "忘" => "わす",
        "覚" => "おぼ",
        "信" => "しん",
        "守" => "まも",
        "抱" => "だ",
        "泣" => "な",
        "笑" => "わら",
        "眠" => "ねむ",
        "目覚" => "めざ",
        "始" => "はじ",
        "終" => "お",
        "続" => "つづ",
        "変" => "か",
        "戻" => "もど",
        "探" => "さが",
        "待" => "ま",
        "会" => "あ",
        "届" => "とど",
        "越" => "こ",
        "願" => "ねが",
        "祈" => "いの",
        "知" => "し",
        "好" => "す",
        "優" => "やさ",
        "強" => "つよ",
        "弱" => "よわ",
        "遠" => "とお",
        "近" => "ちか",
        "高" => "たか",
        "深" => "ふか",
        "新" => "あたら",
        "古" => "ふる",
        "甘" => "あま",
        "熱" => "あつ",
        "冷" => "つめ",
        "寂" => "さみ",
        "悲" => "かな",
        "嬉" => "うれ",
        "楽" => "たの",
        "美" => "うつく",
        "静" => "しず",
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
