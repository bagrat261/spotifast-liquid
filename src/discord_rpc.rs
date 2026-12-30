//! Clean-room native Discord Rich Presence client over local IPC v1 (zero extra crates).
//!
//! Runs on a dedicated lightweight background thread (`spotifast-discord-rpc`) so the
//! `egui` UI thread never blocks on named pipes, Unix sockets, or reconnect backoff.
//! Never transmits tokens, credentials, local file paths, or account identifiers.

#[cfg(unix)]
use std::io::{self, Read, Write};
#[cfg(all(not(unix), test))]
use std::io::{self, Read};
#[cfg(not(any(unix, test)))]
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::experimental_prefs::DiscordRpcPrefs;

/// IPC opcode: initial version/client handshake.
pub const OP_HANDSHAKE: u32 = 0;
/// IPC opcode: JSON command/event frame.
pub const OP_FRAME: u32 = 1;
/// IPC opcode: graceful close.
pub const OP_CLOSE: u32 = 2;
/// IPC opcode: ping from Discord.
pub const OP_PING: u32 = 3;
/// IPC opcode: pong reply to Discord.
pub const OP_PONG: u32 = 4;

/// Maximum incoming IPC frame payload accepted (1 MiB safety cap).
const MAX_FRAME_LEN: usize = 1024 * 1024;
/// Maximum Unicode scalar characters Discord allows for `details`, `state`, and `large_text`.
const MAX_FIELD_CHARS: usize = 128;
/// Maximum byte length allowed for remote HTTPS artwork URLs.
const MAX_ART_URL_LEN: usize = 256;
/// Seek-drift threshold (ms) before re-sending timestamps for the same playing track.
const SEEK_DRIFT_THRESHOLD_MS: i64 = 2_500;
/// Bounded reconnect backoff schedule when Discord Desktop is not running.
const RECONNECT_BACKOFF: [Duration; 3] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
];
/// Maximum total time spent waiting on a single Discord IPC request/ack exchange.
const IPC_IO_TIMEOUT: Duration = Duration::from_secs(5);
/// Short cap for best-effort clear/close writes during shutdown so teardown never hangs.
const IPC_SHUTDOWN_CLOSE_TIMEOUT: Duration = Duration::from_millis(250);
/// Built-in fallback Discord Application ID for Spotifast Liquid.
const FALLBACK_APP_ID: &str = "1587250520437825550";

/// Returns the default Discord Application ID, honoring `SPOTIFAST_DISCORD_APP_ID` when
/// provided as a non-empty compile-time environment variable.
pub fn default_app_id() -> &'static str {
    match option_env!("SPOTIFAST_DISCORD_APP_ID") {
        Some(id) if !id.trim().is_empty() => id.trim(),
        _ => FALLBACK_APP_ID,
    }
}

/// Resolves the active Discord Application ID from user preferences or the built-in default.
/// Custom IDs are accepted only when non-empty and composed of ASCII digits.
pub fn effective_app_id(prefs: &DiscordRpcPrefs) -> String {
    let trimmed = prefs.custom_app_id.trim();
    if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
        trimmed.to_owned()
    } else {
        default_app_id().to_owned()
    }
}

/// Live connection state displayed in Settings (non-blocking snapshot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RpcStatus {
    Disabled,
    WaitingForDiscord,
    Connected,
    Error(String),
}

impl RpcStatus {
    pub fn label(&self) -> String {
        match self {
            Self::Disabled => "Disabled".to_owned(),
            Self::WaitingForDiscord => "Waiting for Discord".to_owned(),
            Self::Connected => "Connected".to_owned(),
            Self::Error(err) => format!("Disconnected ({err})"),
        }
    }
}

/// Privacy-safe playback metadata sent to Discord Rich Presence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceTrack {
    pub uri: String,
    pub title: String,
    pub artists_label: String,
    pub album_name: String,
    pub art_url: Option<String>,
    pub position_ms: u32,
    pub duration_ms: u32,
    pub playing: bool,
    pub is_episode: bool,
}

/// Desired presence state pushed from the UI/app thread to the background worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceUpdate {
    pub track: Option<PresenceTrack>,
    pub prefs: DiscordRpcPrefs,
    pub now_unix_ms: i64,
}

impl PresenceUpdate {
    pub fn now_unix_ms() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)
    }
}

/// Encodes a Discord Local IPC v1 frame: `[opcode: u32 LE][len: u32 LE][utf8 payload]`.
pub fn encode_frame(opcode: u32, payload: &str) -> Vec<u8> {
    let bytes = payload.as_bytes();
    let mut out = Vec::with_capacity(8 + bytes.len());
    out.extend_from_slice(&opcode.to_le_bytes());
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

/// Decodes an 8-byte little-endian Discord Local IPC header into `(opcode, payload_len)`.
pub fn decode_frame_header(header: &[u8; 8]) -> (u32, u32) {
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    (opcode, len)
}

#[cfg(test)]
fn read_frame(stream: &mut impl Read) -> io::Result<(u32, String)> {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header)?;
    let (opcode, len) = decode_frame_header(&header);
    let len = len as usize;
    if len > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("IPC frame too large: {len} bytes"),
        ));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact(&mut buf)?;
    let body = String::from_utf8(buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok((opcode, body))
}

/// Truncates `text` cleanly on a UTF-8 char boundary to at most `max_chars` characters,
/// trims surrounding whitespace, and pads 1-character values to 2 characters so Discord
/// accepts the field.
pub fn sanitize_field(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out: String = if trimmed.chars().count() > max_chars {
        if max_chars <= 1 {
            trimmed.chars().take(max_chars).collect()
        } else {
            let mut s: String = trimmed.chars().take(max_chars - 1).collect();
            s.push('…');
            s
        }
    } else {
        trimmed.to_owned()
    };
    if out.chars().count() == 1 {
        out.push(' ');
    }
    out
}

/// Formats the `state` field, appending ` · Paused` when paused without exceeding 128 chars.
fn format_state_field(artists: &str, playing: bool) -> String {
    const PAUSED_SUFFIX: &str = " · Paused";
    if playing {
        return sanitize_field(artists, MAX_FIELD_CHARS);
    }
    let trimmed = artists.trim();
    if trimmed.is_empty() {
        return "Paused".to_owned();
    }
    let suffix_chars = PAUSED_SUFFIX.chars().count();
    let max_artist = MAX_FIELD_CHARS.saturating_sub(suffix_chars);
    let artist_part = if trimmed.chars().count() > max_artist {
        let mut s: String = trimmed.chars().take(max_artist.saturating_sub(1)).collect();
        s.push('…');
        s
    } else {
        trimmed.to_owned()
    };
    format!("{artist_part}{PAUSED_SUFFIX}")
}

