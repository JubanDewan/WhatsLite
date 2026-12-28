//! Lean domain types shared between the SQLite archive, WhatsApp backend, and Win32 UI.

use std::path::PathBuf;

/// Number of messages fetched per lazy page in a conversation.
pub const PAGE_SIZE: usize = 40;

/// Maximum attachment download size in bytes (100 MiB safety cap).
pub const MAX_DOWNLOAD_BYTES: u64 = 100 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    QrCode(String),
    PairingCode(String),
    Connected { me_jid: String, me_name: String },
    Disconnected(String),
    LoggedOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MessageKind {
    Text = 0,
    Image = 1,
    Document = 2,
    Audio = 3,
    Video = 4,
    Other = 5,
    Sticker = 6,
    Poll = 7,
    Location = 8,
    Contact = 9,
}

impl MessageKind {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Text,
            1 => Self::Image,
            2 => Self::Document,
            3 => Self::Audio,
            4 => Self::Video,
            6 => Self::Sticker,
            7 => Self::Poll,
            8 => Self::Location,
            9 => Self::Contact,
            _ => Self::Other,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Text => "",
            Self::Image => "Foto",
            Self::Document => "Dokumen",
            Self::Audio => "Audio",
            Self::Video => "Video",
            Self::Sticker => "Stiker",
            Self::Poll => "Polling",
            Self::Location => "Lokasi",
            Self::Contact => "Kontak",
            Self::Other => "Pesan",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
#[repr(u8)]
pub enum MessageStatus {
    Pending = 0,
    #[default]
    Sent = 1,
    Delivered = 2,
    Read = 3,
}

impl MessageStatus {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Pending,
            1 => Self::Sent,
            2 => Self::Delivered,
            3 => Self::Read,
            _ => Self::Sent,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TypingActivity {
    Idle,
    Typing,
    Recording,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quote {
    pub id: String,
    pub sender: String,
    pub preview: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditTarget {
    pub msg_id: String,
    pub original_body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingFile {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub is_image: bool,
    pub cleanup_on_cancel: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaMeta {
    pub file_name: Option<String>,
    pub mime: Option<String>,
    pub size: Option<u64>,
    pub local_path: Option<PathBuf>,
    pub thumb_path: Option<PathBuf>,
    pub has_download_key: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ChatFilter {
    #[default]
    All,
    Unread,
    Groups,
    Starred,
    Archived,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    Auto,
    Dark,
    Light,
    Oled,
}

impl ThemeMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Dark => "dark",
            Self::Light => "light",
            Self::Oled => "oled",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "dark" => Self::Dark,
            "light" => Self::Light,
            "oled" => Self::Oled,
            _ => Self::Auto,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WallpaperKind {
    #[default]
    Solid,
    Pattern,
    Image,
}

impl WallpaperKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Pattern => "pattern",
            Self::Image => "image",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "pattern" => Self::Pattern,
            "image" => Self::Image,
            _ => Self::Solid,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum NotifSoundKind {
    #[default]
    SoftChime,
    System,
    CustomWav,
    Off,
}

impl NotifSoundKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SoftChime => "chime",
            Self::System => "system",
            Self::CustomWav => "custom",
            Self::Off => "off",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "system" => Self::System,
            "custom" => Self::CustomWav,
            "off" => Self::Off,
            _ => Self::SoftChime,
        }
    }
}

/// Redaction brush mode for quick screenshot censoring before sending.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CensorKind {
    #[default]
    BlackBox,
    Pixelate,
}

/// Normalized (`0.0..=1.0`) rectangular region to redact on a pending photo before sending.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CensorRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub kind: CensorKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppearanceConfig {
    pub theme_mode: ThemeMode,
    /// Optional custom accent packed as `0x00RRGGBB` (`None` = default WhatsApp emerald).
    pub accent_rgb: Option<u32>,
    pub wallpaper_kind: WallpaperKind,
    pub wallpaper_path: Option<PathBuf>,
    /// Dimmer overlay strength (20, 40, 60, or 80%) over wallpaper for readable contrast.
    pub wallpaper_dim: u8,
    /// Font zoom percentage (`80..=150`, default `100`).
    pub font_zoom: u8,
    /// Incoming message notification sound mode (0 KB asset SoftChime by default).
    pub notif_sound: NotifSoundKind,
    /// Optional user-selected `.wav` file when `notif_sound == NotifSoundKind::CustomWav`.
    pub notif_wav_path: Option<PathBuf>,
    /// When true, Windows notifications hide message body text ("Pesan baru dari <Nama>").
    pub hide_notif_preview: bool,
    /// When true (default), clicking window Close (`×`) hides WhatsLite to System Tray instead of exiting.
    pub close_to_tray: bool,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        Self {
            theme_mode: ThemeMode::Auto,
            accent_rgb: None,
            wallpaper_kind: WallpaperKind::Solid,
            wallpaper_path: None,
            wallpaper_dim: 40,
            font_zoom: 100,
            notif_sound: NotifSoundKind::SoftChime,
            notif_wav_path: None,
            hide_notif_preview: false,
            close_to_tray: true,
        }
    }
}

/// Disk footprint breakdown for the Storage & Cache Manager (`Setting -> Penyimpanan`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageStats {
    pub media_bytes: u64,
    pub media_files: u32,
    pub avatar_bytes: u64,
    pub avatar_files: u32,
    pub sticker_cache_bytes: u64,
    pub sticker_cache_files: u32,
    pub fav_sticker_bytes: u64,
    pub fav_sticker_files: u32,
    pub db_bytes: u64,
    pub total_bytes: u64,
}

