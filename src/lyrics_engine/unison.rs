use std::time::Duration;

use reqwest::StatusCode;
use serde::Deserialize;

use super::super::{LyricsSource, SyncedLyrics, UnisonCredit, parse_ttml};
use super::{
    MAX_PROVIDER_BODY_BYTES, RetryAfterPolicy, endpoint_cooldown_active, parse_retry_after,
    primary_artist, read_response_body_capped, record_endpoint_cooldown, score_track_candidate,
};
use crate::lyrics::Query;

pub(super) const ENDPOINT: &str = "https://unison.betterlyrics.org/lyrics";
const MATCH_WINDOW_SECS: u32 = 2;

#[derive(Deserialize)]
struct LookupEnvelope {
    success: bool,
    data: LookupResponse,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LookupResponse {
    song: String,
    artist: String,
    album: Option<String>,
    duration: Option<u32>,
    matched_by: String,
    video_id: String,
    format: String,
    lyrics: String,
    submitter: Option<Submitter>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Submitter {
    key_id: String,
    display_name: String,
}

pub(super) async fn fetch(
    http: &reqwest::Client,
    endpoint: &str,
    query: &Query,
    tolerance_secs: u32,
) -> Result<Option<(SyncedLyrics, i32, Option<i32>)>, String> {
    let artist = primary_artist(&query.artist);
    let duration_secs = (u64::from(query.duration_ms) + 500) / 1000;
    // Out-of-range durations are ignored by the server, disabling its match filter.
    if !(1..=3600).contains(&duration_secs) || query.title.trim().is_empty() || artist.is_empty() {
        return Ok(None);
    }
    if endpoint_cooldown_active(endpoint) {
        return Err("Unison requested a pause before the next lookup".into());
    }
    let request = http.get(endpoint).timeout(Duration::from_secs(4)).query(&[
        ("song", query.title.as_str()),
        ("artist", artist.as_str()),
        ("duration", &duration_secs.to_string()),
    ]);
    let request = if query.album.trim().is_empty() {
        request
    } else {
        request.query(&[("album", &query.album)])
    };
    let response = request
        .send()
        .await
        .map_err(|e| format!("Unison request failed: {}", e.without_url()))?;
    match response.status() {
        StatusCode::NOT_FOUND => return Ok(None),
        StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
            let cooldown = match parse_retry_after(response.headers()) {
                RetryAfterPolicy::Absent => Duration::from_secs(30),
                RetryAfterPolicy::Wait(duration) | RetryAfterPolicy::TooLong(duration) => duration,
            };
            record_endpoint_cooldown(endpoint, cooldown);
            return Err(format!(
                "Unison returned HTTP {}",
                response.status().as_u16()
            ));
        }
        status if !status.is_success() => {
            return Err(format!("Unison returned HTTP {}", status.as_u16()));
        }
        _ => {}
    }
    let bytes = read_response_body_capped(response, MAX_PROVIDER_BODY_BYTES, "Unison").await?;
    let response: LookupEnvelope =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid Unison response")?;
    if !response.success {
        return Err("Unison lookup was unsuccessful".into());
    }
    Ok(parse_match(response.data, query, tolerance_secs))
}

fn parse_match(
    response: LookupResponse,
    query: &Query,
    tolerance_secs: u32,
) -> Option<(SyncedLyrics, i32, Option<i32>)> {
    if response.matched_by != "song_artist" || !response.format.eq_ignore_ascii_case("ttml") {
        return None;
    }
    let mut metadata = query.clone();
    // The single-lyric endpoint matches duration on the server and can omit it
    // from its response. Keep the duration delta unknown in that case.
    if response.duration == Some(0) {
        return None;
    }
    if response.duration.is_none() {
        if tolerance_secs < MATCH_WINDOW_SECS {
            return None;
        }
        metadata.duration_ms = 0;
    }
    let (score, delta) = score_track_candidate(
        &response.song,
        &response.artist,
        response.album.as_deref(),
        response.duration.map(|seconds| i64::from(seconds) * 1000),
        &metadata,
        tolerance_secs.min(MATCH_WINDOW_SECS),
        &[],
    )?;
    let submitter = response.submitter?;
    let credit = UnisonCredit {
        video_id: response.video_id,
        curator_id: submitter.key_id,
        curator_name: submitter
            .display_name
            .trim()
            .chars()
            .filter(|c| {
                !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
            })
            .take(80)
            .collect(),
    };
    if credit.curator_name.is_empty() {
        return None;
    }
    credit.links()?;
    let mut lyrics = parse_ttml(&response.lyrics, LyricsSource::Unison)?;
    let last_word = lyrics
        .lines
        .iter()
        .flat_map(|line| &line.words)
        .map(|word| word.end_ms.unwrap_or(word.start_ms).max(word.start_ms))
        .max()?;
    if !lyrics.has_word_sync()
        || last_word > query.duration_ms.saturating_add(MATCH_WINDOW_SECS * 1000)
    {
        return None;
    }
    lyrics.unison_credit = Some(credit);
    Some((lyrics, score, delta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const TIMED: &str = r#"<tt><body><div>
        <p begin="00:01.000" end="00:03.000"><span begin="00:01.000" end="00:01.400">Paper</span> <span begin="00:01.900" end="00:02.700">lantern</span></p>
        </div></body></tt>"#;

    fn query() -> Query {
        Query {
            title: "Paper Lantern".into(),
            artist: "Test Artist".into(),
            album: "Test Album".into(),
            duration_ms: 30_000,
        }
    }

    fn fixture() -> serde_json::Value {
        serde_json::json!({
            "song": "Paper Lantern",
            "artist": "Test Artist",
            "format": "ttml",
            "matchedBy": "song_artist",
            "videoId": "PaperLight1",
            "submitter": {"keyId": "1".repeat(64), "displayName": "Test Curator"},
            "lyrics": TIMED
        })
    }

    #[tokio::test]
    async fn reads_authentic_words_and_credit_from_documented_api_shape() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/lyrics", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                request.push(stream.read_u8().await.unwrap());
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8(request).unwrap();
            let path = request.split_whitespace().nth(1).unwrap();
            let url = reqwest::Url::parse(&format!("http://local{path}")).unwrap();
            assert_eq!(url.path(), "/lyrics");
            assert_eq!(
                url.query_pairs().collect::<Vec<_>>(),
                [
                    ("song".into(), "Paper Lantern".into()),
                    ("artist".into(), "Test Artist".into()),
                    ("duration".into(), "30".into()),
                    ("album".into(), "Test Album".into()),
                ],
            );
            let request = request.to_ascii_lowercase();
            assert!(!request.contains("\r\nauthorization:") && !request.contains("\r\ncookie:"));
            let body = serde_json::json!({"success": true, "data": fixture()}).to_string();
            stream.write_all(format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(), body,
            ).as_bytes()).await.unwrap();
        });
        let client = super::super::build_lyrics_http_client().unwrap();
        let (lyrics, _, delta) = fetch(&client, &endpoint, &query(), 5)
            .await
            .unwrap()
            .unwrap();
        server.await.unwrap();
        assert_eq!(delta, None);
        assert!(lyrics.has_word_sync());
        assert_eq!(lyrics.lines[0].words[0].start_ms, 1000);
        assert_eq!(lyrics.lines[0].words[1].start_ms, 1900);
        let saved: SyncedLyrics =
            serde_json::from_str(&serde_json::to_string(&lyrics).unwrap()).unwrap();
        let credit = saved.unison_credit.unwrap();
        let (song, curator) = credit.links().unwrap();
        assert_eq!(credit.curator_name, "Test Curator");
        assert_eq!(song, "https://unison.betterlyrics.org/song/PaperLight1");
        assert_eq!(
            curator,
            format!("https://unison.betterlyrics.org/curator/{}", "1".repeat(64))
        );
    }

    #[test]
    fn rejects_wrong_versions_line_only_and_missing_credit() {
        let check = |response| parse_match(serde_json::from_value(response).unwrap(), &query(), 5);
        for (key, value) in [
            ("song", serde_json::json!("Paper Lantern (Live)")),
            ("matchedBy", serde_json::json!("linked_video")),
            ("duration", serde_json::json!(36)),
            ("videoId", serde_json::json!("../redirect")),
            ("submitter", serde_json::Value::Null),
            (
                "lyrics",
                serde_json::json!(
                    r#"<tt><body><div><p begin="00:01.000" end="00:03.000">Paper lantern</p></div></body></tt>"#
                ),
            ),
        ] {
            let mut response = fixture();
            response[key] = value;
            assert!(check(response).is_none(), "unexpected match for {key}");
        }
    }
}