/// Converts a Spotify track or episode URI into an `open.spotify.com` HTTPS URL.
pub fn spotify_open_url(uri: &str) -> Option<String> {
    let (kind, id) = if let Some(id) = uri.strip_prefix("spotify:track:") {
        ("track", id)
    } else if let Some(id) = uri.strip_prefix("spotify:episode:") {
        ("episode", id)
    } else {
        return None;
    };
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(format!("https://open.spotify.com/{kind}/{id}"))
}

/// Select an external cover Discord can load, including the smaller candidate
/// when the main cover only exists on this computer.
pub(crate) fn select_activity_art(
    primary: Option<&str>,
    alternative: Option<&str>,
) -> Option<String> {
    primary
        .and_then(activity_art_url)
        .or_else(|| alternative.and_then(activity_art_url))
}

fn activity_art_url(raw: &str) -> Option<String> {
    if let Some(image_id) = raw.strip_prefix("spotify:image:")
        && image_id.len() == 40
        && image_id.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Some(format!(
            "https://i.scdn.co/image/{}",
            image_id.to_ascii_lowercase()
        ));
    }
    if !raw.starts_with("https://") || raw.len() > MAX_ART_URL_LEN {
        return None;
    }
    let url = reqwest::Url::parse(raw).ok()?;
    let domain = url.domain()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || !domain.contains('.')
        || domain.ends_with(".localhost")
        || domain.ends_with(".local")
    {
        return None;
    }
    Some(raw.to_owned())
}

/// Builds the JSON body for a Discord `SET_ACTIVITY` command.
///
/// Clears presence (`"activity": null`) when disabled, stopped, or paused with
/// `show_when_paused == false`.
pub fn build_set_activity_payload(
    pid: u32,
    nonce: u64,
    track: Option<&PresenceTrack>,
    prefs: &DiscordRpcPrefs,
    now_unix_ms: i64,
) -> Value {
    let nonce_str = nonce.to_string();
    let Some(track) = track else {
        return json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": pid, "activity": Value::Null },
            "nonce": nonce_str,
        });
    };
    if !prefs.enabled || (!track.playing && !prefs.show_when_paused) {
        return json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": pid, "activity": Value::Null },
            "nonce": nonce_str,
        });
    }

    let details = {
        let s = sanitize_field(&track.title, MAX_FIELD_CHARS);
        if s.is_empty() {
            if track.is_episode {
                "Podcast".to_owned()
            } else {
                "Spotify".to_owned()
            }
        } else {
            s
        }
    };
    let state = format_state_field(&track.artists_label, track.playing);

    let mut activity = serde_json::Map::new();
    // Type 2 = Listening (Spotify-style presence).
    activity.insert("type".to_owned(), json!(2));
    activity.insert("details".to_owned(), json!(details));
    if state.chars().count() >= 2 {
        activity.insert("state".to_owned(), json!(state));
    }

    // Only include timestamps while actively playing so the progress bar freezes on pause.
    if track.playing && track.duration_ms > 0 {
        let start = now_unix_ms.saturating_sub(i64::from(track.position_ms));
        let end = start.saturating_add(i64::from(track.duration_ms));
        activity.insert("timestamps".to_owned(), json!({ "start": start, "end": end }));
    }

    let mut assets = serde_json::Map::new();
    if let Some(url) = track.art_url.as_deref().and_then(activity_art_url) {
        assets.insert("large_image".to_owned(), json!(url));
    }
    let album_text = sanitize_field(&track.album_name, MAX_FIELD_CHARS);
    if album_text.chars().count() >= 2 {
        assets.insert("large_text".to_owned(), json!(album_text));
    }
    if !assets.is_empty() {
        activity.insert("assets".to_owned(), Value::Object(assets));
    }

    if prefs.show_spotify_button
        && let Some(url) = spotify_open_url(&track.uri)
    {
        activity.insert(
            "buttons".to_owned(),
            json!([{ "label": "Open in Spotify", "url": url }]),
        );
    }

    json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": pid, "activity": Value::Object(activity) },
        "nonce": nonce_str,
    })
}

/// Snapshot of the last successfully transmitted presence update for deduplication.
#[derive(Clone, Debug)]
struct SentState {
    app_id: String,
    prefs: DiscordRpcPrefs,
    track: Option<PresenceTrack>,
    sent_at: Instant,
}

fn should_send_update(last: Option<&SentState>, next: &PresenceUpdate, now_mono: Instant) -> bool {
    let Some(last) = last else {
        return true;
    };
    let next_app_id = effective_app_id(&next.prefs);
    if last.app_id != next_app_id || last.prefs != next.prefs {
        return true;
    }
    match (&last.track, &next.track) {
        (None, None) => false,
        (Some(prev), Some(curr)) => {
            if prev.uri != curr.uri
                || prev.playing != curr.playing
                || prev.title != curr.title
                || prev.artists_label != curr.artists_label
                || prev.album_name != curr.album_name
                || prev.art_url != curr.art_url
                || prev.duration_ms != curr.duration_ms
                || prev.is_episode != curr.is_episode
            {
                return true;
            }
            if !curr.playing {
                return false;
            }
            let elapsed_ms = now_mono
                .saturating_duration_since(last.sent_at)
                .as_millis() as i64;
            let expected_pos = i64::from(prev.position_ms).saturating_add(elapsed_ms);
            (i64::from(curr.position_ms) - expected_pos).abs() > SEEK_DRIFT_THRESHOLD_MS
        }
        _ => true,
    }
}

struct ShutdownSignal {
    flag: AtomicBool,
    #[cfg(windows)]
    event: win_pipe::WinEvent,
}

impl ShutdownSignal {
    fn new() -> io::Result<Self> {
        Ok(Self {
            flag: AtomicBool::new(false),
            #[cfg(windows)]
            event: win_pipe::WinEvent::new_manual_reset()?,
        })
    }

    fn signal(&self) {
        self.flag.store(true, Ordering::Release);
        #[cfg(windows)]
        self.event.set();
    }

    fn is_signaled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }
}

#[cfg(windows)]
mod win_pipe {
    use std::ffi::c_void;
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use std::time::Instant;

    use super::ShutdownSignal;

    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;