/// Which local cache tier to clear without touching text history or saved favorite stickers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheClearScope {
    Media,
    Avatars,
    AllCache,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum GalleryTab {
    #[default]
    Media,
    Docs,
    Links,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryItem {
    pub msg_id: String,
    pub ts: i64,
    pub sender_name: String,
    pub kind: MessageKind,
    pub title: String,
    pub subtitle: String,
    pub local_path: Option<PathBuf>,
    pub thumb_path: Option<PathBuf>,
    pub url: Option<String>,
    pub has_download_key: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupMember {
    pub jid: String,
    pub display_name: String,
    /// User/phone segment before `@` used for WhatsApp wire `@mentions`.
    pub user_tag: String,
    pub is_admin: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollOptionData {
    pub name: String,
    pub votes: u32,
    pub voted_by_me: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollData {
    pub question: String,
    pub selectable_count: u32,
    pub options: Vec<PollOptionData>,
    pub total_votes: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LocationData {
    pub lat: f64,
    pub lon: f64,
    pub name: String,
    pub address: String,
}

impl Eq for LocationData {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContactCardData {
    pub display_name: String,
    pub phone: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavSticker {
    pub id: String,
    pub path: PathBuf,
    pub created_ts: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatInfoDetails {
    pub chat_jid: String,
    pub description: String,
    pub invite_link: Option<String>,
    pub participant_count: Option<u32>,
    pub members: Vec<GroupMember>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoicePlaybackState {
    pub chat_jid: String,
    pub msg_id: String,
    pub playing: bool,
    pub pos_ms: u32,
    pub total_ms: u32,
    /// Playback speed scaled by 10 (`10` = 1x, `15` = 1.5x, `20` = 2x).
    pub speed_x10: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PickerTab {
    #[default]
    Emoji,
    Stickers,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatSummary {
    pub jid: String,
    pub name: String,
    pub is_group: bool,
    pub last_ts: i64,
    pub last_preview: String,
    pub unread: u32,
    pub pinned: bool,
    pub archived: bool,
    pub muted: bool,
    /// Disappearing-message timer in seconds (`0` = off, `86400` = 24 jam, `604800` = 7 hari, `7776000` = 90 hari).
    pub ephemeral_secs: u32,
    /// Unread incoming group messages that mentioned us (`@` badge in sidebar).
    pub unread_mentions: u32,
    /// Cached local path to lazy-fetched profile picture thumbnail (`36x36` circular render).
    pub avatar_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatMessage {
    pub id: String,
    pub chat_jid: String,
    pub sender_jid: String,
    pub sender_name: String,
    pub from_me: bool,
    pub ts: i64,
    pub kind: MessageKind,
    pub body: String,
    pub quote: Option<Quote>,
    pub reactions: String,
    pub media: Option<MediaMeta>,
    pub status: MessageStatus,
    pub edited: bool,
    pub deleted: bool,
    pub view_once: bool,
    pub mentions_me: bool,
    pub starred: bool,
    pub forwarded: bool,
    pub poll: Option<PollData>,
    pub location: Option<LocationData>,
    pub contact: Option<ContactCardData>,
}

/// Commands sent from the UI thread to the single-threaded Tokio backend.
#[derive(Clone, Debug)]
pub enum BackendCmd {
    LoadChats {
        query: String,
        filter: ChatFilter,
    },
    LoadMessages {
        chat_jid: String,
        before_ts: Option<i64>,
        limit: usize,
    },
    /// Loads local messages backwards up to `target_msg_id` so Jump-to-Quoted works across pages.
    LoadMessagesAround {
        chat_jid: String,
        target_msg_id: String,
    },
    /// Requests older message history on-demand from the linked primary phone (PDO).
    RequestOlderHistory {
        chat_jid: String,
    },
    SearchMessages {
        query: String,
    },
    SendText {
        chat_jid: String,
        text: String,
        reply_to: Option<Quote>,
        mentions: Vec<GroupMember>,
    },
    SendFile {
        chat_jid: String,
        path: PathBuf,
        caption: String,
        /// When true, sends images as uncompressed original-quality Document (`HD / Asli`).
        as_document: bool,
    },
    SendReaction {
        chat_jid: String,
        msg_id: String,
        sender_jid: String,
        from_me: bool,
        emoji: String,
    },
    EditMessage {
        chat_jid: String,
        msg_id: String,
        new_text: String,
    },
    DeleteMessageForMe {
        chat_jid: String,
        msg_id: String,
        sender_jid: String,
        from_me: bool,
        ts: i64,
    },
    DeleteMessageForEveryone {
        chat_jid: String,
        msg_id: String,
    },
    SendChatState {
        chat_jid: String,
        typing: bool,
    },
    DownloadMedia {
        chat_jid: String,
        msg_id: String,
        open_after: bool,
    },
    AutoDownloadSticker {
        chat_jid: String,
        msg_id: String,
    },
    DownloadAndPlayAudio {
        chat_jid: String,
        msg_id: String,
    },
    LoadGallery {
        chat_jid: String,
        tab: GalleryTab,
    },
    LoadGroupMembers {
        chat_jid: String,
    },
    ToggleStar {
        chat_jid: String,
        msg_id: String,
        sender_jid: String,
        from_me: bool,
        starred: bool,
    },
    LoadStarredMessages,
    ForwardMessage {
        from_chat_jid: String,
        msg_id: String,
        to_chat_jid: String,
    },
    SaveFavSticker {
        path: PathBuf,
    },
    RemoveFavSticker {
        id: String,
    },
    LoadFavStickers,
    SendFavSticker {
        chat_jid: String,
        path: PathBuf,
    },
    VotePoll {
        chat_jid: String,
        msg_id: String,
        option_index: usize,
    },
    SetDisappearingTimer {
        chat_jid: String,
        secs: u32,
    },
    LoadChatInfo {
        chat_jid: String,
    },
    RequestGroupInviteLink {
        chat_jid: String,
    },
    FetchAvatar {
        chat_jid: String,
    },
    MarkRead {
        chat_jid: String,
    },
    SetChatPin {
        chat_jid: String,
        pinned: bool,
    },
    SetChatArchive {
        chat_jid: String,
        archived: bool,
    },
    SetChatMute {
        chat_jid: String,
        muted: bool,
    },
    SetChatUnread {
        chat_jid: String,
        unread: bool,
    },
    StartChatByPhone {
        phone: String,
    },
    OpenDeepLink {
        phone: String,
        prefill_text: Option<String>,
    },
    OpenSelfChat,
    SaveAppearance(AppearanceConfig),
    InspectStorage,
    ClearCache(CacheClearScope),
    TrimMemory,
    ReconnectIfNeeded,
    PairWithPhone {
        phone: String,
    },
    CancelPairCode,
    Relink {
        reset_session: bool,
    },
    Logout,
    Shutdown,
}

/// Events emitted by the backend to the Win32 UI thread.
#[derive(Clone, Debug)]
pub enum UiEvent {
    LinkChanged(LinkState),
    ChatsLoaded(Vec<ChatSummary>),
    MessagesLoaded {
        chat_jid: String,
        messages: Vec<ChatMessage>,
        prepend: bool,
        has_more: bool,
    },
    MessageIncoming {
        chat_jid: String,
        chat_name: String,
        message: ChatMessage,
        notify: bool,
    },
    SearchResults {
        query: String,
        results: Vec<ChatMessage>,
    },
    MediaReady {
        chat_jid: String,
        msg_id: String,
        path: PathBuf,
        open_after: bool,
    },
    MessageStatusUpdated {
        chat_jid: String,
        msg_ids: Vec<String>,
        status: MessageStatus,
    },
    MessageEdited {
        chat_jid: String,
        msg_id: String,
        new_body: String,
    },
    MessageRevoked {
        chat_jid: String,
        msg_id: String,
    },
    MessageDeletedLocal {
        chat_jid: String,
        msg_id: String,
    },
    ChatTyping {
        chat_jid: String,
        actor: Option<String>,
        activity: TypingActivity,
    },
    ContactsUpdated,
    GalleryLoaded {
        chat_jid: String,
        tab: GalleryTab,
        items: Vec<GalleryItem>,
    },
    GroupMembersLoaded {
        chat_jid: String,
        members: Vec<GroupMember>,
    },
    MessageStarred {
        chat_jid: String,
        msg_id: String,
        starred: bool,
    },
    StarredMessagesLoaded(Vec<ChatMessage>),
    FavStickersLoaded(Vec<FavSticker>),
    PollUpdated {
        chat_jid: String,
        msg_id: String,
        poll: PollData,
    },
    ChatInfoLoaded(ChatInfoDetails),
    GroupInviteLinkReady {
        chat_jid: String,
        url: String,
    },
    AvatarReady {
        chat_jid: String,
        path: PathBuf,
    },
    AudioReadyToPlay {
        chat_jid: String,
        msg_id: String,
        path: PathBuf,
    },
    AppearanceLoaded(AppearanceConfig),
    StorageStatsLoaded(StorageStats),
    HistorySynced {
        chat_jid: Option<String>,
        added_messages: usize,
    },
    QuoteNotFoundInArchive {
        target_msg_id: String,
    },
    TrimMemoryHint,
    OpenChatRequested(String),
    OpenChatWithDraft {
        chat_jid: String,
        prefill_text: Option<String>,
    },
    StatusNotice(String),
    Error(String),
}

/// Formats a Unix timestamp (seconds) as local `HH:MM` or `DD/MM` without pulling `chrono`/`jiff`.
pub fn format_short_time(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let now = now_unix();
    let secs_in_day = 86_400i64;
    // Apply local timezone offset via simple platform-neutral fallback (+7h if unspecified, or Win32 local time on Windows).
    let (year, month, day, hour, minute) = unix_to_local_parts(ts);
    let (now_y, now_m, now_d, _, _) = unix_to_local_parts(now);
    if year == now_y && month == now_m && day == now_d {
        format!("{hour:02}:{minute:02}")
    } else if now.saturating_sub(ts) < 365 * secs_in_day && year == now_y {
        format!("{day:02}/{month:02}")
    } else {
        format!("{day:02}/{month:02}/{:02}", year % 100)
    }
}

pub fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Converts a Unix timestamp to local civil components `(year, month, day, hour, minute)`.
fn unix_to_local_parts(ts: i64) -> (i32, u32, u32, u32, u32) {
    let offset = local_utc_offset_secs();
    let local = ts.saturating_add(offset);
    let days = local.div_euclid(86_400);
    let rem = local.rem_euclid(86_400) as u32;
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let (y, m, d) = civil_from_days(days);
    (y, m, d, hour, minute)
}

/// Howard Hinnant's civil-from-days algorithm (zero dependencies, exact for all Gregorian dates).
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u32, d as u32)
}

#[cfg(windows)]
fn local_utc_offset_secs() -> i64 {
    use std::sync::OnceLock;
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        // Read Windows DynamicTimeZoneInformation bias via registry (zero extra Win32 crate features).
        use windows_sys::Win32::System::Registry::{
            HKEY, HKEY_LOCAL_MACHINE, KEY_READ, REG_DWORD, RegCloseKey, RegOpenKeyExW,
            RegQueryValueExW,
        };
        let subkey: Vec<u16> = "SYSTEM\\CurrentControlSet\\Control\\TimeZoneInformation\0"
            .encode_utf16()
            .collect();
        let value_name: Vec<u16> = "ActiveTimeBias\0".encode_utf16().collect();
        let mut hkey: HKEY = std::ptr::null_mut();
        // SAFETY: subkey is NUL-terminated; hkey is closed below when open succeeds.
        let opened =
            unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
        if opened != 0 {
            return 0;
        }
        let mut bias: i32 = 0;
        let mut reg_type: u32 = 0;
        let mut size: u32 = size_of::<i32>() as u32;
        // SAFETY: bias buffer matches `size` and value_name is NUL-terminated.
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                value_name.as_ptr(),
                std::ptr::null_mut(),
                &mut reg_type,
                (&mut bias as *mut i32).cast::<u8>(),
                &mut size,
            )
        };
        // SAFETY: hkey was opened above.
        unsafe { RegCloseKey(hkey) };
        if status == 0 && reg_type == REG_DWORD {
            // ActiveTimeBias is minutes west of UTC (e.g. -420 for UTC+7).
            -(i64::from(bias)) * 60
        } else {
            0
        }
    })
}

#[cfg(not(windows))]
fn local_utc_offset_secs() -> i64 {
    0
}

/// Returns the local civil day number (days since Unix epoch in local timezone)
/// for inserting date dividers between consecutive messages.
pub fn local_day_key(ts: i64) -> i64 {
    if ts <= 0 {
        return 0;
    }
    ts.saturating_add(local_utc_offset_secs()).div_euclid(86_400)
}

/// Formats a Unix timestamp as an Indonesian date divider (`Hari ini`, `Kemarin`, or `27 Des 2026`).
pub fn format_date_divider(ts: i64) -> String {
    if ts <= 0 {
        return String::new();
    }
    let msg_day = local_day_key(ts);
    let today = local_day_key(now_unix());
    if msg_day == today {
        return "Hari ini".into();
    }
    if msg_day == today - 1 {
        return "Kemarin".into();
    }
    let (year, month, day) = civil_from_days(msg_day);
    let month_name = match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "Mei",
        6 => "Jun",
        7 => "Jul",
        8 => "Agu",
        9 => "Sep",
        10 => "Okt",
        11 => "Nov",
        12 => "Des",
        _ => "",
    };
    format!("{day} {month_name} {year}")
}

/// Normalizes a human-entered phone number (e.g. `0812-3456-7890` or `+62 812...`) into pure
/// international digits without `+` (e.g. `6281234567890`), suitable for both JIDs and 8-digit pairing.
pub fn normalize_phone_digits(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let has_plus = trimmed.starts_with('+');
    let mut digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
    if !has_plus && digits.starts_with('0') && digits.len() >= 9 {
        digits = format!("62{}", &digits[1..]);
    }
    if digits.len() < 8 || digits.len() > 16 {
        return None;
    }
    Some(digits)
}

/// Normalizes a human-entered phone number (e.g. `0812-3456-7890` or `+62 812...`) into a WhatsApp JID.
pub fn normalize_phone_to_jid(raw: &str) -> Option<String> {
    normalize_phone_digits(raw).map(|digits| format!("{digits}@s.whatsapp.net"))
}

/// Formats a byte size human-readably (`12 KB`, `3.4 MB`).
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{} KB", bytes / 1024)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Formats milliseconds as `M:SS` (e.g. `0:04`, `1:23`) for voice note players.
pub fn format_duration_ms(ms: u32) -> String {
    let total_secs = ms / 1000;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{mins}:{secs:02}")
}

/// Extracts up to 2 crisp uppercase initials from a contact/group name for fallback avatars.
pub fn name_initials(name: &str) -> String {
    let mut out = String::new();
    for word in name.split_whitespace() {
        if let Some(ch) = word.chars().find(|c| c.is_alphanumeric()) {
            for up in ch.to_uppercase() {
                out.push(up);
            }
            if out.chars().count() >= 2 {
                break;
            }
        }
    }
    if out.is_empty() {
        "?".into()
    } else {
        out
    }
}

/// Parses the primary phone number from a WhatsApp vCard string (`TEL;...waid=628...:+628...`).
pub fn extract_vcard_phone(vcard: &str) -> String {
    for line in vcard.lines() {
        let trimmed = line.trim();
        let upper = trimmed.to_ascii_uppercase();
        if upper.starts_with("TEL") {
            if let Some(pos) = upper.find("WAID=") {
                let rest = &trimmed[pos + 5..];
                let digits: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if digits.len() >= 7 {
                    return format!("+{digits}");
                }
            }
            if let Some((_, val)) = trimmed.split_once(':') {
                let cleaned = val.trim();
                if !cleaned.is_empty() {
                    return cleaned.to_owned();
                }
            }
        }
    }
    String::new()
}

/// Formats a WhatsApp disappearing-message timer duration concisely in Indonesian.
pub fn format_ephemeral_duration(secs: u32) -> String {
    if secs == 0 {
        return String::new();
    }
    if secs == 86_400 {
        return "24 jam".into();
    }
    if secs.is_multiple_of(86_400) {
        return format!("{} hari", secs / 86_400);
    }
    if secs >= 3_600 {
        return format!("{} jam", secs / 3_600);
    }
    format!("{} mnt", (secs / 60).max(1))
}

/// Extracts the user/phone segment before `@` (and before any `:device` suffix) from a JID.
pub fn jid_user_tag(jid: &str) -> String {
    let base = jid.split('@').next().unwrap_or(jid);
    base.split(':').next().unwrap_or(base).to_owned()
}

/// Returns `true` when `s` is empty or only a raw/masked phone placeholder such as
/// `+628123456789`, `62812-345`, or WhatsApp's redacted format `+62∙∙∙∙∙∙∙∙24` (`U+2219`).
/// Prevents placeholder strings from ever overwriting a real saved contact or push name.
pub fn is_placeholder_phone_name(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return true;
    }
    let mut has_digit = false;
    for c in trimmed.chars() {
        if c.is_ascii_digit() {
            has_digit = true;
        } else if !matches!(
            c,
            '+' | '-'
                | ' '
                | '\u{00A0}'
                | '('
                | ')'
                | '.'
                | '*'
                | '\u{2219}'
                | '\u{00B7}'
                | '\u{2022}'
                | '\u{2027}'
                | '\u{2026}'
        ) {
            return false;
        }
    }
    has_digit
}

/// Returns a display-safe short label for a raw WhatsApp JID (`628123...@s.whatsapp.net` -> `+628123...`).
pub fn short_jid(jid: &str) -> String {
    let base = jid.split('@').next().unwrap_or(jid);
    let user = base.split(':').next().unwrap_or(base);
    if !user.is_empty() && user.chars().all(|c| c.is_ascii_digit()) {
        format!("+{user}")
    } else {
        user.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_date_matches_known_epoch() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_454), (2026, 1, 1));
    }

    #[test]
    fn short_jid_formats_phone_and_group() {
        assert_eq!(short_jid("628123456789:4@s.whatsapp.net"), "+628123456789");
        assert_eq!(short_jid("12036300001@g.us"), "+12036300001");
        assert_eq!(short_jid("alice@lid"), "alice");
    }

    #[test]
    fn format_bytes_scales_cleanly() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(2_621_440), "2.5 MB");
    }

    #[test]
    fn phone_normalizer_handles_local_and_international_numbers() {
        assert_eq!(
            normalize_phone_to_jid("0812-3456-7890").as_deref(),
            Some("6281234567890@s.whatsapp.net")
        );
        assert_eq!(
            normalize_phone_to_jid("+62 811 2233 4455").as_deref(),
            Some("6281122334455@s.whatsapp.net")
        );
        assert_eq!(
            normalize_phone_to_jid("12025550199").as_deref(),
            Some("12025550199@s.whatsapp.net")
        );
        assert!(normalize_phone_to_jid("123").is_none());
    }

    #[test]
    fn date_divider_formats_today_yesterday_and_past_dates() {
        let now = now_unix();
        assert_eq!(format_date_divider(now), "Hari ini");
        assert_eq!(format_date_divider(now - 86_400), "Kemarin");
        assert_eq!(format_date_divider(1_767_225_600), "1 Jan 2026");
    }

    #[test]
    fn ephemeral_duration_formats_standard_whatsapp_timers() {
        assert_eq!(format_ephemeral_duration(0), "");
        assert_eq!(format_ephemeral_duration(86_400), "24 jam");
        assert_eq!(format_ephemeral_duration(604_800), "7 hari");
        assert_eq!(format_ephemeral_duration(7_776_000), "90 hari");
    }

    #[test]
    fn vcard_phone_and_initials_extract_cleanly() {
        let vc = "BEGIN:VCARD\nFN:Andi Pratama\nTEL;type=CELL;waid=62811100004:+62 811-1000-04\nEND:VCARD";
        assert_eq!(extract_vcard_phone(vc), "+62811100004");
        assert_eq!(name_initials("Budi Santoso"), "BS");
        assert_eq!(name_initials("[G] Tim Produk"), "GT");
        assert_eq!(format_duration_ms(83_400), "1:23");
        assert!(is_placeholder_phone_name("+62\u{2219}\u{2219}\u{2219}\u{2219}\u{2219}\u{2219}\u{2219}\u{2219}24"));
        assert!(is_placeholder_phone_name("+62········51"));
        assert!(is_placeholder_phone_name("+62 812-3456-7890"));
        assert!(is_placeholder_phone_name("628123456789"));
        assert!(is_placeholder_phone_name(""));
        assert!(!is_placeholder_phone_name("Rina Kusuma"));
        assert!(!is_placeholder_phone_name("Budi Santoso"));
        assert!(!is_placeholder_phone_name("Budi 24"));
    }
}