    const ERROR_IO_PENDING: u32 = 997;
    const ERROR_BROKEN_PIPE: u32 = 109;
    const ERROR_PIPE_NOT_CONNECTED: u32 = 233;

    const WAIT_OBJECT_0: u32 = 0;
    const WAIT_TIMEOUT: u32 = 258;

    #[repr(C)]
    struct Overlapped {
        internal: usize,
        internal_high: usize,
        offset: u32,
        offset_high: u32,
        h_event: *mut c_void,
    }

    impl Overlapped {
        fn new(h_event: *mut c_void) -> Self {
            Self {
                internal: 0,
                internal_high: 0,
                offset: 0,
                offset_high: 0,
                h_event,
            }
        }
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(
            lpFileName: *const u16,
            dwDesiredAccess: u32,
            dwShareMode: u32,
            lpSecurityAttributes: *mut c_void,
            dwCreationDisposition: u32,
            dwFlagsAndAttributes: u32,
            hTemplateFile: *mut c_void,
        ) -> *mut c_void;
        fn ReadFile(
            hFile: *mut c_void,
            lpBuffer: *mut u8,
            nNumberOfBytesToRead: u32,
            lpNumberOfBytesRead: *mut u32,
            lpOverlapped: *mut Overlapped,
        ) -> i32;
        fn WriteFile(
            hFile: *mut c_void,
            lpBuffer: *const u8,
            nNumberOfBytesToWrite: u32,
            lpNumberOfBytesWritten: *mut u32,
            lpOverlapped: *mut Overlapped,
        ) -> i32;
        fn GetOverlappedResult(
            hFile: *mut c_void,
            lpOverlapped: *const Overlapped,
            lpNumberOfBytesTransferred: *mut u32,
            bWait: i32,
        ) -> i32;
        fn PeekNamedPipe(
            pipe: *mut c_void,
            buffer: *mut c_void,
            buffer_size: u32,
            read: *mut u32,
            available: *mut u32,
            remaining: *mut u32,
        ) -> i32;
        fn CancelIoEx(hFile: *mut c_void, lpOverlapped: *const Overlapped) -> i32;
        fn CreateEventW(
            lpEventAttributes: *mut c_void,
            bManualReset: i32,
            bInitialState: i32,
            lpName: *const u16,
        ) -> *mut c_void;
        fn SetEvent(hEvent: *mut c_void) -> i32;
        fn ResetEvent(hEvent: *mut c_void) -> i32;
        fn WaitForSingleObject(hHandle: *mut c_void, dwMilliseconds: u32) -> u32;
        fn WaitForMultipleObjects(
            nCount: u32,
            lpHandles: *const *mut c_void,
            bWaitAll: i32,
            dwMilliseconds: u32,
        ) -> u32;
        fn CloseHandle(hObject: *mut c_void) -> i32;
        fn GetLastError() -> u32;
    }

    #[cfg(test)]
    pub(super) fn read_sync(handle: *mut c_void, buf: &mut [u8]) -> i32 {
        let mut read = 0u32;
        unsafe {
            ReadFile(
                handle,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read,
                ptr::null_mut(),
            )
        }
    }

    #[cfg(test)]
    pub(super) fn write_sync(handle: *mut c_void, buf: &[u8]) -> i32 {
        let mut written = 0u32;
        unsafe {
            WriteFile(
                handle,
                buf.as_ptr(),
                buf.len() as u32,
                &mut written,
                ptr::null_mut(),
            )
        }
    }

    pub(super) struct WinEvent {
        handle: *mut c_void,
    }

    // SAFETY: Win32 event handles are kernel objects safe to share/signal across threads.
    unsafe impl Send for WinEvent {}
    unsafe impl Sync for WinEvent {}

    impl WinEvent {
        pub(super) fn new_manual_reset() -> io::Result<Self> {
            let handle = unsafe { CreateEventW(ptr::null_mut(), 1, 0, ptr::null()) };
            if handle.is_null() {
                Err(io::Error::last_os_error())
            } else {
                Ok(Self { handle })
            }
        }

        pub(super) fn set(&self) {
            unsafe {
                let _ = SetEvent(self.handle);
            }
        }

        pub(super) fn reset(&self) {
            unsafe {
                let _ = ResetEvent(self.handle);
            }
        }

        pub(super) fn raw(&self) -> *mut c_void {
            self.handle
        }
    }

    impl Drop for WinEvent {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }

    pub(super) struct WinPipe {
        handle: *mut c_void,
        io_event: WinEvent,
    }

    // SAFETY: The pipe handle is owned exclusively by one worker stream at a time.
    unsafe impl Send for WinPipe {}

    impl WinPipe {
        pub(super) fn peer_alive(&self) -> bool {
            // SAFETY: the worker owns this open pipe, with no operation pending.
            // No data is requested and all optional output pointers are null.
            unsafe {
                use std::ptr::null_mut;
                PeekNamedPipe(self.handle, null_mut(), 0, null_mut(), null_mut(), null_mut()) != 0
            }
        }

        pub(super) fn open(path: &str) -> io::Result<Self> {
            let wide: Vec<u16> = std::ffi::OsStr::new(path)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let handle = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    ptr::null_mut(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE || handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let io_event = match WinEvent::new_manual_reset() {
                Ok(ev) => ev,
                Err(err) => {
                    unsafe {
                        let _ = CloseHandle(handle);
                    }
                    return Err(err);
                }
            };
            Ok(Self { handle, io_event })
        }

        fn wait_overlapped(
            &self,
            overlapped: *mut Overlapped,
            deadline: Instant,
            shutdown: Option<&ShutdownSignal>,
            timeout_msg: &'static str,
            eof_on_broken_pipe: bool,
        ) -> io::Result<usize> {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let timeout_ms = remaining.as_millis().min((u32::MAX - 1) as u128) as u32;
            let wait_res = if let Some(sig) = shutdown {
                let handles = [self.io_event.raw(), sig.event.raw()];
                unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, timeout_ms) }
            } else {
                unsafe { WaitForSingleObject(self.io_event.raw(), timeout_ms) }
            };

            let mut transferred: u32 = 0;
            if wait_res == WAIT_OBJECT_0 {
                let ok = unsafe {
                    GetOverlappedResult(self.handle, overlapped, &mut transferred, 0)
                };
                if ok != 0 {
                    return Ok(transferred as usize);
                }
                let err = unsafe { GetLastError() };
                if eof_on_broken_pipe
                    && (err == ERROR_BROKEN_PIPE || err == ERROR_PIPE_NOT_CONNECTED)
                {
                    return Ok(0);
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }

            // Cancel pending I/O and synchronously wait for completion so the kernel
            // is guaranteed finished touching `overlapped` and caller's buffer before return.
            unsafe {
                let _ = CancelIoEx(self.handle, overlapped);
                let _ = GetOverlappedResult(self.handle, overlapped, &mut transferred, 1);
            }

            if shutdown.is_some() && wait_res == WAIT_OBJECT_0 + 1 {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Discord IPC shutdown",
                ));
            }
            if wait_res == WAIT_TIMEOUT {
                return Err(io::Error::new(io::ErrorKind::TimedOut, timeout_msg));
            }
            Err(io::Error::last_os_error())
        }

        pub(super) fn read_with_deadline(
            &mut self,
            buf: &mut [u8],
            deadline: Instant,
            shutdown: Option<&ShutdownSignal>,
        ) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            if shutdown.is_some_and(ShutdownSignal::is_signaled) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Discord IPC shutdown",
                ));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Discord IPC read timed out",
                ));
            }

            self.io_event.reset();
            // Keep the storage alive without borrowing it while Windows writes to it.
            let mut storage = Overlapped::new(self.io_event.raw());
            let overlapped = &raw mut storage;
            let mut transferred: u32 = 0;
            let to_read = buf.len().min(u32::MAX as usize) as u32;
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    buf.as_mut_ptr(),
                    to_read,
                    &mut transferred,
                    overlapped,
                )
            };
            if ok != 0 {
                return Ok(transferred as usize);
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_BROKEN_PIPE || err == ERROR_PIPE_NOT_CONNECTED {
                return Ok(0);
            }
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            self.wait_overlapped(
                overlapped,
                deadline,
                shutdown,
                "Discord IPC read timed out",
                true,
            )
        }

        pub(super) fn write_with_deadline(
            &mut self,
            buf: &[u8],
            deadline: Instant,
            shutdown: Option<&ShutdownSignal>,
        ) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            if shutdown.is_some_and(ShutdownSignal::is_signaled) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Discord IPC shutdown",
                ));
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "Discord IPC write timed out",
                ));
            }

            self.io_event.reset();
            // Keep the storage alive without borrowing it while Windows writes to it.
            let mut storage = Overlapped::new(self.io_event.raw());
            let overlapped = &raw mut storage;
            let mut transferred: u32 = 0;
            let to_write = buf.len().min(u32::MAX as usize) as u32;
            let ok = unsafe {
                WriteFile(
                    self.handle,
                    buf.as_ptr(),
                    to_write,
                    &mut transferred,
                    overlapped,
                )
            };
            if ok != 0 {
                return Ok(transferred as usize);
            }
            let err = unsafe { GetLastError() };
            if err == ERROR_BROKEN_PIPE || err == ERROR_PIPE_NOT_CONNECTED {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "Discord IPC pipe closed",
                ));
            }
            if err != ERROR_IO_PENDING {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            self.wait_overlapped(
                overlapped,
                deadline,
                shutdown,
                "Discord IPC write timed out",
                false,
            )
        }
    }

    impl Drop for WinPipe {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.handle);
            }
        }
    }
}

/// Platform-local IPC stream (Windows named pipe or Unix domain socket).
enum IpcStream {
    #[cfg(windows)]
    Pipe(win_pipe::WinPipe),
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
}

impl IpcStream {
    fn write_all_with_deadline(
        &mut self,
        mut buf: &[u8],
        deadline: Instant,
        shutdown: Option<&ShutdownSignal>,
    ) -> io::Result<()> {
        while !buf.is_empty() {
            if shutdown.is_some_and(ShutdownSignal::is_signaled) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Discord IPC shutdown",
                ));
            }
            let written = match self {
                #[cfg(windows)]
                Self::Pipe(pipe) => pipe.write_with_deadline(buf, deadline, shutdown)?,
                #[cfg(unix)]
                Self::Unix(stream) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "Discord IPC write timed out",
                        ));
                    }
                    let _ = stream.set_write_timeout(Some(remaining));
                    stream.write(buf)?
                }
            };
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "Discord IPC write returned 0 bytes",
                ));
            }
            buf = &buf[written..];
        }
        #[cfg(unix)]
        if let Self::Unix(stream) = self {
            stream.flush()?;
        }
        Ok(())
    }

    fn read_exact_with_deadline(
        &mut self,
        mut buf: &mut [u8],
        deadline: Instant,
        shutdown: Option<&ShutdownSignal>,
    ) -> io::Result<()> {
        while !buf.is_empty() {
            if shutdown.is_some_and(ShutdownSignal::is_signaled) {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Discord IPC shutdown",
                ));
            }
            let n = match self {
                #[cfg(windows)]
                Self::Pipe(pipe) => pipe.read_with_deadline(buf, deadline, shutdown)?,
                #[cfg(unix)]
                Self::Unix(stream) => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "Discord IPC read timed out",
                        ));
                    }
                    let _ = stream.set_read_timeout(Some(remaining));
                    stream.read(buf)?
                }
            };
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Discord IPC closed stream",
                ));
            }
            buf = &mut buf[n..];
        }
        Ok(())
    }
}

fn write_frame_with_deadline(
    stream: &mut IpcStream,
    opcode: u32,
    payload: &str,
    deadline: Instant,
    shutdown: Option<&ShutdownSignal>,
) -> io::Result<()> {
    let frame = encode_frame(opcode, payload);
    stream.write_all_with_deadline(&frame, deadline, shutdown)
}

fn read_frame_with_deadline(
    stream: &mut IpcStream,
    deadline: Instant,
    shutdown: Option<&ShutdownSignal>,
) -> io::Result<(u32, String)> {
    let mut header = [0u8; 8];
    stream.read_exact_with_deadline(&mut header, deadline, shutdown)?;
    let (opcode, len) = decode_frame_header(&header);
    let len = len as usize;
    if len > MAX_FRAME_LEN {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("IPC frame too large: {len} bytes"),
        ));
    }
    let mut buf = vec![0u8; len];
    stream.read_exact_with_deadline(&mut buf, deadline, shutdown)?;
    let body = String::from_utf8(buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok((opcode, body))
}

#[cfg(windows)]
fn connect_discord_ipc() -> io::Result<IpcStream> {
    let mut last_err = io::Error::new(io::ErrorKind::NotFound, "Discord IPC pipe not found");
    for i in 0..10 {
        let path = format!(r"\\.\pipe\discord-ipc-{i}");
        match win_pipe::WinPipe::open(&path) {
            Ok(pipe) => return Ok(IpcStream::Pipe(pipe)),
            Err(err) => last_err = err,
        }
    }
    Err(last_err)
}

#[cfg(unix)]
fn connect_discord_ipc() -> io::Result<IpcStream> {
    let mut roots: Vec<String> = Vec::new();
    for var in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Ok(val) = std::env::var(var)
            && !val.trim().is_empty()
        {
            roots.push(val.trim_end_matches('/').to_owned());
        }
    }
    roots.push("/tmp".to_owned());

    let mut last_err = io::Error::new(io::ErrorKind::NotFound, "Discord IPC socket not found");
    for root in roots {
        for i in 0..10 {
            let path = format!("{root}/discord-ipc-{i}");
            match std::os::unix::net::UnixStream::connect(&path) {
                Ok(stream) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                    return Ok(IpcStream::Unix(stream));
                }
                Err(err) => last_err = err,
            }
        }
    }
    Err(last_err)
}

#[cfg(not(any(windows, unix)))]
fn connect_discord_ipc() -> io::Result<IpcStream> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Discord IPC is not supported on this platform",
    ))
}

fn send_and_ack(
    stream: &mut IpcStream,
    opcode: u32,
    payload: &str,
    timeout: Duration,
    shutdown: &ShutdownSignal,
) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    write_frame_with_deadline(stream, opcode, payload, deadline, Some(shutdown))?;
    loop {
        let (reply_op, body) = read_frame_with_deadline(stream, deadline, Some(shutdown))?;
        match reply_op {
            OP_PING => {
                write_frame_with_deadline(stream, OP_PONG, &body, deadline, Some(shutdown))?;
            }
            OP_CLOSE => {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionAborted,
                    "Discord closed IPC connection",
                ));
            }
            _ => return Ok(()),
        }
    }
}

struct SharedState {
    latest: Option<PresenceUpdate>,
    generation: u64,
    shutdown: bool,
}

/// Non-blocking handle owned by `App` that drives the `spotifast-discord-rpc` worker thread.
pub struct DiscordRpcClient {
    shared: Option<Arc<(Mutex<SharedState>, Condvar)>>,
    shutdown_signal: Option<Arc<ShutdownSignal>>,
    status: Arc<Mutex<RpcStatus>>,
    last_submitted: Option<SentState>,
}

impl DiscordRpcClient {
    /// Creates a no-op client (used in headless unit tests so tests never touch Discord).
    pub fn disabled() -> Self {
        Self {
            shared: None,
            shutdown_signal: None,
            status: Arc::new(Mutex::new(RpcStatus::Disabled)),
            last_submitted: None,
        }
    }

    /// Spawns the dedicated `spotifast-discord-rpc` background worker thread.
    pub fn spawn() -> Self {
        let shared = Arc::new((
            Mutex::new(SharedState {
                latest: None,
                generation: 0,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let Ok(shutdown) = ShutdownSignal::new() else {
            log::warn!("Discord IPC disabled: could not initialize shutdown signal");
            return Self::disabled();
        };
        let shutdown_signal = Arc::new(shutdown);
        let status = Arc::new(Mutex::new(RpcStatus::WaitingForDiscord));
        let worker_shared = Arc::clone(&shared);
        let worker_shutdown = Arc::clone(&shutdown_signal);
        let worker_status = Arc::clone(&status);

        let spawned = thread::Builder::new()
            .name("spotifast-discord-rpc".to_owned())
            .spawn(move || worker_loop(worker_shared, worker_shutdown, worker_status));

        if let Err(err) = spawned {
            log::warn!("failed to spawn spotifast-discord-rpc thread: {err}");
            if let Ok(mut s) = status.lock() {
                *s = RpcStatus::Error(err.to_string());
            }
            return Self {
                shared: None,
                shutdown_signal: None,
                status,
                last_submitted: None,
            };
        }

        Self {
            shared: Some(shared),
            shutdown_signal: Some(shutdown_signal),
            status,
            last_submitted: None,
        }
    }

    /// Signals the background worker to cancel any pending IPC wait and exit.
    pub fn shutdown(&mut self) {
        if let Some(sig) = &self.shutdown_signal {
            sig.signal();
        }
        if let Some(shared) = &self.shared {
            let (lock, cvar) = &**shared;
            if let Ok(mut state) = lock.lock() {
                state.shutdown = true;
                cvar.notify_one();
            }
        }
    }

    /// Non-blocking status snapshot for Settings UI.
    pub fn status(&self) -> RpcStatus {
        self.status
            .try_lock()
            .map(|guard| guard.clone())
            .unwrap_or(RpcStatus::WaitingForDiscord)
    }

    /// Submits the current track & preferences snapshot without blocking the UI thread.
    /// Deduplicates unchanged snapshots and ignores sub-2.5s playback clock drift.
    pub fn update(&mut self, update: PresenceUpdate) {
        let Some(shared) = &self.shared else {
            return;
        };
        let now_mono = Instant::now();
        if !should_send_update(self.last_submitted.as_ref(), &update, now_mono) {
            return;
        }
        let app_id = effective_app_id(&update.prefs);
        self.last_submitted = Some(SentState {
            app_id,
            prefs: update.prefs.clone(),
            track: update.track.clone(),
            sent_at: now_mono,
        });
        let (lock, cvar) = &**shared;
        if let Ok(mut state) = lock.try_lock() {
            state.latest = Some(update);
            state.generation = state.generation.wrapping_add(1);
            cvar.notify_one();
        } else {
            // Force retry on next tick if worker briefly holds the lock.
            self.last_submitted = None;
        }
    }
}

impl Drop for DiscordRpcClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn set_status(status: &Arc<Mutex<RpcStatus>>, next: RpcStatus) {
    if let Ok(mut guard) = status.lock() {
        *guard = next;
    }
}

fn clear_and_close(stream: &mut Option<IpcStream>, pid: u32, nonce: &mut u64) {
    if let Some(mut s) = stream.take() {
        *nonce = nonce.wrapping_add(1);
        let clear = build_set_activity_payload(
            pid,
            *nonce,
            None,
            &DiscordRpcPrefs::default(),
            PresenceUpdate::now_unix_ms(),
        );
        let deadline = Instant::now() + IPC_SHUTDOWN_CLOSE_TIMEOUT;
        let _ = write_frame_with_deadline(&mut s, OP_FRAME, &clear.to_string(), deadline, None);
        let _ = write_frame_with_deadline(&mut s, OP_CLOSE, "{}", deadline, None);
    }
}

fn worker_loop(
    shared: Arc<(Mutex<SharedState>, Condvar)>,
    shutdown_signal: Arc<ShutdownSignal>,
    status: Arc<Mutex<RpcStatus>>,
) {
    let pid = std::process::id();
    let mut nonce: u64 = 0;
    let mut stream: Option<IpcStream> = None;
    let mut connected_app_id: Option<String> = None;
    let mut last_sent_gen: u64 = 0;
    let mut last_attempt = 0;
    let mut backoff_idx: usize = 0;

    loop {
        let (update, generation, shutdown) = {
            let (lock, cvar) = &*shared;
            let Ok(guard) = lock.lock() else {
                return;
            };
            let wait_dur = if guard.latest.as_ref().is_some_and(|u| !u.prefs.enabled) {
                Duration::from_secs(60)
            } else if stream.is_none() {
                RECONNECT_BACKOFF[backoff_idx.min(RECONNECT_BACKOFF.len() - 1)]
            } else {
                Duration::from_secs(5)
            };
            // Failed handshakes also count as attempts. Otherwise an absent
            // Discord client would cause a tight loop instead of backoff.
            let guard = if guard.generation == last_attempt && !guard.shutdown {
                match cvar.wait_timeout(guard, wait_dur) {
                    Ok((g, _)) => g,
                    Err(_) => return,
                }
            } else {
                guard
            };
            (guard.latest.clone(), guard.generation, guard.shutdown)
        };

        if shutdown {
            clear_and_close(&mut stream, pid, &mut nonce);
            return;
        }

        last_attempt = generation;
        let Some(update) = update else {
            continue;
        };

        if !update.prefs.enabled {
            clear_and_close(&mut stream, pid, &mut nonce);
            connected_app_id = None;
            last_sent_gen = generation;
            backoff_idx = 0;
            set_status(&status, RpcStatus::Disabled);
            continue;
        }

        let app_id = effective_app_id(&update.prefs);
        if connected_app_id.as_deref() != Some(app_id.as_str()) {
            clear_and_close(&mut stream, pid, &mut nonce);
            connected_app_id = None;
            last_sent_gen = 0;
        }

        if stream.is_none() {
            match connect_discord_ipc() {
                Ok(mut s) => {
                    let handshake = json!({ "v": 1, "client_id": app_id }).to_string();
                    match send_and_ack(
                        &mut s,
                        OP_HANDSHAKE,
                        &handshake,
                        IPC_IO_TIMEOUT,
                        &shutdown_signal,
                    ) {
                        Ok(()) => {
                            stream = Some(s);
                            connected_app_id = Some(app_id.clone());
                            backoff_idx = 0;
                            last_sent_gen = 0;
                            set_status(&status, RpcStatus::Connected);
                        }
                        Err(err) => {
                            if shutdown_signal.is_signaled() {
                                return;
                            }
                            log::debug!("Discord IPC handshake failed: {err}");
                            backoff_idx = (backoff_idx + 1).min(RECONNECT_BACKOFF.len() - 1);
                            set_status(&status, RpcStatus::WaitingForDiscord);
                            continue;
                        }
                    }
                }
                Err(_) => {
                    backoff_idx = (backoff_idx + 1).min(RECONNECT_BACKOFF.len() - 1);
                    set_status(&status, RpcStatus::WaitingForDiscord);
                    continue;
                }
            }
        }

        if generation == last_sent_gen {
            #[cfg(windows)]
            if let Some(IpcStream::Pipe(pipe)) = stream.as_ref()
                && !pipe.peer_alive()
            {
                stream = None;
                connected_app_id = None;
                last_sent_gen = 0;
                backoff_idx = 0;
                set_status(&status, RpcStatus::WaitingForDiscord);
            }
            continue;
        }

        if let Some(s) = stream.as_mut() {
            nonce = nonce.wrapping_add(1);
            let payload = build_set_activity_payload(
                pid,
                nonce,
                update.track.as_ref(),
                &update.prefs,
                update.now_unix_ms,
            )
            .to_string();
            match send_and_ack(s, OP_FRAME, &payload, IPC_IO_TIMEOUT, &shutdown_signal) {
                Ok(()) => {
                    last_sent_gen = generation;
                    set_status(&status, RpcStatus::Connected);
                }
                Err(err) => {
                    if shutdown_signal.is_signaled() {
                        clear_and_close(&mut stream, pid, &mut nonce);
                        return;
                    }
                    log::debug!("Discord IPC update failed: {err}");
                    stream = None;
                    connected_app_id = None;
                    last_sent_gen = 0;
                    backoff_idx = 0;
                    set_status(&status, RpcStatus::WaitingForDiscord);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track(playing: bool) -> PresenceTrack {
        PresenceTrack {
            uri: "spotify:track:4uLU6hMCjMI75M1A2tKUQC".to_owned(),
            title: "Never Gonna Give You Up".to_owned(),
            artists_label: "Rick Astley".to_owned(),
            album_name: "Whenever You Need Somebody".to_owned(),
            art_url: Some("https://i.scdn.co/image/ab67616d0000b273123456".to_owned()),
            position_ms: 42_000,
            duration_ms: 213_000,
            playing,
            is_episode: false,
        }
    }

    #[test]
    fn ipc_frame_encode_decode_roundtrip() {
        let json = r#"{"v":1,"client_id":"1587250520437825550"}"#;
        let encoded = encode_frame(OP_HANDSHAKE, json);
        assert_eq!(encoded.len(), 8 + json.len());
        let header: [u8; 8] = encoded[..8].try_into().unwrap();
        let (op, len) = decode_frame_header(&header);
        assert_eq!(op, OP_HANDSHAKE);
        assert_eq!(len as usize, json.len());

        let mut cursor = io::Cursor::new(encoded);
        let (read_op, read_body) = read_frame(&mut cursor).unwrap();
        assert_eq!(read_op, OP_HANDSHAKE);
        assert_eq!(read_body, json);
    }

    #[test]
    fn playing_payload_includes_type_2_timestamps_art_and_button() {
        let prefs = DiscordRpcPrefs::default();
        let track = sample_track(true);
        let now_ms = 1_700_000_000_000i64;
        let payload = build_set_activity_payload(1234, 7, Some(&track), &prefs, now_ms);

        assert_eq!(payload["cmd"], "SET_ACTIVITY");
        assert_eq!(payload["args"]["pid"], 1234);
        assert_eq!(payload["nonce"], "7");

        let activity = &payload["args"]["activity"];
        assert_eq!(activity["type"], 2);
        assert_eq!(activity["details"], "Never Gonna Give You Up");
        assert_eq!(activity["state"], "Rick Astley");
        assert_eq!(activity["timestamps"]["start"], now_ms - 42_000);
        assert_eq!(activity["timestamps"]["end"], now_ms - 42_000 + 213_000);
        assert_eq!(
            activity["assets"]["large_image"],
            "https://i.scdn.co/image/ab67616d0000b273123456"
        );
        assert_eq!(
            activity["assets"]["large_text"],
            "Whenever You Need Somebody"
        );
        assert_eq!(activity["buttons"][0]["label"], "Open in Spotify");
        assert_eq!(
            activity["buttons"][0]["url"],
            "https://open.spotify.com/track/4uLU6hMCjMI75M1A2tKUQC"
        );
    }

    #[test]
    fn paused_payload_omits_timestamps_and_marks_paused() {
        let prefs = DiscordRpcPrefs::default();
        let track = sample_track(false);
        let payload = build_set_activity_payload(99, 1, Some(&track), &prefs, 1_700_000_000_000);
        let activity = &payload["args"]["activity"];
        assert_eq!(activity["type"], 2);
        assert_eq!(activity["state"], "Rick Astley · Paused");
        assert!(activity.get("timestamps").is_none());
    }

    #[test]
    fn clear_payload_when_stopped_disabled_or_paused_hidden() {
        let track = sample_track(true);
        let mut disabled = DiscordRpcPrefs::default();
        disabled.enabled = false;
        assert!(build_set_activity_payload(1, 1, Some(&track), &disabled, 0)["args"]["activity"].is_null());

        assert!(
            build_set_activity_payload(1, 1, None, &DiscordRpcPrefs::default(), 0)["args"]
                ["activity"]
                .is_null()
        );

        let paused = sample_track(false);
        let mut hide_paused = DiscordRpcPrefs::default();
        hide_paused.show_when_paused = false;
        assert!(
            build_set_activity_payload(1, 1, Some(&paused), &hide_paused, 0)["args"]["activity"]
                .is_null()
        );
    }

    #[test]
    fn utf8_truncation_and_one_char_padding() {
        assert_eq!(sanitize_field("A", 128), "A ");
        assert_eq!(sanitize_field("Я", 128), "Я ");
        assert_eq!(sanitize_field("   ", 128), "");

        let long_ru = "Очень длинное название трека ".repeat(10);
        let sanitized = sanitize_field(&long_ru, 128);
        assert!(sanitized.chars().count() <= 128);
        assert!(sanitized.ends_with('…'));

        let long_artist = "Артист ".repeat(30);
        let state = format_state_field(&long_artist, false);
        assert!(state.chars().count() <= 128);
        assert!(state.ends_with(" · Paused"));
    }

    #[test]
    fn seek_drift_deduplication_ignores_normal_progress_and_catches_seeks() {
        let prefs = DiscordRpcPrefs::default();
        let t0 = Instant::now();
        let base_track = sample_track(true);
        let last = SentState {
            app_id: effective_app_id(&prefs),
            prefs: prefs.clone(),
            track: Some(base_track.clone()),
            sent_at: t0,
        };

        // Normal progression (+1s elapsed, +1.2s reported = 200ms drift <= 2500ms).
        let mut normal = base_track.clone();
        normal.position_ms = 43_200;
        let next_normal = PresenceUpdate {
            track: Some(normal),
            prefs: prefs.clone(),
            now_unix_ms: 0,
        };
        assert!(!should_send_update(
            Some(&last),
            &next_normal,
            t0 + Duration::from_millis(1_000)
        ));

        // Large seek (+1s elapsed, +15s reported = 14s drift > 2500ms).
        let mut seeked = base_track;
        seeked.position_ms = 57_000;
        let next_seeked = PresenceUpdate {
            track: Some(seeked),
            prefs,
            now_unix_ms: 0,
        };
        assert!(should_send_update(
            Some(&last),
            &next_seeked,
            t0 + Duration::from_millis(1_000)
        ));
    }

    #[test]
    fn discord_uses_a_public_alternate_if_the_primary_cover_is_unusable() {
        let fallback = "https://i.scdn.co/image/small-cover";
        let too_long = format!("https://i.scdn.co/image/{}", "x".repeat(MAX_ART_URL_LEN));
        for primary in [
            "file:///C:/music/cover.jpg",
            "https://user:password@example.com/cover.jpg",
            too_long.as_str(),
        ] {
            assert_eq!(
                select_activity_art(Some(primary), Some(fallback)).as_deref(),
                Some(fallback)
            );
        }
        let image = "ab".repeat(20);
        let mut track = sample_track(true);
        track.art_url = select_activity_art(Some(&format!("spotify:image:{image}")), Some(fallback));
        let payload = build_set_activity_payload(42, 3, Some(&track), &DiscordRpcPrefs::default(), 0);
        assert_eq!(
            payload["args"]["activity"]["assets"]["large_image"],
            format!("https://i.scdn.co/image/{image}")
        );
    }

    #[test]
    fn episode_button_and_non_https_art_filtering() {
        let prefs = DiscordRpcPrefs::default();
        let mut track = sample_track(true);
        track.uri = "spotify:episode:5abcDEF123".to_owned();
        track.art_url = Some("http://insecure.example/cover.jpg".to_owned());
        track.is_episode = true;
        let payload = build_set_activity_payload(42, 3, Some(&track), &prefs, 1_000_000);
        let activity = &payload["args"]["activity"];
        assert!(activity["assets"].get("large_image").is_none());
        assert_eq!(
            activity["buttons"][0]["url"],
            "https://open.spotify.com/episode/5abcDEF123"
        );
    }

    #[test]
    fn default_and_custom_app_id_validation() {
        let mut prefs = DiscordRpcPrefs::default();
        assert_eq!(effective_app_id(&prefs), default_app_id());
        prefs.custom_app_id = "  123456789012345678  ".to_owned();
        assert_eq!(effective_app_id(&prefs), "123456789012345678");
        prefs.custom_app_id = "not-numeric-id".to_owned();
        assert_eq!(effective_app_id(&prefs), default_app_id());
    }

    #[cfg(windows)]
    mod windows_pipe_tests {
        use super::*;
        use std::ffi::c_void;
        use std::os::windows::ffi::OsStrExt;
        use std::ptr;
        use std::sync::atomic::AtomicU64;

        const PIPE_ACCESS_DUPLEX: u32 = 0x0000_0003;
        const PIPE_TYPE_BYTE: u32 = 0x0000_0000;
        const PIPE_WAIT: u32 = 0x0000_0000;
        const ERROR_PIPE_CONNECTED: u32 = 535;
        const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn CreateNamedPipeW(
                lpName: *const u16,
                dwOpenMode: u32,
                dwPipeMode: u32,
                nMaxInstances: u32,
                nOutBufferSize: u32,
                nInBufferSize: u32,
                nDefaultTimeOut: u32,
                lpSecurityAttributes: *mut c_void,
            ) -> *mut c_void;
            fn ConnectNamedPipe(hNamedPipe: *mut c_void, lpOverlapped: *mut c_void) -> i32;
            fn DisconnectNamedPipe(hNamedPipe: *mut c_void) -> i32;
            fn CloseHandle(hObject: *mut c_void) -> i32;
            fn GetLastError() -> u32;
        }

        struct TestServerPipe(*mut c_void);
        unsafe impl Send for TestServerPipe {}
        impl Drop for TestServerPipe {
            fn drop(&mut self) {
                unsafe {
                    let _ = DisconnectNamedPipe(self.0);
                    let _ = CloseHandle(self.0);
                }
            }
        }

        fn create_test_pipe() -> (String, TestServerPipe) {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!(r"\\.\pipe\spotifast-discord-test-{}-{id}", std::process::id());
            let wide: Vec<u16> = std::ffi::OsStr::new(&name)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let handle = unsafe {
                CreateNamedPipeW(
                    wide.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_WAIT,
                    1,
                    4096,
                    4096,
                    0,
                    ptr::null_mut(),
                )
            };
            assert!(handle != INVALID_HANDLE_VALUE && !handle.is_null());
            (name, TestServerPipe(handle))
        }

        fn accept_client(pipe: &TestServerPipe) {
            let ok = unsafe { ConnectNamedPipe(pipe.0, ptr::null_mut()) };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                assert_eq!(err, ERROR_PIPE_CONNECTED);
            }
        }

        #[test]
        fn windows_idle_pipe_detects_peer_exit_without_reading() {
            let (name, server) = create_test_pipe();
            let pipe = win_pipe::WinPipe::open(&name).expect("open test pipe");
            accept_client(&server);
            assert!(pipe.peer_alive());
            drop(server);
            assert!(!pipe.peer_alive());
        }

        #[test]
        fn windows_pipe_read_times_out_when_server_silent() {
            let (name, server) = create_test_pipe();
            let (hold_tx, hold_rx) = std::sync::mpsc::channel::<()>();
            let server_thread = thread::spawn(move || {
                accept_client(&server);
                // Keep pipe open without replying until client times out.
                let _ = hold_rx.recv_timeout(Duration::from_secs(5));
            });

            let pipe = win_pipe::WinPipe::open(&name).expect("open test pipe");
            let mut stream = IpcStream::Pipe(pipe);
            let shutdown = ShutdownSignal::new().unwrap();

            let start = Instant::now();
            let err = send_and_ack(
                &mut stream,
                OP_HANDSHAKE,
                r#"{"v":1,"client_id":"123"}"#,
                Duration::from_millis(150),
                &shutdown,
            )
            .expect_err("silent server must time out");
            let elapsed = start.elapsed();

            assert_eq!(err.kind(), io::ErrorKind::TimedOut);
            assert!(
                elapsed < Duration::from_secs(2),
                "timeout should be bounded, took {elapsed:?}"
            );
            let _ = hold_tx.send(());
            let _ = server_thread.join();
        }

        #[test]
        fn windows_pipe_read_aborts_promptly_on_shutdown() {
            let (name, server) = create_test_pipe();
            let (hold_tx, hold_rx) = std::sync::mpsc::channel::<()>();
            let server_thread = thread::spawn(move || {
                accept_client(&server);
                let _ = hold_rx.recv_timeout(Duration::from_secs(5));
            });

            let pipe = win_pipe::WinPipe::open(&name).expect("open test pipe");
            let mut stream = IpcStream::Pipe(pipe);
            let shutdown = Arc::new(ShutdownSignal::new().unwrap());
            let trigger = Arc::clone(&shutdown);
            let trigger_thread = thread::spawn(move || {
                thread::sleep(Duration::from_millis(60));
                trigger.signal();
            });

            let start = Instant::now();
            let err = send_and_ack(
                &mut stream,
                OP_HANDSHAKE,
                r#"{"v":1,"client_id":"123"}"#,
                Duration::from_secs(10),
                &shutdown,
            )
            .expect_err("shutdown must interrupt pending pipe read");
            let elapsed = start.elapsed();

            assert_eq!(err.kind(), io::ErrorKind::Interrupted);
            assert!(
                elapsed < Duration::from_secs(2),
                "shutdown must wake pipe read promptly, took {elapsed:?}"
            );
            let _ = trigger_thread.join();
            let _ = hold_tx.send(());
            let _ = server_thread.join();
        }

        #[test]
        fn windows_pipe_roundtrip_succeeds() {
            let (name, server) = create_test_pipe();
            let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
            let server_thread = thread::spawn(move || {
                accept_client(&server);
                let mut buf = [0u8; 256];
                assert_ne!(win_pipe::read_sync(server.0, &mut buf), 0);
                let reply = encode_frame(OP_FRAME, r#"{"evt":"READY"}"#);
                assert_ne!(win_pipe::write_sync(server.0, &reply), 0);
                // Keep pipe open until client finishes reading the reply.
                let _ = done_rx.recv_timeout(Duration::from_secs(5));
            });

            let pipe = win_pipe::WinPipe::open(&name).expect("open test pipe");
            let mut stream = IpcStream::Pipe(pipe);
            let shutdown = ShutdownSignal::new().unwrap();

            send_and_ack(
                &mut stream,
                OP_HANDSHAKE,
                r#"{"v":1,"client_id":"123"}"#,
                Duration::from_secs(2),
                &shutdown,
            )
            .expect("normal IPC roundtrip succeeds");
            let _ = done_tx.send(());
            let _ = server_thread.join();
        }
    }
}
