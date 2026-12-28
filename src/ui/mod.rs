//! Pure Win32 event-driven desktop UI (0% idle CPU, native Light/Dark theme, Direct2D/DirectWrite color emoji).

pub mod d2d;
pub mod dialogs;
pub mod paint;
pub mod theme;
pub mod tray;
pub mod wic;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DrawTextW, EndPaint, GetDC, HDC,
    InvalidateRect, PAINTSTRUCT, ReleaseDC, ScreenToClient, SelectObject, SetBkColor, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_MENU, VK_RETURN, VK_SHIFT, VK_TAB,
    VK_UP,
};
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CW_USEDEFAULT, CallWindowProcW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE,
    GWLP_USERDATA, GWLP_WNDPROC, GetClientRect, GetCursorPos, GetMessageW, GetParent,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, HWND_NOTOPMOST, HWND_TOPMOST,
    IDC_ARROW, IDC_HAND, ICON_BIG, ICON_SMALL, IsIconic, IsWindowVisible, KillTimer, LoadCursorW,
    MF_CHECKED, MF_POPUP, MF_SEPARATOR, MF_STRING, MINMAXINFO, MSG, MoveWindow, PostMessageW,
    PostQuitMessage, RegisterClassExW, SW_HIDE, SW_RESTORE, SW_SHOW, SWP_NOMOVE, SWP_NOSIZE,
    SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TrackPopupMenu,
    TranslateMessage, WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_COPYDATA, WM_CREATE,
    WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_GETMINMAXINFO,
    WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_PAINT, WM_PASTE, WM_POWERBROADCAST, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFONT, WM_SETICON,
    WM_SETTINGCHANGE, WM_SIZE, WM_TIMER, WNDCLASSEXW, WNDPROC, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
};

use crate::audio::VoicePlayer;
use crate::backend::BackendHandle;
use crate::model::{
    AppearanceConfig, BackendCmd, CensorKind, CensorRect, ChatFilter, ChatInfoDetails, ChatMessage,
    ChatSummary, EditTarget, FavSticker, GalleryItem, GalleryTab, GroupMember, LinkState,
    MessageKind, NotifSoundKind, PAGE_SIZE, PendingFile, PickerTab, Quote, StorageStats,
    ThemeMode, TypingActivity, UiEvent, WallpaperKind, now_unix,
};
use crate::ui::d2d::D2dRenderer;
use crate::ui::paint::{
    FrameLayout, PICKER_EMOJIS, PaintState, UiAction, compute_child_rects, paint_window, scale,
};
use crate::ui::theme::{ACCENT_PRESETS, GdiResources, Palette, to_wide};
use crate::ui::tray::{
    COPYDATA_OPEN_TARGET, NIN_BALLOONUSERCLICK, TrayIcon, WM_APP_FORCE_QUIT, WM_TRAY_CALLBACK,
};

const WM_APP_BACKEND: u32 = WM_APP + 1;
const WM_APP_SEND: u32 = WM_APP + 3;
const WM_APP_SEARCH_SUBMIT: u32 = WM_APP + 4;
const WM_APP_PAIR_SUBMIT: u32 = WM_APP + 5;
const WM_APP_HOTKEY_ESCAPE: u32 = WM_APP + 6;
const WM_APP_HOTKEY_SEARCH: u32 = WM_APP + 7;
const WM_APP_HOTKEY_ATTACH: u32 = WM_APP + 8;
const WM_APP_HOTKEY_TRAY: u32 = WM_APP + 9;
const WM_APP_PASTE: u32 = WM_APP + 10;
const WM_APP_HOTKEY_FIND: u32 = WM_APP + 11;
const WM_APP_HOTKEY_NEWCHAT: u32 = WM_APP + 12;
const WM_APP_HOTKEY_FOCUS: u32 = WM_APP + 13;
const WM_APP_HOTKEY_TOPMOST: u32 = WM_APP + 14;
const WM_APP_HOTKEY_ZOOM_IN: u32 = WM_APP + 15;
const WM_APP_HOTKEY_ZOOM_OUT: u32 = WM_APP + 16;
const WM_APP_HOTKEY_ZOOM_RESET: u32 = WM_APP + 17;
const WM_APP_INCHAT_NEXT: u32 = WM_APP + 18;
const WM_APP_INCHAT_PREV: u32 = WM_APP + 19;
const WM_APP_NEWCHAT_SUBMIT: u32 = WM_APP + 20;
const WM_APP_MENTION_UP: u32 = WM_APP + 21;
const WM_APP_MENTION_DOWN: u32 = WM_APP + 22;
const WM_APP_MENTION_ACCEPT: u32 = WM_APP + 23;
const WM_APP_VOICE_UPDATE: u32 = WM_APP + 24;

const EM_GETSEL: u32 = 0x00B0;
const EM_SETSEL: u32 = 0x00B1;

const PBT_APMRESUMESUSPEND: usize = 0x0007;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

const ID_TIMER_TYPING: usize = 1;
const ID_TIMER_HIGHLIGHT: usize = 2;
const ID_TIMER_TRIM: usize = 3;
const SIZE_MINIMIZED: usize = 1;
const TYPING_TTL: Duration = Duration::from_secs(12);
const COMPOSING_THROTTLE: Duration = Duration::from_secs(4);

const ID_SEARCH_EDIT: isize = 101;
const ID_COMPOSER_EDIT: isize = 102;
const ID_PHONE_EDIT: isize = 103;
const ID_INCHAT_EDIT: isize = 104;
const ID_NEWCHAT_EDIT: isize = 105;
const EN_CHANGE: u16 = 0x0300;
const EM_SETMARGINS: u32 = 0x00D3;
const EC_LEFTMARGIN: WPARAM = 1;
const EC_RIGHTMARGIN: WPARAM = 2;

const MENU_REPLY: u32 = 2001;
const MENU_COPY: u32 = 2002;
const MENU_MEDIA: u32 = 2003;
const MENU_EDIT: u32 = 2004;
const MENU_DELETE_ME: u32 = 2005;
const MENU_DELETE_ALL: u32 = 2006;
const MENU_STAR: u32 = 2007;
const MENU_FORWARD: u32 = 2008;
const MENU_SAVE_STICKER: u32 = 2009;
const MENU_REACT_THUMBS: u32 = 2010;
const MENU_REACT_HEART: u32 = 2011;
const MENU_REACT_LAUGH: u32 = 2012;
const MENU_REACT_PRAY: u32 = 2013;
const MENU_REACT_OTHER: u32 = 2014;
const MENU_REMOVE_FAV_STICKER: u32 = 2020;

const CHAT_MENU_PIN: u32 = 2101;
const CHAT_MENU_MUTE: u32 = 2102;
const CHAT_MENU_ARCHIVE: u32 = 2103;
const CHAT_MENU_UNREAD: u32 = 2104;

const THEME_AUTO: u32 = 2201;
const THEME_DARK: u32 = 2202;
const THEME_LIGHT: u32 = 2203;
const THEME_OLED: u32 = 2204;
const THEME_ACCENT_BASE: u32 = 2210; // 2210..2219 presets
const THEME_ACCENT_CUSTOM: u32 = 2225;
const THEME_WP_SOLID: u32 = 2230;
const THEME_WP_PATTERN: u32 = 2231;
const THEME_WP_IMAGE: u32 = 2232;
const THEME_WP_CLEAR: u32 = 2233;
const THEME_DIM_20: u32 = 2240;
const THEME_DIM_40: u32 = 2241;
const THEME_DIM_60: u32 = 2242;
const THEME_DIM_80: u32 = 2243;
const THEME_ZOOM_IN: u32 = 2250;
const THEME_ZOOM_OUT: u32 = 2251;
const THEME_ZOOM_RESET: u32 = 2252;
const THEME_RESET_ALL: u32 = 2299;
const SETTINGS_TOPMOST: u32 = 2260;
const SETTINGS_TRAY: u32 = 2261;
const SETTINGS_LOGOUT: u32 = 2262;
const SETTINGS_RELINK: u32 = 2263;
const SETTINGS_CLOSE_TO_TRAY: u32 = 2264;
const SETTINGS_AUTOSTART: u32 = 2265;
const SETTINGS_REGISTER_PROTO: u32 = 2266;
const SETTINGS_STORAGE: u32 = 2267;
const SETTINGS_QUIT: u32 = 2268;
const NOTIF_SOUND_CHIME: u32 = 2270;
const NOTIF_SOUND_SYSTEM: u32 = 2271;
const NOTIF_SOUND_CUSTOM: u32 = 2272;
const NOTIF_SOUND_OFF: u32 = 2273;
const NOTIF_SOUND_TEST: u32 = 2274;
const NOTIF_HIDE_PREVIEW: u32 = 2275;

const TRAY_OPEN: u32 = 3001;
const TRAY_QUIT: u32 = 3002;
const TRAY_HIDE: u32 = 3003;

struct EditSubclassData {
    orig_proc: WNDPROC,
    placeholder: Vec<u16>,
    multiline: bool,
}

struct AppState {
    hwnd: HWND,
    data_dir: PathBuf,
    dpi: u32,
    width: i32,
    height: i32,
    appearance: AppearanceConfig,
    palette: Palette,
    gdi: GdiResources,
    d2d: D2dRenderer,
    backend: BackendHandle,
    tray: TrayIcon,
    search_edit: HWND,
    composer_edit: HWND,
    phone_edit: HWND,
    inchat_edit: HWND,
    newchat_edit: HWND,
    link: LinkState,
    force_offline_view: bool,
    want_pairing_view: bool,
    sidebar_hidden: bool,
    always_on_top: bool,
    chat_filter: ChatFilter,
    new_chat_open: bool,
    inchat_search_open: bool,
    inchat_matches: Vec<usize>,
    inchat_match_pos: usize,
    inchat_match_label: String,
    highlight_msg_id: Option<String>,
    unread_below: u32,
    gallery_open: bool,
    gallery_tab: GalleryTab,
    gallery_items: Vec<GalleryItem>,
    gallery_scroll: i32,
    info_open: bool,
    chat_info: Option<ChatInfoDetails>,
    info_scroll: i32,
    group_members: Vec<GroupMember>,
    mention_candidates: Vec<GroupMember>,
    mention_selected: usize,
    mention_token_range: Option<(usize, usize)>,
    pending_mentions: Vec<GroupMember>,
    chats: Vec<ChatSummary>,
    active_chat: Option<String>,
    messages: Vec<ChatMessage>,
    has_more_messages: bool,
    loading_older: bool,
    search_hits: Option<Vec<ChatMessage>>,
    starred_hits: Option<Vec<ChatMessage>>,
    pending_jump_msg_id: Option<String>,
    drafts: HashMap<String, String>,
    reply_to: Option<Quote>,
    edit_target: Option<EditTarget>,
    pending_files: Vec<PendingFile>,
    typing_entries: HashMap<String, (String, Instant)>,
    typing_labels: HashMap<String, String>,
    typing_timer_active: bool,
    last_typing_sent: Option<(String, Instant)>,
    notice: Option<(String, bool)>,
    chat_scroll: i32,
    msg_scroll: i32,
    hover_chat: Option<usize>,
    hover_hand: bool,
    layout: FrameLayout,
    suppress_search_event: bool,
    suppress_composer_event: bool,
    // v0.6.0 state
    voice: VoicePlayer,
    voice_error: Arc<Mutex<Option<String>>>,
    picker_open: bool,
    picker_tab: PickerTab,
    picker_reaction_target: Option<(String, String, String, bool)>,
    fav_stickers: Vec<FavSticker>,
    fav_stickers_loaded: bool,
    forward_target: Option<(String, String, String)>,
    forward_scroll: i32,
    lightbox_path: Option<PathBuf>,
    lightbox_zoom: u16,
    lightbox_pan: (i32, i32),
    lightbox_drag: Option<(i32, i32, i32, i32)>,
    requested_avatars: HashSet<String>,
    // v0.7.0 notification & screenshot censor state
    last_notif_sound: Option<Instant>,
    last_notified_chat_jid: Option<String>,
    censor_pending_idx: Option<usize>,
    censor_kind: CensorKind,
    censor_rects: Vec<CensorRect>,
    censor_drag_start: Option<(f32, f32)>,
    censor_draft: Option<CensorRect>,
    // v1.0.0 background mode, deep-link, history, HD & storage state
    force_quit: bool,
    loading_older_from_phone: bool,
    pending_hd_mode: bool,
    pending_scroll_to_msg_id: Option<String>,
    pending_open_target: Option<String>,
    storage_open: bool,
    storage_stats: Option<StorageStats>,
    storage_loading: bool,
}

impl AppState {
    fn show_pairing_screen(&self) -> bool {
        if self.force_offline_view && !self.chats.is_empty() {
            return false;
        }
        if self.want_pairing_view {
            return true;
        }
        matches!(
            self.link,
            LinkState::QrCode(_) | LinkState::PairingCode(_) | LinkState::LoggedOut
        ) || (matches!(self.link, LinkState::Connecting) && self.chats.is_empty())
    }

    fn sync_child_controls(&mut self) {
        let show_pairing = self.show_pairing_screen();
        let modal_open = self.lightbox_path.is_some()
            || self.forward_target.is_some()
            || self.censor_pending_idx.is_some();
        let rects = compute_child_rects(
            self.width,
            self.height,
            self.dpi,
            show_pairing,
            self.active_chat.is_some(),
            self.sidebar_hidden,
            self.inchat_search_open,
            self.new_chat_open,
            self.gallery_open || self.info_open || self.storage_open,
            modal_open,
        );
        // SAFETY: child HWNDs belong to this window and remain valid until WM_DESTROY.
        unsafe {
            position_child(self.search_edit, rects.search_edit);
            position_child(self.composer_edit, rects.composer_edit);
            position_child(self.phone_edit, rects.phone_edit);
            position_child(self.inchat_edit, rects.inchat_edit);
            position_child(self.newchat_edit, rects.newchat_edit);
        }
    }

    fn apply_theme_and_fonts(&mut self) {
        self.palette = Palette::from_appearance(&self.appearance);
        self.gdi = GdiResources::new(self.dpi, &self.palette, self.appearance.font_zoom);
        self.d2d
            .update_dpi_and_zoom(self.dpi, self.appearance.font_zoom);
        theme::apply_titlebar_theme(self.hwnd, &self.palette);
        // SAFETY: sending WM_SETFONT and repainting valid child EDIT controls.
        unsafe {
            let margin = ((scale(6, self.dpi) as usize) << 16) | (scale(6, self.dpi) as usize);
            for ctrl in [
                self.search_edit,
                self.composer_edit,
                self.phone_edit,
                self.inchat_edit,
                self.newchat_edit,
            ] {
                if !ctrl.is_null() {
                    SendMessageW(ctrl, WM_SETFONT, self.gdi.font_regular as WPARAM, 1);
                    SendMessageW(
                        ctrl,
                        EM_SETMARGINS,
                        EC_LEFTMARGIN | EC_RIGHTMARGIN,
                        margin as LPARAM,
                    );
                    InvalidateRect(ctrl, std::ptr::null(), 1);
                }
            }
        }
        self.invalidate();
    }

    fn save_appearance_and_apply(&mut self) {
        self.apply_theme_and_fonts();
        self.backend
            .send(BackendCmd::SaveAppearance(self.appearance.clone()));
    }

    fn invalidate(&self) {
        // SAFETY: invalidates client rect for a clean event-driven repaint.
        unsafe {
            InvalidateRect(self.hwnd, std::ptr::null(), 0);
        }
    }

    fn drain_backend_events(&mut self) {
        let events = self.backend.drain_events();
        if events.is_empty() {
            return;
        }
        let mut need_layout = false;
        for ev in events {
            match ev {
                UiEvent::LinkChanged(state) => {
                    if matches!(state, LinkState::Connected { .. }) {
                        self.force_offline_view = false;
                        self.want_pairing_view = false;
                        self.schedule_idle_trim(4000);
                        if let Some(target) = self.pending_open_target.take() {
                            self.open_target_str(&target);
                        }
                    }
                    self.link = state;
                    self.update_tray_tooltip();
                    need_layout = true;
                }
                UiEvent::ChatsLoaded(chats) => {
                    self.chats = chats;
                    self.update_tray_tooltip();
                    self.queue_visible_avatars();
                    if let Some(target) = self.pending_open_target.take() {
                        self.open_target_str(&target);
                    } else if self.active_chat.is_none()
                        && !self.show_pairing_screen()
                        && let Some(first) = self.chats.first()
                    {
                        let jid = first.jid.clone();
                        self.open_chat(jid);
                    } else if let Some(active) = self.active_chat.clone()
                        && self.messages.is_empty()
                    {
                        self.backend.send(BackendCmd::LoadMessages {
                            chat_jid: active,
                            before_ts: None,
                            limit: PAGE_SIZE,
                        });
                    }
                    need_layout = true;
                }
                UiEvent::MessagesLoaded {
                    chat_jid,
                    messages,
                    prepend,
                    has_more,
                } => {
                    if self.active_chat.as_deref() == Some(chat_jid.as_str()) {
                        self.loading_older = false;
                        self.has_more_messages = has_more;
                        let was_empty = self.messages.is_empty();
                        if prepend {
                            let mut combined = messages;
                            combined.extend(std::mem::take(&mut self.messages));
                            self.messages = combined;
                        } else {
                            self.messages = messages;
                            if was_empty {
                                self.msg_scroll = 0;
                            }
                        }
                        if let Some(target_id) = self.pending_jump_msg_id.clone()
                            && self.messages.iter().any(|m| m.id == target_id)
                        {
                            self.pending_jump_msg_id = None;
                            self.pending_scroll_to_msg_id = Some(target_id.clone());
                            self.highlight_msg_id = Some(target_id);
                            unsafe {
                                SetTimer(self.hwnd, ID_TIMER_HIGHLIGHT, 2000, None);
                            }
                        }
                        self.queue_visible_stickers();
                    }
                }
                UiEvent::MessageIncoming {
                    chat_jid,
                    chat_name,
                    message,
                    notify,
                } => {
                    if self.active_chat.as_deref() == Some(chat_jid.as_str()) {
                        if let Some(slot) = self.messages.iter_mut().find(|m| m.id == message.id) {
                            *slot = message.clone();
                        } else {
                            self.messages.push(message.clone());
                            if self.msg_scroll < 60 {
                                self.msg_scroll = 0;
                                self.unread_below = 0;
                            } else if !message.from_me {
                                self.unread_below = self.unread_below.saturating_add(1);
                            }
                        }
                        if message.kind == MessageKind::Sticker {
                            self.queue_visible_stickers();
                        }
                        if self.gallery_open {
                            self.backend.send(BackendCmd::LoadGallery {
                                chat_jid: chat_jid.clone(),
                                tab: self.gallery_tab,
                            });
                        }
                        if self.inchat_search_open {
                            self.refresh_inchat_matches(false);
                        }
                        if notify && self.window_is_active() {
                            self.backend.send(BackendCmd::MarkRead {
                                chat_jid: chat_jid.clone(),
                            });
                        }
                    }
                    if notify {
                        let active_this_chat = self.window_is_active()
                            && self.active_chat.as_deref() == Some(chat_jid.as_str());
                        if !active_this_chat {
                            let cooldown_ok = self
                                .last_notif_sound
                                .is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
                            if cooldown_ok {
                                self.last_notif_sound = Some(Instant::now());
                                crate::audio::play_notification_sound(
                                    self.appearance.notif_sound,
                                    self.appearance.notif_wav_path.as_deref(),
                                );
                            }
                            if !self.window_is_active() {
                                self.last_notified_chat_jid = Some(chat_jid.clone());
                                let (title, preview) = if self.appearance.hide_notif_preview {
                                    (
                                        "WhatsLite".to_owned(),
                                        format!("Pesan baru dari {chat_name}"),
                                    )
                                } else {
                                    let body = if !message.body.is_empty() {
                                        message.body.chars().take(90).collect::<String>()
                                    } else {
                                        format!("[{}]", message.kind.label())
                                    };
                                    (chat_name.clone(), body)
                                };
                                self.tray.show_balloon(&title, &preview);
                                dialogs::flash_taskbar_once(self.hwnd);
                            }
                        }
                    }
                }
                UiEvent::SearchResults { query, results } => {
                    self.search_hits = Some(results);
                    self.notice = Some((format!("Pencarian lokal: \"{query}\""), false));
                }
                UiEvent::MediaReady {
                    chat_jid,
                    msg_id,
                    path,
                    open_after,
                } => {
                    let mut was_sticker = false;
                    if self.active_chat.as_deref() == Some(chat_jid.as_str()) {
                        if let Some(msg) = self.messages.iter_mut().find(|m| m.id == msg_id) {
                            was_sticker = msg.kind == MessageKind::Sticker;
                            if let Some(media) = &mut msg.media {
                                media.local_path = Some(path.clone());
                            }
                        }
                        for item in &mut self.gallery_items {
                            if item.msg_id == msg_id {
                                item.local_path = Some(path.clone());
                            }
                        }
                    }
                    self.d2d.clear_thumb_cache();
                    if open_after || !was_sticker {
                        self.notice = Some((
                            if open_after {
                                "Lampiran selesai diunduh.".into()
                            } else {
                                "Foto selesai diunduh — klik foto untuk membuka ukuran penuh.".into()
                            },
                            false,
                        ));
                    }
                    if open_after {
                        dialogs::open_attachment_safely(self.hwnd, &path);
                    }
                }
                UiEvent::MessageStatusUpdated {
                    chat_jid,
                    msg_ids,
                    status,
                } => {
                    if self.active_chat.as_deref() == Some(chat_jid.as_str()) {
                        for m in &mut self.messages {
                            if msg_ids.iter().any(|id| id == &m.id) && status > m.status {
                                m.status = status;
                            }
                        }
                    }
                }
                UiEvent::MessageEdited {
                    chat_jid,
                    msg_id,
                    new_body,
                } => {
                    if self.active_chat.as_deref() == Some(chat_jid.as_str())
                        && let Some(m) = self.messages.iter_mut().find(|m| m.id == msg_id)
                    {
                        m.body = new_body;
                        m.edited = true;
                    }
                }
                UiEvent::MessageRevoked { chat_jid, msg_id } => {
                    if self.active_chat.as_deref() == Some(chat_jid.as_str())
                        && let Some(m) = self.messages.iter_mut().find(|m| m.id == msg_id)
                    {
                        m.deleted = true;
                        m.body.clear();
                        m.reactions.clear();
                        m.media = None;
                    }
                }
                UiEvent::MessageDeletedLocal { chat_jid, msg_id } => {
                    if self.active_chat.as_deref() == Some(chat_jid.as_str()) {
                        self.messages.retain(|m| m.id != msg_id);
                    }
                }
                UiEvent::ChatTyping {
                    chat_jid,
                    actor,
                    activity,
                } => {
                    match activity {
                        TypingActivity::Idle => {
                            self.typing_entries.remove(&chat_jid);
                            self.typing_labels.remove(&chat_jid);
                        }
                        TypingActivity::Typing | TypingActivity::Recording => {
                            let action_txt = if activity == TypingActivity::Recording {
                                "sedang merekam suara..."
                            } else {
                                "sedang mengetik..."
                            };
                            let label = match actor {
                                Some(name) if !name.is_empty() => format!("{name} {action_txt}"),
                                _ => action_txt.to_owned(),
                            };
                            self.typing_entries
                                .insert(chat_jid.clone(), (label.clone(), Instant::now()));
                            self.typing_labels.insert(chat_jid, label);
                        }
                    }
                    self.sync_typing_timer();
                }
                UiEvent::ContactsUpdated => {
                    if let Some(active) = self.active_chat.clone() {
                        let count = self.messages.len().max(PAGE_SIZE);
                        self.backend.send(BackendCmd::LoadMessages {
                            chat_jid: active.clone(),
                            before_ts: None,
                            limit: count,
                        });
                        if active.ends_with("@g.us") {
                            self.backend
                                .send(BackendCmd::LoadGroupMembers { chat_jid: active });
                        }
                    }
                }
                UiEvent::GalleryLoaded {
                    chat_jid,
                    tab,
                    items,
                } => {
                    if self.gallery_open
                        && self.active_chat.as_deref() == Some(chat_jid.as_str())
                        && self.gallery_tab == tab
                    {
                        self.gallery_items = items;
                        self.gallery_scroll = 0;
                    }
                }
                UiEvent::GroupMembersLoaded { chat_jid, members } => {
                    if self.active_chat.as_deref() == Some(chat_jid.as_str()) {
                        self.group_members = members;
                        self.update_mention_candidates();
                    }
                }
                UiEvent::MessageStarred {
                    chat_jid,
                    msg_id,
                    starred,
                } => {
                    if self.active_chat.as_deref() == Some(chat_jid.as_str())
                        && let Some(m) = self.messages.iter_mut().find(|m| m.id == msg_id)
                    {
                        m.starred = starred;
                    }
                    if self.chat_filter == ChatFilter::Starred {
                        self.backend.send(BackendCmd::LoadStarredMessages);
                    }
                }
                UiEvent::StarredMessagesLoaded(items) => {
                    self.starred_hits = Some(items);
                }
                UiEvent::FavStickersLoaded(stickers) => {
                    self.fav_stickers = stickers;
                    self.fav_stickers_loaded = true;
                }
                UiEvent::PollUpdated {
                    chat_jid,
                    msg_id,
                    poll,
                } => {
                    if self.active_chat.as_deref() == Some(chat_jid.as_str())
                        && let Some(m) = self.messages.iter_mut().find(|m| m.id == msg_id)
                    {
                        m.poll = Some(poll);
                    }
                }
                UiEvent::ChatInfoLoaded(info) => {
                    if self.info_open && self.active_chat.as_deref() == Some(info.chat_jid.as_str())
                    {
                        self.chat_info = Some(info);
                    }
                }
                UiEvent::GroupInviteLinkReady { chat_jid, url } => {
                    if let Some(info) = self.chat_info.as_mut()
                        && info.chat_jid == chat_jid
                    {
                        info.invite_link = Some(url.clone());
                    }
                    if dialogs::copy_to_clipboard(self.hwnd, &url) {
                        self.notice = Some((format!("Link undangan grup disalin: {url}"), false));
                    } else {
                        self.notice = Some((format!("Link undangan grup: {url}"), false));
                    }
                }
                UiEvent::AvatarReady { chat_jid, path } => {
                    if let Some(chat) = self.chats.iter_mut().find(|c| c.jid == chat_jid) {
                        chat.avatar_path = Some(path);
                    }
                }
                UiEvent::AudioReadyToPlay {
                    chat_jid,
                    msg_id,
                    path,
                } => {
                    if self.active_chat.as_deref() == Some(chat_jid.as_str())
                        && let Some(msg) = self.messages.iter_mut().find(|m| m.id == msg_id)
                        && let Some(media) = &mut msg.media
                    {
                        media.local_path = Some(path.clone());
                    }
                    self.start_voice_playback(chat_jid, msg_id, path);
                }
                UiEvent::AppearanceLoaded(cfg) => {
                    self.appearance = cfg;
                    self.d2d.clear_wallpaper_cache();
                    self.apply_theme_and_fonts();
                }
                UiEvent::StorageStatsLoaded(stats) => {
                    self.storage_stats = Some(stats);
                    self.storage_loading = false;
                    self.d2d.clear_thumb_cache();
                    self.d2d.clear_avatar_cache();
                    self.requested_avatars.clear();
                }
                UiEvent::HistorySynced {
                    chat_jid,
                    added_messages,
                } => {
                    self.loading_older_from_phone = false;
                    if added_messages > 0
                        && let Some(active) = self.active_chat.clone()
                        && (chat_jid.is_none() || chat_jid.as_deref() == Some(active.as_str()))
                    {
                        let limit = (self.messages.len() + added_messages).clamp(PAGE_SIZE, 200);
                        self.backend.send(BackendCmd::LoadMessages {
                            chat_jid: active,
                            before_ts: None,
                            limit,
                        });
                    }
                }
                UiEvent::QuoteNotFoundInArchive { .. } => {
                    self.pending_jump_msg_id = None;
                    self.pending_scroll_to_msg_id = None;
                    self.notice = Some((
                        "Pesan asli belum ada di arsip lokal — klik 'Tarik riwayat lebih lama dari HP' di atas."
                            .into(),
                        false,
                    ));
                }
                UiEvent::TrimMemoryHint => {
                    self.schedule_idle_trim(3500);
                }
                UiEvent::OpenChatRequested(jid) => {
                    self.new_chat_open = false;
                    set_edit_text(self.newchat_edit, "");
                    self.chat_filter = ChatFilter::All;
                    self.open_chat(jid);
                    need_layout = true;
                }
                UiEvent::OpenChatWithDraft {
                    chat_jid,
                    prefill_text,
                } => {
                    self.new_chat_open = false;
                    self.force_offline_view = false;
                    set_edit_text(self.newchat_edit, "");
                    self.chat_filter = ChatFilter::All;
                    self.open_chat(chat_jid);
                    if let Some(txt) = prefill_text
                        && !txt.is_empty()
                    {
                        self.set_composer_text_silently(&txt);
                        self.notice = Some((
                            "Draf pesan dari tautan WhatsApp siap — tekan Enter untuk mengirim."
                                .into(),
                            false,
                        ));
                    }
                    need_layout = true;
                }
                UiEvent::StatusNotice(msg) => {
                    self.notice = Some((msg, false));
                }
                UiEvent::Error(err) => {
                    self.notice = Some((err, true));
                }
            }
        }
        if need_layout {
            self.sync_child_controls();
        }
        self.invalidate();
    }

    fn window_is_active(&self) -> bool {
        // SAFETY: queries visibility & minimized state of our own window.
        unsafe { IsWindowVisible(self.hwnd) != 0 && IsIconic(self.hwnd) == 0 }
    }

    fn sync_typing_timer(&mut self) {
        let should_run = !self.typing_entries.is_empty();
        if should_run && !self.typing_timer_active {
            unsafe {
                SetTimer(self.hwnd, ID_TIMER_TYPING, 2000, None);
            }
            self.typing_timer_active = true;
        } else if !should_run && self.typing_timer_active {
            unsafe {
                KillTimer(self.hwnd, ID_TIMER_TYPING);
            }
            self.typing_timer_active = false;
        }
    }

    fn expire_stale_typing(&mut self) {
        let now = Instant::now();
        let before = self.typing_entries.len();
        self.typing_entries
            .retain(|_, (_, ts)| now.saturating_duration_since(*ts) < TYPING_TTL);
        if self.typing_entries.len() != before {
            self.typing_labels.clear();
            for (jid, (lbl, _)) in &self.typing_entries {
                self.typing_labels.insert(jid.clone(), lbl.clone());
            }
            self.sync_typing_timer();
            self.invalidate();
        }
    }

    fn notify_local_typing(&mut self) {
        let Some(chat_jid) = self.active_chat.clone() else {
            return;
        };
        if self.edit_target.is_some() {
            return;
        }
        let now = Instant::now();
        let should_send = match &self.last_typing_sent {
            Some((prev, ts)) if prev == &chat_jid => {
                now.saturating_duration_since(*ts) >= COMPOSING_THROTTLE
            }
            _ => true,
        };
        if should_send {
            self.last_typing_sent = Some((chat_jid.clone(), now));
            self.backend.send(BackendCmd::SendChatState {
                chat_jid,
                typing: true,
            });
        }
    }

    fn clear_local_typing(&mut self) {
        if let Some((prev_chat, _)) = self.last_typing_sent.take() {
            self.backend.send(BackendCmd::SendChatState {
                chat_jid: prev_chat,
                typing: false,
            });
        }
    }

    fn clear_pending_files(&mut self, delete_temps: bool) {
        if delete_temps {
            for pf in self.pending_files.drain(..) {
                if pf.cleanup_on_cancel {
                    let _ = std::fs::remove_file(&pf.path);
                }
            }
        } else {
            self.pending_files.clear();
        }
        self.pending_hd_mode = false;
    }

    fn remove_pending_file(&mut self, idx: usize) {
        if idx < self.pending_files.len() {
            let pf = self.pending_files.remove(idx);
            if pf.cleanup_on_cancel {
                let _ = std::fs::remove_file(&pf.path);
            }
            self.invalidate();
        }
    }

    fn stage_files(&mut self, raw_paths: Vec<PathBuf>, cleanup_on_cancel: bool) {
        let (valid, skipped_dirs) = dialogs::filter_dropped_files(raw_paths);
        if valid.is_empty() {
            let msg = if skipped_dirs > 0 {
                "Folder tidak dapat dikirim langsung — pilih atau seret file foto/dokumen."
            } else {
                "Tidak ada file valid yang dapat dilampirkan."
            };
            self.notice = Some((msg.into(), true));
            self.invalidate();
            return;
        }
        if self.edit_target.is_some() {
            self.edit_target = None;
            self.set_composer_text_silently("");
        }
        let incoming = dialogs::build_pending_files(valid, cleanup_on_cancel);
        let mut added = 0usize;
        for pf in incoming {
            if self.pending_files.len() >= dialogs::MAX_DROP_FILES {
                break;
            }
            if !self.pending_files.iter().any(|p| p.path == pf.path) {
                self.pending_files.push(pf);
                added += 1;
            }
        }
        if added > 0 {
            self.notice = Some((
                format!(
                    "{} file siap dikirim — ketik caption lalu tekan Enter atau klik Kirim.",
                    self.pending_files.len()
                ),
                false,
            ));
        }
        unsafe {
            SetFocus(self.composer_edit);
        }
        self.invalidate();
    }

    fn handle_paste(&mut self) -> bool {
        if self.show_pairing_screen() || self.active_chat.is_none() {
            return false;
        }
        let paste_dir = self.data_dir.join("pasted");
        match dialogs::read_clipboard_attachment(self.hwnd, &paste_dir) {
            Ok(dialogs::ClipboardPaste::Files(paths)) => {
                self.stage_files(paths, false);
                true
            }
            Ok(dialogs::ClipboardPaste::ImageFile(path)) => {
                self.stage_files(vec![path], true);
                true
            }
            Ok(dialogs::ClipboardPaste::PlainText) => false,
            Err(err) => {
                self.notice = Some((err, true));
                self.invalidate();
                true
            }
        }
    }

    fn set_composer_text_silently(&mut self, text: &str) {
        self.suppress_composer_event = true;
        set_edit_text(self.composer_edit, text);
        self.suppress_composer_event = false;
    }

    fn open_chat(&mut self, jid: String) {
        // Persist draft for the previous chat before switching away.
        if let Some(prev_jid) = self.active_chat.clone()
            && self.edit_target.is_none()
        {
            let cur = read_edit_text(self.composer_edit);
            if cur.trim().is_empty() {
                self.drafts.remove(&prev_jid);
            } else {
                self.drafts.insert(prev_jid, cur);
            }
        }

        self.clear_local_typing();
        self.clear_pending_files(true);
        self.edit_target = None;
        self.inchat_search_open = false;
        self.inchat_matches.clear();
        self.inchat_match_label.clear();
        set_edit_text(self.inchat_edit, "");
        self.highlight_msg_id = None;
        self.unread_below = 0;
        self.mention_candidates.clear();
        self.mention_token_range = None;
        self.mention_selected = 0;
        self.pending_mentions.clear();
        self.group_members.clear();
        self.group_members.shrink_to_fit();
        if self.gallery_open {
            self.gallery_items.clear();
            self.gallery_scroll = 0;
        }
        if self.info_open {
            self.chat_info = None;
            self.info_scroll = 0;
        }
        self.picker_open = false;
        self.picker_reaction_target = None;

        let restored_draft = self.drafts.get(&jid).cloned().unwrap_or_default();
        self.set_composer_text_silently(&restored_draft);
        self.active_chat = Some(jid.clone());
        self.messages.clear();
        self.messages.shrink_to_fit();
        self.has_more_messages = false;
        self.loading_older = false;
        self.loading_older_from_phone = false;
        self.msg_scroll = 0;
        self.reply_to = None;
        self.schedule_idle_trim(5000);
        self.backend.send(BackendCmd::LoadMessages {
            chat_jid: jid.clone(),
            before_ts: None,
            limit: PAGE_SIZE,
        });
        if jid.ends_with("@g.us") {
            self.backend.send(BackendCmd::LoadGroupMembers {
                chat_jid: jid.clone(),
            });
        }
        if self.gallery_open {
            self.backend.send(BackendCmd::LoadGallery {
                chat_jid: jid.clone(),
                tab: self.gallery_tab,
            });
        }
        if self.info_open {
            self.backend.send(BackendCmd::LoadChatInfo {
                chat_jid: jid.clone(),
            });
        }
        self.backend.send(BackendCmd::MarkRead { chat_jid: jid });
        self.sync_child_controls();
        // SAFETY: focus composer for instant keyboard typing.
        unsafe {
            SetFocus(self.composer_edit);
        }
        self.invalidate();
    }

    /// Lazily queues up to 4 latest undownloaded stickers in the active chat so stickers appear automatically
    /// while keeping network & RAM strictly bounded.
    fn queue_visible_stickers(&self) {
        let mut queued = 0usize;
        for msg in self.messages.iter().rev() {
            if msg.deleted || msg.kind != MessageKind::Sticker {
                continue;
            }
            if let Some(media) = &msg.media
                && media.local_path.as_deref().is_none_or(|p| !p.is_file())
                && media.has_download_key
            {
                self.backend.send(BackendCmd::AutoDownloadSticker {
                    chat_jid: msg.chat_jid.clone(),
                    msg_id: msg.id.clone(),
                });
                queued += 1;
                if queued >= 4 {
                    break;
                }
            }
        }
    }

    fn toggle_gallery(&mut self) {
        if self.active_chat.is_none() || self.show_pairing_screen() {
            return;
        }
        if self.gallery_open {
            self.close_gallery();
            return;
        }
        if self.info_open {
            self.info_open = false;
            self.chat_info = None;
            self.info_scroll = 0;
        }
        if self.storage_open {
            self.storage_open = false;
            self.storage_stats = None;
        }
        self.gallery_open = true;
        self.gallery_scroll = 0;
        if let Some(chat_jid) = self.active_chat.clone() {
            self.backend.send(BackendCmd::LoadGallery {
                chat_jid,
                tab: self.gallery_tab,
            });
        }
        self.sync_child_controls();
        self.invalidate();
    }

    fn toggle_chat_info(&mut self) {
        if self.active_chat.is_none() || self.show_pairing_screen() {
            return;
        }
        if self.info_open {
            self.close_chat_info();
            return;
        }
        if self.gallery_open {
            self.gallery_open = false;
            self.gallery_items.clear();
            self.gallery_items.shrink_to_fit();
            self.gallery_scroll = 0;
        }
        if self.storage_open {
            self.storage_open = false;
            self.storage_stats = None;
        }
        self.info_open = true;
        self.info_scroll = 0;
        self.chat_info = None;
        if let Some(chat_jid) = self.active_chat.clone() {
            self.backend.send(BackendCmd::LoadChatInfo { chat_jid });
        }
        self.sync_child_controls();
        self.invalidate();
    }

    fn close_chat_info(&mut self) {
        if !self.info_open {
            return;
        }
        self.info_open = false;
        self.info_scroll = 0;
        self.chat_info = None;
        self.sync_child_controls();
        self.schedule_idle_trim(2000);
        self.invalidate();
    }

    fn open_storage_panel(&mut self) {
        if self.show_pairing_screen() {
            return;
        }
        if self.gallery_open {
            self.gallery_open = false;
            self.gallery_items.clear();
            self.gallery_items.shrink_to_fit();
            self.gallery_scroll = 0;
        }
        if self.info_open {
            self.info_open = false;
            self.chat_info = None;
            self.info_scroll = 0;
        }
        self.storage_open = true;
        self.storage_loading = true;
        self.backend.send(BackendCmd::InspectStorage);
        self.sync_child_controls();
        self.invalidate();
    }

    fn close_storage_panel(&mut self) {
        if !self.storage_open {
            return;
        }
        self.storage_open = false;
        self.storage_stats = None;
        self.storage_loading = false;
        self.sync_child_controls();
        self.schedule_idle_trim(2000);
        self.invalidate();
    }

    fn update_tray_tooltip(&self) {
        let unread_total: u32 = self
            .chats
            .iter()
            .filter(|c| !c.archived)
            .map(|c| c.unread)
            .sum();
        let tip = match &self.link {
            LinkState::Connected { .. } => {
                if unread_total > 0 {
                    format!("WhatsLite · {unread_total} pesan belum dibaca")
                } else {
                    "WhatsLite · Terhubung (berjalan di latar belakang)".into()
                }
            }
            LinkState::Connecting => "WhatsLite · Menghubungkan...".into(),
            LinkState::Disconnected(_) => "WhatsLite · Offline".into(),
            LinkState::QrCode(_) | LinkState::PairingCode(_) | LinkState::LoggedOut => {
                "WhatsLite · Menunggu tautan perangkat".into()
            }
        };
        self.tray.set_tooltip(&tip);
    }

    fn open_target_str(&mut self, raw: &str) -> bool {
        let Some(target) = crate::safety::parse_whatsapp_target(raw) else {
            return false;
        };
        self.restore_from_tray();
        self.backend.send(BackendCmd::OpenDeepLink {
            phone: target.phone,
            prefill_text: target.text,
        });
        true
    }

    fn handle_clicked_url(&mut self, url: &str) {
        if crate::safety::is_whatsapp_chat_url(url) && self.open_target_str(url) {
            return;
        }
        if !dialogs::open_url_safely(self.hwnd, url) {
            self.notice = Some(("Tautan tidak valid atau diblokir.".into(), true));
            self.invalidate();
        }
    }

    fn mark_chat_unread_action(&mut self, chat_jid: String, unread: bool) {
        if unread && self.active_chat.as_deref() == Some(chat_jid.as_str()) {
            // Save current draft and step out of the active chat so it stays visibly unread.
            if self.edit_target.is_none() {
                let cur = read_edit_text(self.composer_edit);
                if !cur.trim().is_empty() {
                    self.drafts.insert(chat_jid.clone(), cur);
                }
            }
            self.set_composer_text_silently("");
            self.active_chat = None;
            self.messages.clear();
            self.close_chat_info();
            self.close_gallery();
            self.sync_child_controls();
        }
        self.backend.send(BackendCmd::SetChatUnread { chat_jid, unread });
        self.notice = Some((
            if unread {
                "Chat ditandai belum dibaca.".into()
            } else {
                "Chat ditandai sudah dibaca.".into()
            },
            false,
        ));
        self.invalidate();
    }

    fn open_lightbox(&mut self, path: PathBuf) {
        self.picker_open = false;
        self.picker_reaction_target = None;
        self.lightbox_path = Some(path);
        self.lightbox_zoom = 100;
        self.lightbox_pan = (0, 0);
        self.lightbox_drag = None;
        self.sync_child_controls();
        unsafe { SetFocus(self.hwnd) };
        self.invalidate();
    }

    fn close_lightbox(&mut self) {
        if self.lightbox_path.is_none() {
            return;
        }
        self.lightbox_path = None;
        self.lightbox_zoom = 100;
        self.lightbox_pan = (0, 0);
        self.lightbox_drag = None;
        self.d2d.clear_lightbox_cache();
        self.sync_child_controls();
        self.schedule_idle_trim(1500);
        if self.active_chat.is_some() {
            unsafe { SetFocus(self.composer_edit) };
        }
        self.invalidate();
    }

    fn open_censor_for_pending(&mut self, idx: usize) {
        if self.pending_files.get(idx).is_none_or(|f| !f.is_image) {
            return;
        }
        self.picker_open = false;
        self.picker_reaction_target = None;
        self.censor_pending_idx = Some(idx);
        self.censor_rects.clear();
        self.censor_drag_start = None;
        self.censor_draft = None;
        self.d2d.clear_lightbox_cache();
        self.sync_child_controls();
        unsafe { SetFocus(self.hwnd) };
        self.invalidate();
    }

    fn close_censor(&mut self) {
        if self.censor_pending_idx.is_none() {
            return;
        }
        self.censor_pending_idx = None;
        self.censor_rects.clear();
        self.censor_rects.shrink_to_fit();
        self.censor_drag_start = None;
        self.censor_draft = None;
        self.d2d.clear_lightbox_cache();
        self.sync_child_controls();
        self.schedule_idle_trim(1500);
        if self.active_chat.is_some() {
            unsafe { SetFocus(self.composer_edit) };
        }
        self.invalidate();
    }

    fn apply_censor(&mut self) {
        let Some(idx) = self.censor_pending_idx else {
            return;
        };
        if self.censor_rects.is_empty() {
            self.close_censor();
            return;
        }
        let Some(orig_path) = self.pending_files.get(idx).map(|f| f.path.clone()) else {
            self.close_censor();
            return;
        };
        let paste_dir = self.data_dir.join("pasted");
        let ts = now_unix();
        let ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_millis())
            .unwrap_or(0);
        let out_path = paste_dir.join(format!("redacted-{ts}-{ms:03}.png"));
        match wic::apply_redactions_to_png(&orig_path, &self.censor_rects, &out_path) {
            Ok(()) => {
                if let Some(pf) = self.pending_files.get_mut(idx) {
                    let old_path = pf.path.clone();
                    let old_temp = pf.cleanup_on_cancel;
                    pf.path = out_path.clone();
                    pf.size = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(pf.size);
                    pf.cleanup_on_cancel = true;
                    if old_temp && old_path != out_path {
                        let _ = std::fs::remove_file(&old_path);
                    }
                }
                self.d2d.clear_thumb_cache();
                self.notice = Some((
                    format!(
                        "Sensor diterapkan ({} area tertutup) — tekan Enter / Kirim.",
                        self.censor_rects.len()
                    ),
                    false,
                ));
                self.close_censor();
            }
            Err(err) => {
                self.notice = Some((err, true));
                self.close_censor();
            }
        }
    }

    fn schedule_idle_trim(&self, delay_ms: u32) {
        unsafe {
            SetTimer(self.hwnd, ID_TIMER_TRIM, delay_ms, None);
        }
    }

    fn trim_idle_memory(&mut self, release_bitmaps: bool) {
        if release_bitmaps {
            self.d2d.clear_thumb_cache();
            self.d2d.clear_avatar_cache();
            self.d2d.clear_wallpaper_cache();
            self.d2d.clear_lightbox_cache();
        }
        if self.chat_filter != ChatFilter::Starred && self.starred_hits.is_some() {
            self.starred_hits = None;
        }
        if self.messages.capacity() > self.messages.len().saturating_add(32) {
            self.messages.shrink_to_fit();
        }
        if self.layout.hits.capacity() > self.layout.hits.len().saturating_add(64) {
            self.layout.hits.shrink_to_fit();
        }
        if self.layout.bubbles.capacity() > self.layout.bubbles.len().saturating_add(64) {
            self.layout.bubbles.shrink_to_fit();
        }
        self.backend.send(BackendCmd::TrimMemory);
        dialogs::trim_working_set();
    }

    fn start_voice_playback(&mut self, chat_jid: String, msg_id: String, path: PathBuf) {
        let hwnd_raw = self.hwnd as usize;
        let on_update = Arc::new(move || unsafe {
            let _ = PostMessageW(hwnd_raw as HWND, WM_APP_VOICE_UPDATE, 0, 0);
        });
        let err_slot = Arc::clone(&self.voice_error);
        let on_error = Arc::new(move |msg: String| {
            if let Ok(mut g) = err_slot.lock() {
                *g = Some(msg);
            }
            unsafe {
                let _ = PostMessageW(hwnd_raw as HWND, WM_APP_VOICE_UPDATE, 1, 0);
            }
        });
        self.voice.play(chat_jid, msg_id, path, on_update, on_error);
        self.invalidate();
    }

    fn insert_text_at_composer_caret(&mut self, text: &str) {
        let mut wide = read_edit_utf16(self.composer_edit);
        let mut sel_start: u32 = 0;
        let mut sel_end: u32 = 0;
        unsafe {
            SendMessageW(
                self.composer_edit,
                EM_GETSEL,
                (&mut sel_start as *mut u32) as WPARAM,
                (&mut sel_end as *mut u32) as LPARAM,
            );
        }
        let s_idx = (sel_start as usize).min(wide.len());
        let e_idx = (sel_end as usize).min(wide.len()).max(s_idx);
        let ins: Vec<u16> = text.encode_utf16().collect();
        let new_caret = s_idx + ins.len();
        wide.splice(s_idx..e_idx, ins);
        let updated = String::from_utf16_lossy(&wide);
        self.set_composer_text_silently(&updated);
        unsafe {
            SendMessageW(
                self.composer_edit,
                EM_SETSEL,
                new_caret as WPARAM,
                new_caret as LPARAM,
            );
            SetFocus(self.composer_edit);
        }
    }

    /// Lazily queues avatar fetches for up to 16 visible chats lacking a cached local avatar.
    fn queue_visible_avatars(&mut self) {
        let mut queued = 0usize;
        for chat in &self.chats {
            if chat.avatar_path.as_deref().is_some_and(|p| p.is_file()) {
                continue;
            }
            if self.requested_avatars.insert(chat.jid.clone()) {
                self.backend.send(BackendCmd::FetchAvatar {
                    chat_jid: chat.jid.clone(),
                });
                queued += 1;
                if queued >= 16 {
                    break;
                }
            }
        }
    }

    fn close_gallery(&mut self) {
        if !self.gallery_open {
            return;
        }
        self.gallery_open = false;
        self.gallery_scroll = 0;
        // Release gallery vector immediately so RAM stays minimal when closed.
        self.gallery_items.clear();
        self.gallery_items.shrink_to_fit();
        self.sync_child_controls();
        self.schedule_idle_trim(2000);
        self.invalidate();
    }

    fn update_mention_candidates(&mut self) {
        let is_group = self
            .active_chat
            .as_deref()
            .is_some_and(|j| j.ends_with("@g.us"));
        if !is_group || self.edit_target.is_some() || self.group_members.is_empty() {
            if !self.mention_candidates.is_empty() {
                self.mention_candidates.clear();
                self.mention_token_range = None;
                self.mention_selected = 0;
                self.invalidate();
            }
            return;
        }

        let wide = read_edit_utf16(self.composer_edit);
        let mut sel_start: u32 = 0;
        let mut sel_end: u32 = 0;
        unsafe {
            SendMessageW(
                self.composer_edit,
                EM_GETSEL,
                (&mut sel_start as *mut u32) as WPARAM,
                (&mut sel_end as *mut u32) as LPARAM,
            );
        }
        let caret = (sel_end as usize).min(wide.len());
        let mut at_pos = None;
        let mut i = caret;
        while i > 0 {
            i -= 1;
            let u = wide[i];
            if u == b'@' as u16 {
                let boundary_ok = i == 0
                    || matches!(
                        wide[i - 1],
                        0x20 | 0x09 | 0x0A | 0x0D | 0x28 | 0x5B | 0x2C
                    );
                if boundary_ok && caret.saturating_sub(i + 1) <= 24 {
                    at_pos = Some(i);
                }
                break;
            }
            if matches!(u, 0x0A | 0x0D) || caret.saturating_sub(i) > 25 {
                break;
            }
            // Stop searching across whitespace only if query already exceeded a single space
            if u == 0x20 && caret.saturating_sub(i) > 12 {
                break;
            }
        }

        let Some(start) = at_pos else {
            if !self.mention_candidates.is_empty() {
                self.mention_candidates.clear();
                self.mention_token_range = None;
                self.mention_selected = 0;
                self.invalidate();
            }
            return;
        };

        let query = String::from_utf16_lossy(&wide[start + 1..caret]).to_lowercase();
        let next: Vec<GroupMember> = self
            .group_members
            .iter()
            .filter(|m| {
                query.is_empty()
                    || m.display_name.to_lowercase().contains(&query)
                    || m.user_tag.contains(&query)
            })
            .take(6)
            .cloned()
            .collect();
        self.mention_candidates = next;
        self.mention_token_range = (!self.mention_candidates.is_empty()).then_some((start, caret));
        if self.mention_selected >= self.mention_candidates.len() {
            self.mention_selected = 0;
        }
        self.invalidate();
    }

    fn step_mention_selection(&mut self, delta: isize) {
        if self.mention_candidates.is_empty() {
            return;
        }
        let n = self.mention_candidates.len() as isize;
        self.mention_selected = (self.mention_selected as isize + delta).rem_euclid(n) as usize;
        self.invalidate();
    }

    fn accept_mention(&mut self, idx: usize) {
        let Some(member) = self.mention_candidates.get(idx).cloned() else {
            return;
        };
        let Some((start, end)) = self.mention_token_range.take() else {
            return;
        };
        let mut wide = read_edit_utf16(self.composer_edit);
        let safe_start = start.min(wide.len());
        let safe_end = end.min(wide.len());
        let insert_str = format!("@{} ", member.display_name);
        let insert_u16: Vec<u16> = insert_str.encode_utf16().collect();
        let new_caret = safe_start + insert_u16.len();
        wide.splice(safe_start..safe_end, insert_u16);
        let updated = String::from_utf16_lossy(&wide);
        self.set_composer_text_silently(&updated);
        unsafe {
            SendMessageW(
                self.composer_edit,
                EM_SETSEL,
                new_caret as WPARAM,
                new_caret as LPARAM,
            );
            SetFocus(self.composer_edit);
        }
        if !self.pending_mentions.iter().any(|m| m.jid == member.jid) {
            self.pending_mentions.push(member);
        }
        self.mention_candidates.clear();
        self.mention_selected = 0;
        self.invalidate();
    }

    fn jump_to_message_index(&mut self, msg_idx: usize) {
        let Some(msg_id) = self.messages.get(msg_idx).map(|m| m.id.clone()) else {
            return;
        };
        if let Some(&target_scroll) = self.layout.msg_scroll_targets.get(msg_idx) {
            self.msg_scroll = target_scroll.clamp(0, self.layout.max_msg_scroll);
            if self.msg_scroll < 60 {
                self.unread_below = 0;
            }
        }
        self.highlight_msg_id = Some(msg_id);
        unsafe {
            SetTimer(self.hwnd, ID_TIMER_HIGHLIGHT, 1600, None);
        }
        self.invalidate();
    }

    fn refresh_inchat_matches(&mut self, jump: bool) {
        let query = read_edit_text(self.inchat_edit).trim().to_lowercase();
        self.inchat_matches.clear();
        if query.is_empty() {
            self.inchat_match_label.clear();
            self.highlight_msg_id = None;
            self.invalidate();
            return;
        }
        for (i, m) in self.messages.iter().enumerate() {
            if m.deleted {
                continue;
            }
            let body_hit = m.body.to_lowercase().contains(&query);
            let file_hit = m
                .media
                .as_ref()
                .and_then(|mm| mm.file_name.as_deref())
                .is_some_and(|n| n.to_lowercase().contains(&query));
            if body_hit || file_hit {
                self.inchat_matches.push(i);
            }
        }
        if self.inchat_matches.is_empty() {
            self.inchat_match_label = "0 hasil".into();
            self.highlight_msg_id = None;
            self.invalidate();
            return;
        }
        self.inchat_match_pos = self.inchat_matches.len() - 1;
        self.inchat_match_label = format!(
            "{}/{}",
            self.inchat_match_pos + 1,
            self.inchat_matches.len()
        );
        if jump {
            let idx = self.inchat_matches[self.inchat_match_pos];
            self.jump_to_message_index(idx);
        } else {
            self.invalidate();
        }
    }

    fn step_inchat_match(&mut self, delta: isize) {
        if self.inchat_matches.is_empty() {
            return;
        }
        let n = self.inchat_matches.len() as isize;
        self.inchat_match_pos = (self.inchat_match_pos as isize + delta).rem_euclid(n) as usize;
        self.inchat_match_label = format!(
            "{}/{}",
            self.inchat_match_pos + 1,
            self.inchat_matches.len()
        );
        let idx = self.inchat_matches[self.inchat_match_pos];
        self.jump_to_message_index(idx);
    }

    fn toggle_inchat_search(&mut self) {
        if self.active_chat.is_none() || self.show_pairing_screen() {
            return;
        }
        self.inchat_search_open = !self.inchat_search_open;
        if !self.inchat_search_open {
            set_edit_text(self.inchat_edit, "");
            self.inchat_matches.clear();
            self.inchat_match_label.clear();
            self.highlight_msg_id = None;
            self.sync_child_controls();
            unsafe { SetFocus(self.composer_edit) };
        } else {
            self.sync_child_controls();
            unsafe { SetFocus(self.inchat_edit) };
        }
        self.invalidate();
    }

    fn toggle_new_chat_bar(&mut self) {
        if self.show_pairing_screen() {
            return;
        }
        if self.sidebar_hidden {
            self.sidebar_hidden = false;
        }
        self.new_chat_open = !self.new_chat_open;
        if !self.new_chat_open {
            set_edit_text(self.newchat_edit, "");
        }
        self.sync_child_controls();
        if self.new_chat_open {
            unsafe { SetFocus(self.newchat_edit) };
        }
        self.invalidate();
    }

    fn submit_new_chat(&mut self) {
        let phone = read_edit_text(self.newchat_edit);
        self.backend.send(BackendCmd::StartChatByPhone { phone });
    }

    fn toggle_always_on_top(&mut self) {
        self.always_on_top = !self.always_on_top;
        let insert_after = if self.always_on_top {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        unsafe {
            SetWindowPos(
                self.hwnd,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE,
            );
        }
        self.notice = Some((
            if self.always_on_top {
                "Always-on-Top aktif (Ctrl+T untuk matikan).".into()
            } else {
                "Always-on-Top dimatikan.".into()
            },
            false,
        ));
        self.invalidate();
    }

    fn adjust_zoom(&mut self, delta: i8) {
        let next = if delta == 0 {
            100
        } else {
            (self.appearance.font_zoom as i16 + i16::from(delta)).clamp(80, 150) as u8
        };
        if next != self.appearance.font_zoom {
            self.appearance.font_zoom = next;
            self.save_appearance_and_apply();
            self.notice = Some((format!("Ukuran teks: {next}% (Ctrl+0 untuk normal)"), false));
            self.invalidate();
        }
    }

    fn hide_to_tray(&mut self) {
        unsafe {
            ShowWindow(self.hwnd, SW_HIDE);
        }
        // Release GPU/WIC bitmaps, shrink SQLite page cache, and trim Windows working set.
        self.trim_idle_memory(true);
    }

    fn send_composer(&mut self) {
        let Some(chat_jid) = self.active_chat.clone() else {
            return;
        };
        let text = read_edit_text(self.composer_edit);

        // 1. Edit mode: submit edited message text.
        if let Some(target) = self.edit_target.take() {
            let trimmed = text.trim().to_owned();
            self.set_composer_text_silently("");
            if !trimmed.is_empty() && trimmed != target.original_body {
                self.backend.send(BackendCmd::EditMessage {
                    chat_jid,
                    msg_id: target.msg_id,
                    new_text: trimmed,
                });
            }
            self.invalidate();
            return;
        }

        // 2. Staged multi-file mode: send all files with optional caption from composer.
        if !self.pending_files.is_empty() {
            let mut caption = text.trim().to_owned();
            if !caption.is_empty() {
                self.set_composer_text_silently("");
            }
            let files: Vec<PendingFile> = self.pending_files.drain(..).collect();
            let hd_mode = self.pending_hd_mode;
            self.pending_hd_mode = false;
            self.clear_local_typing();
            for pf in files {
                let file_caption = std::mem::take(&mut caption);
                let as_document = hd_mode && pf.is_image;
                self.backend.send(BackendCmd::SendFile {
                    chat_jid: chat_jid.clone(),
                    path: pf.path,
                    caption: file_caption,
                    as_document,
                });
            }
            self.notice = None;
            self.invalidate();
            return;
        }

        // 3. Normal text message.
        if text.trim().is_empty() {
            return;
        }
        self.drafts.remove(&chat_jid);
        self.set_composer_text_silently("");
        self.clear_local_typing();
        self.mention_candidates.clear();
        self.mention_token_range = None;
        self.mention_selected = 0;
        let reply_to = self.reply_to.take();
        let mentions = std::mem::take(&mut self.pending_mentions);
        self.backend.send(BackendCmd::SendText {
            chat_jid,
            text,
            reply_to,
            mentions,
        });
        self.invalidate();
    }

    fn submit_phone_pairing(&mut self) {
        let phone = read_edit_text(self.phone_edit);
        self.backend.send(BackendCmd::PairWithPhone { phone });
    }

    fn handle_action(&mut self, action: UiAction) {
        match action {
            UiAction::SelectChat(idx) => {
                if let Some(chat) = self.chats.get(idx) {
                    self.open_chat(chat.jid.clone());
                }
            }
            UiAction::SelectFilter(filter) => {
                if self.chat_filter != filter {
                    self.chat_filter = filter;
                    self.chat_scroll = 0;
                    self.search_hits = None;
                    if filter == ChatFilter::Starred {
                        self.backend.send(BackendCmd::LoadStarredMessages);
                    } else {
                        let query = read_edit_text(self.search_edit);
                        self.backend.send(BackendCmd::LoadChats { query, filter });
                    }
                    self.invalidate();
                }
            }
            UiAction::SelectSearchHit(idx) => {
                if let Some(hit) = self
                    .search_hits
                    .as_ref()
                    .and_then(|list| list.get(idx))
                    .cloned()
                {
                    self.search_hits = None;
                    self.pending_jump_msg_id = Some(hit.id);
                    self.open_chat(hit.chat_jid);
                }
            }
            UiAction::SelectStarredHit(idx) => {
                if let Some(hit) = self
                    .starred_hits
                    .as_ref()
                    .and_then(|list| list.get(idx))
                    .cloned()
                {
                    self.pending_jump_msg_id = Some(hit.id);
                    self.open_chat(hit.chat_jid);
                }
            }
            UiAction::ClearSearchHits => {
                self.search_hits = None;
                self.suppress_search_event = true;
                set_edit_text(self.search_edit, "");
                self.suppress_search_event = false;
                self.backend.send(BackendCmd::LoadChats {
                    query: String::new(),
                    filter: self.chat_filter,
                });
                self.invalidate();
            }
            UiAction::LoadOlder => self.request_older_messages(),
            UiAction::ClickSend => self.send_composer(),
            UiAction::ClickAttach => self.pick_and_send_file(),
            UiAction::ClickTray => self.hide_to_tray(),
            UiAction::ClickLogout => {
                if dialogs::confirm_yes_no(
                    self.hwnd,
                    "Putuskan Perangkat",
                    "Putuskan tautan WhatsApp dari komputer ini? Sesi lokal akan dihapus.",
                ) {
                    self.force_offline_view = false;
                    self.want_pairing_view = true;
                    self.backend.send(BackendCmd::Logout);
                }
            }
            UiAction::ClickRelink => {
                self.force_offline_view = false;
                self.want_pairing_view = true;
                self.notice = None;
                self.link = LinkState::Connecting;
                // Always reset session.db when user explicitly requests a fresh QR code
                // (local chat archive in archive.db is preserved untouched).
                self.backend.send(BackendCmd::Relink {
                    reset_session: true,
                });
                self.sync_child_controls();
                self.invalidate();
            }
            UiAction::ClickPairPhone => self.submit_phone_pairing(),
            UiAction::ClickDismissNotice => {
                self.notice = None;
                self.invalidate();
            }
            UiAction::ClickCancelReply => {
                self.reply_to = None;
                self.invalidate();
            }
            UiAction::ClickCancelEdit => {
                self.edit_target = None;
                self.set_composer_text_silently("");
                self.invalidate();
            }
            UiAction::ClickRemovePending(idx) => {
                self.remove_pending_file(idx);
            }
            UiAction::ClickClearPending => {
                self.clear_pending_files(true);
                self.notice = None;
                self.invalidate();
            }
            UiAction::ClickShowOfflineChats => {
                self.force_offline_view = true;
                self.want_pairing_view = false;
                self.sync_child_controls();
                self.invalidate();
            }
            UiAction::ClickAttachment(idx) => {
                if let Some(msg) = self.messages.get(idx).cloned() {
                    self.activate_attachment(&msg, false);
                }
            }
            UiAction::ClickQuote(idx) => {
                if let Some(target_id) = self
                    .messages
                    .get(idx)
                    .and_then(|m| m.quote.as_ref())
                    .map(|q| q.id.clone())
                {
                    if let Some(pos) = self.messages.iter().position(|m| m.id == target_id) {
                        self.jump_to_message_index(pos);
                    } else if let Some(chat_jid) = self.active_chat.clone() {
                        self.pending_jump_msg_id = Some(target_id.clone());
                        self.notice = Some(("Mencari pesan asli di arsip lokal...".into(), false));
                        self.backend.send(BackendCmd::LoadMessagesAround {
                            chat_jid,
                            target_msg_id: target_id,
                        });
                        self.invalidate();
                    }
                }
            }
            UiAction::ClickJumpToBottom => {
                self.msg_scroll = 0;
                self.unread_below = 0;
                self.invalidate();
            }
            UiAction::ClickSettingsMenu => self.show_settings_menu(),
            UiAction::ClickToggleGallery => self.toggle_gallery(),
            UiAction::ClickCloseGallery => self.close_gallery(),
            UiAction::SelectGalleryTab(tab) => {
                if self.gallery_tab != tab {
                    self.gallery_tab = tab;
                    self.gallery_scroll = 0;
                    if let Some(chat_jid) = self.active_chat.clone() {
                        self.backend.send(BackendCmd::LoadGallery { chat_jid, tab });
                    }
                    self.invalidate();
                }
            }
            UiAction::ActivateGalleryItem(idx) => {
                if let Some(item) = self.gallery_items.get(idx).cloned() {
                    if let Some(url) = item.url {
                        self.handle_clicked_url(&url);
                    } else if let Some(path) = item.local_path
                        && path.is_file()
                    {
                        if item.kind == MessageKind::Image {
                            self.open_lightbox(path);
                        } else {
                            dialogs::open_attachment_safely(self.hwnd, &path);
                        }
                    } else if let Some(chat_jid) = self.active_chat.clone() {
                        self.backend.send(BackendCmd::DownloadMedia {
                            chat_jid,
                            msg_id: item.msg_id,
                            open_after: true,
                        });
                    }
                }
            }
            UiAction::JumpToGalleryMsg(idx) => {
                if let Some(msg_id) = self.gallery_items.get(idx).map(|i| i.msg_id.clone()) {
                    if let Some(pos) = self.messages.iter().position(|m| m.id == msg_id) {
                        self.jump_to_message_index(pos);
                    } else if let Some(chat_jid) = self.active_chat.clone() {
                        self.pending_jump_msg_id = Some(msg_id.clone());
                        self.backend.send(BackendCmd::LoadMessagesAround {
                            chat_jid,
                            target_msg_id: msg_id,
                        });
                        self.invalidate();
                    }
                }
            }
            UiAction::PickMention(idx) => self.accept_mention(idx),
            UiAction::ClickToggleSidebar => {
                self.sidebar_hidden = !self.sidebar_hidden;
                self.sync_child_controls();
                self.invalidate();
            }
            UiAction::ClickToggleInChatSearch => self.toggle_inchat_search(),
            UiAction::ClickInChatPrev => self.step_inchat_match(-1),
            UiAction::ClickInChatNext => self.step_inchat_match(1),
            UiAction::ClickCloseInChatSearch => {
                if self.inchat_search_open {
                    self.toggle_inchat_search();
                }
            }
            UiAction::ClickToggleNewChat => self.toggle_new_chat_bar(),
            UiAction::ClickSubmitNewChat => self.submit_new_chat(),
            UiAction::ClickOpenSelfChat => {
                self.backend.send(BackendCmd::OpenSelfChat);
            }
            // v0.6.0 interactions
            UiAction::ClickVoicePlay(idx) => {
                if let Some(msg) = self.messages.get(idx).cloned() {
                    if self.voice.is_playing(&msg.chat_jid, &msg.id) {
                        self.voice.stop();
                        self.invalidate();
                    } else if let Some(path) = msg
                        .media
                        .as_ref()
                        .and_then(|m| m.local_path.as_ref())
                        .filter(|p| p.is_file())
                        .cloned()
                    {
                        self.start_voice_playback(msg.chat_jid, msg.id, path);
                    } else {
                        self.notice = Some(("Mengunduh pesan suara...".into(), false));
                        self.backend.send(BackendCmd::DownloadAndPlayAudio {
                            chat_jid: msg.chat_jid,
                            msg_id: msg.id,
                        });
                        self.invalidate();
                    }
                }
            }
            UiAction::ClickVoiceSpeed => {
                let next = self.voice.cycle_speed();
                let lbl = match next {
                    15 => "1.5x",
                    20 => "2x",
                    _ => "1x",
                };
                self.notice = Some((format!("Kecepatan pesan suara: {lbl}"), false));
                self.invalidate();
            }
            UiAction::ClickPollOption(msg_idx, opt_idx) => {
                if let Some(msg) = self.messages.get(msg_idx).cloned() {
                    self.backend.send(BackendCmd::VotePoll {
                        chat_jid: msg.chat_jid,
                        msg_id: msg.id,
                        option_index: opt_idx,
                    });
                }
            }
            UiAction::ClickLocation(msg_idx) => {
                if let Some(loc) = self
                    .messages
                    .get(msg_idx)
                    .and_then(|m| m.location.as_ref())
                {
                    let url = format!("https://maps.google.com/?q={:.6},{:.6}", loc.lat, loc.lon);
                    let _ = dialogs::open_url_safely(self.hwnd, &url);
                }
            }
            UiAction::ClickContactStartChat(msg_idx) => {
                if let Some(c) = self
                    .messages
                    .get(msg_idx)
                    .and_then(|m| m.contact.as_ref())
                    && !c.phone.is_empty()
                {
                    self.backend.send(BackendCmd::StartChatByPhone {
                        phone: c.phone.clone(),
                    });
                }
            }
            UiAction::ClickToggleEmojiPicker => {
                if self.picker_open && self.picker_reaction_target.is_none() {
                    self.picker_open = false;
                } else {
                    self.picker_open = true;
                    self.picker_reaction_target = None;
                    if !self.fav_stickers_loaded {
                        self.backend.send(BackendCmd::LoadFavStickers);
                    }
                }
                self.invalidate();
            }
            UiAction::SelectPickerTab(tab) => {
                self.picker_tab = tab;
                if tab == PickerTab::Stickers && !self.fav_stickers_loaded {
                    self.backend.send(BackendCmd::LoadFavStickers);
                }
                self.invalidate();
            }
            UiAction::PickEmoji(idx) => {
                if let Some(&emoji) = PICKER_EMOJIS.get(idx) {
                    if let Some((chat_jid, msg_id, sender_jid, from_me)) =
                        self.picker_reaction_target.take()
                    {
                        self.picker_open = false;
                        self.backend.send(BackendCmd::SendReaction {
                            chat_jid,
                            msg_id,
                            sender_jid,
                            from_me,
                            emoji: emoji.to_owned(),
                        });
                    } else {
                        self.insert_text_at_composer_caret(emoji);
                    }
                    self.invalidate();
                }
            }
            UiAction::PickFavSticker(idx) => {
                if let Some(chat_jid) = self.active_chat.clone()
                    && let Some(stkr) = self.fav_stickers.get(idx).cloned()
                {
                    self.picker_open = false;
                    self.backend.send(BackendCmd::SendFavSticker {
                        chat_jid,
                        path: stkr.path,
                    });
                    self.invalidate();
                }
            }
            UiAction::ClickClosePicker => {
                self.picker_open = false;
                self.picker_reaction_target = None;
                self.invalidate();
            }
            UiAction::ClickOpenChatInfo => self.toggle_chat_info(),
            UiAction::ClickCloseChatInfo => self.close_chat_info(),
            UiAction::SetChatTimer(secs) => {
                if let Some(chat_jid) = self.active_chat.clone() {
                    self.backend
                        .send(BackendCmd::SetDisappearingTimer { chat_jid, secs });
                }
            }
            UiAction::ClickCopyInviteLink => {
                if let Some(chat_jid) = self.active_chat.clone() {
                    if let Some(url) = self
                        .chat_info
                        .as_ref()
                        .and_then(|i| i.invite_link.as_deref())
                    {
                        if dialogs::copy_to_clipboard(self.hwnd, url) {
                            self.notice =
                                Some((format!("Link undangan grup disalin: {url}"), false));
                            self.invalidate();
                        }
                    } else {
                        self.backend
                            .send(BackendCmd::RequestGroupInviteLink { chat_jid });
                    }
                }
            }
            UiAction::ClickInfoPin => {
                if let Some(chat) = self
                    .active_chat
                    .as_deref()
                    .and_then(|j| self.chats.iter().find(|c| c.jid == j))
                    .cloned()
                {
                    self.backend.send(BackendCmd::SetChatPin {
                        chat_jid: chat.jid,
                        pinned: !chat.pinned,
                    });
                }
            }
            UiAction::ClickInfoMute => {
                if let Some(chat) = self
                    .active_chat
                    .as_deref()
                    .and_then(|j| self.chats.iter().find(|c| c.jid == j))
                    .cloned()
                {
                    self.backend.send(BackendCmd::SetChatMute {
                        chat_jid: chat.jid,
                        muted: !chat.muted,
                    });
                }
            }
            UiAction::ClickInfoArchive => {
                if let Some(chat) = self
                    .active_chat
                    .as_deref()
                    .and_then(|j| self.chats.iter().find(|c| c.jid == j))
                    .cloned()
                {
                    self.backend.send(BackendCmd::SetChatArchive {
                        chat_jid: chat.jid,
                        archived: !chat.archived,
                    });
                }
            }
            UiAction::ClickInfoOpenGallery => {
                self.close_chat_info();
                self.toggle_gallery();
            }
            UiAction::ClickForwardTarget(idx) => {
                if let Some(chat) = self.chats.get(idx).cloned()
                    && let Some((from_chat_jid, msg_id, _)) = self.forward_target.take()
                {
                    self.sync_child_controls();
                    self.backend.send(BackendCmd::ForwardMessage {
                        from_chat_jid,
                        msg_id,
                        to_chat_jid: chat.jid,
                    });
                    self.invalidate();
                }
            }
            UiAction::ClickCloseForwardModal => {
                if self.forward_target.is_some() {
                    self.forward_target = None;
                    self.forward_scroll = 0;
                    self.sync_child_controls();
                    self.invalidate();
                }
            }
            UiAction::ClickLightboxZoomIn => {
                self.lightbox_zoom = (self.lightbox_zoom + 25).min(300);
                self.invalidate();
            }
            UiAction::ClickLightboxZoomOut => {
                self.lightbox_zoom = self.lightbox_zoom.saturating_sub(25).max(50);
                if self.lightbox_zoom <= 100 {
                    self.lightbox_pan = (0, 0);
                }
                self.invalidate();
            }
            UiAction::ClickLightboxZoomReset => {
                self.lightbox_zoom = 100;
                self.lightbox_pan = (0, 0);
                self.invalidate();
            }
            UiAction::ClickLightboxCopy => {
                if let Some(path) = self.lightbox_path.clone() {
                    match dialogs::copy_image_to_clipboard(self.hwnd, &path) {
                        Ok(()) => {
                            self.notice = Some(("Gambar disalin ke clipboard (CF_DIB).".into(), false));
                        }
                        Err(err) => {
                            self.notice = Some((err, true));
                        }
                    }
                    self.invalidate();
                }
            }
            UiAction::ClickLightboxSave => {
                if let Some(path) = self.lightbox_path.clone() {
                    match dialogs::save_file_as(self.hwnd, &path) {
                        Ok(Some(dst)) => {
                            self.notice = Some((
                                format!("Gambar disimpan ke {}", dst.display()),
                                false,
                            ));
                        }
                        Ok(None) => {}
                        Err(err) => {
                            self.notice = Some((err, true));
                        }
                    }
                    self.invalidate();
                }
            }
            UiAction::ClickLightboxOpenExternal => {
                if let Some(path) = self.lightbox_path.clone() {
                    dialogs::open_attachment_safely(self.hwnd, &path);
                }
            }
            UiAction::ClickCloseLightbox => self.close_lightbox(),
            // v0.7.0 screenshot censor actions
            UiAction::ClickCensorPending(idx) => self.open_censor_for_pending(idx),
            UiAction::SetCensorKind(kind) => {
                self.censor_kind = kind;
                self.invalidate();
            }
            UiAction::ClickCensorUndo => {
                if self.censor_rects.pop().is_some() {
                    self.invalidate();
                }
            }
            UiAction::ClickCensorClear => {
                if !self.censor_rects.is_empty() {
                    self.censor_rects.clear();
                    self.invalidate();
                }
            }
            UiAction::ClickCensorApply => self.apply_censor(),
            UiAction::ClickCensorCancel => self.close_censor(),
            // v1.0.0 actions
            UiAction::RequestOlderFromPhone => {
                if !self.loading_older_from_phone
                    && let Some(chat_jid) = self.active_chat.clone()
                {
                    self.loading_older_from_phone = true;
                    self.backend
                        .send(BackendCmd::RequestOlderHistory { chat_jid });
                    self.invalidate();
                }
            }
            UiAction::ClickCopyPairCode => {
                if let LinkState::PairingCode(code) = &self.link {
                    let formatted = if code.len() == 8 {
                        format!("{}-{}", &code[..4], &code[4..])
                    } else {
                        code.clone()
                    };
                    dialogs::copy_to_clipboard(self.hwnd, &formatted);
                    self.notice = Some((format!("Kode 8 digit ({formatted}) disalin."), false));
                    self.invalidate();
                }
            }
            UiAction::ClickBackToQr => {
                self.backend.send(BackendCmd::CancelPairCode);
                self.invalidate();
            }
            UiAction::ClickTogglePendingHd => {
                self.pending_hd_mode = !self.pending_hd_mode;
                self.notice = Some((
                    if self.pending_hd_mode {
                        "Mode HD (Asli) aktif: foto dikirim tanpa kompresi sebagai dokumen.".into()
                    } else {
                        "Mode Foto Standar aktif.".into()
                    },
                    false,
                ));
                self.invalidate();
            }
            UiAction::ClickCloseStorage => self.close_storage_panel(),
            UiAction::ClickClearCache(scope) => {
                self.storage_loading = true;
                self.backend.send(BackendCmd::ClearCache(scope));
                self.invalidate();
            }
            UiAction::ClickRefreshStorage => {
                self.storage_loading = true;
                self.backend.send(BackendCmd::InspectStorage);
                self.invalidate();
            }
            UiAction::ClickOpenDataFolder => {
                dialogs::open_folder_in_explorer(&self.data_dir);
            }
            UiAction::ClickInfoMarkUnread => {
                if let Some(chat_jid) = self.active_chat.clone() {
                    self.mark_chat_unread_action(chat_jid, true);
                }
            }
        }
    }

    fn request_older_messages(&mut self) {
        if self.loading_older || !self.has_more_messages {
            return;
        }
        let (Some(chat_jid), Some(oldest)) = (self.active_chat.clone(), self.messages.first())
        else {
            return;
        };
        self.loading_older = true;
        self.backend.send(BackendCmd::LoadMessages {
            chat_jid,
            before_ts: Some(oldest.ts),
            limit: PAGE_SIZE,
        });
    }

    fn pick_and_send_file(&mut self) {
        if self.active_chat.is_none() {
            return;
        }
        let paths = dialogs::pick_files_to_send(self.hwnd);
        if !paths.is_empty() {
            self.stage_files(paths, false);
        }
    }

    fn handle_dropped_files(&mut self, hdrop: HDROP, from_composer: bool) {
        let (pt, raw_paths) = dialogs::extract_dropped_files(hdrop);
        if self.show_pairing_screen() {
            self.notice = Some((
                "Tautkan WhatsApp terlebih dahulu sebelum mengirim file.".into(),
                true,
            ));
            self.invalidate();
            return;
        }

        // If dropped directly over a chat row in the left sidebar, switch to that chat first.
        if !from_composer
            && self.search_hits.is_none()
            && pt_in_rect(pt.x, pt.y, self.layout.chat_list_rect)
        {
            let row_h = scale(58, self.dpi);
            let idx =
                ((pt.y - self.layout.chat_list_rect.top + self.chat_scroll) / row_h) as usize;
            if let Some(chat) = self.chats.get(idx) {
                let target = chat.jid.clone();
                if self.active_chat.as_deref() != Some(target.as_str()) {
                    self.open_chat(target);
                }
            }
        }

        if self.active_chat.is_none() {
            self.notice = Some((
                "Pilih chat terlebih dahulu sebelum menyeret file.".into(),
                true,
            ));
            self.invalidate();
            return;
        }

        self.stage_files(raw_paths, false);
    }

    fn activate_attachment(&mut self, msg: &ChatMessage, force_open: bool) {
        if msg.view_once {
            self.notice = Some((
                "Media sekali lihat hanya dapat dibuka di HP WhatsApp demi privasi.".into(),
                false,
            ));
            self.invalidate();
            return;
        }
        if let Some(media) = &msg.media {
            if let Some(path) = &media.local_path
                && path.is_file()
            {
                if msg.kind == MessageKind::Image && !force_open {
                    self.open_lightbox(path.clone());
                } else {
                    dialogs::open_attachment_safely(self.hwnd, path);
                }
                return;
            }
            self.backend.send(BackendCmd::DownloadMedia {
                chat_jid: msg.chat_jid.clone(),
                msg_id: msg.id.clone(),
                open_after: force_open
                    || !matches!(msg.kind, MessageKind::Image | MessageKind::Sticker),
            });
        }
    }

    fn show_message_context_menu(&mut self, msg_idx: usize) {
        let Some(msg) = self.messages.get(msg_idx).cloned() else {
            return;
        };
        // SAFETY: popup menu created and destroyed within this function.
        let choice = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            if !msg.deleted {
                append_menu_item(menu, MENU_REPLY, "Balas pesan");
                append_menu_item(menu, MENU_FORWARD, "Teruskan pesan...");
                append_menu_item(
                    menu,
                    MENU_STAR,
                    if msg.starred {
                        "Hapus bintang ☆"
                    } else {
                        "Bintangi pesan ⭐"
                    },
                );
                append_menu_item(menu, MENU_COPY, "Salin teks");
                if msg.media.is_some() && !msg.view_once {
                    let lbl = if msg
                        .media
                        .as_ref()
                        .and_then(|m| m.local_path.as_ref())
                        .is_some()
                    {
                        if msg.kind == MessageKind::Image {
                            "Buka di Aplikasi Foto"
                        } else {
                            "Buka lampiran"
                        }
                    } else {
                        "Unduh lampiran"
                    };
                    append_menu_item(menu, MENU_MEDIA, lbl);
                }
                if msg.kind == MessageKind::Sticker
                    && msg
                        .media
                        .as_ref()
                        .and_then(|m| m.local_path.as_deref())
                        .is_some_and(|p| p.is_file())
                {
                    append_menu_item(menu, MENU_SAVE_STICKER, "Simpan ke Stiker Favorit ★");
                }
                if msg.from_me && msg.kind == MessageKind::Text {
                    append_menu_item(menu, MENU_EDIT, "Edit pesan");
                }
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                append_menu_item(menu, MENU_REACT_THUMBS, "Reaksi 👍");
                append_menu_item(menu, MENU_REACT_HEART, "Reaksi ❤️");
                append_menu_item(menu, MENU_REACT_LAUGH, "Reaksi 😂");
                append_menu_item(menu, MENU_REACT_PRAY, "Reaksi 🙏");
                append_menu_item(menu, MENU_REACT_OTHER, "Reaksi lainnya... ☺");
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            }
            append_menu_item(menu, MENU_DELETE_ME, "Hapus untuk saya");
            if msg.from_me && !msg.deleted {
                append_menu_item(menu, MENU_DELETE_ALL, "Hapus untuk semua");
            }

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            cmd as u32
        };

        match choice {
            MENU_REPLY => {
                self.edit_target = None;
                let preview = if !msg.body.is_empty() {
                    msg.body.chars().take(60).collect()
                } else {
                    format!("[{}]", msg.kind.label())
                };
                self.reply_to = Some(Quote {
                    id: msg.id,
                    sender: msg.sender_name,
                    preview,
                });
                unsafe {
                    SetFocus(self.composer_edit);
                }
                self.invalidate();
            }
            MENU_COPY => {
                let txt = if !msg.body.is_empty() {
                    msg.body
                } else {
                    msg.media
                        .and_then(|m| m.file_name)
                        .unwrap_or_else(|| msg.kind.label().to_owned())
                };
                if dialogs::copy_to_clipboard(self.hwnd, &txt) {
                    self.notice = Some(("Teks disalin ke clipboard.".into(), false));
                    self.invalidate();
                }
            }
            MENU_MEDIA => self.activate_attachment(&msg, true),
            MENU_EDIT => {
                self.reply_to = None;
                self.clear_pending_files(true);
                self.set_composer_text_silently(&msg.body);
                self.edit_target = Some(EditTarget {
                    msg_id: msg.id,
                    original_body: msg.body,
                });
                unsafe {
                    SetFocus(self.composer_edit);
                }
                self.invalidate();
            }
            MENU_DELETE_ME => {
                if dialogs::confirm_yes_no(
                    self.hwnd,
                    "Hapus untuk saya",
                    "Hapus pesan ini dari riwayat chat Anda (sinkron dengan perangkat tertaut)?",
                ) {
                    self.backend.send(BackendCmd::DeleteMessageForMe {
                        chat_jid: msg.chat_jid,
                        msg_id: msg.id,
                        sender_jid: msg.sender_jid,
                        from_me: msg.from_me,
                        ts: msg.ts,
                    });
                }
            }
            MENU_DELETE_ALL => {
                if dialogs::confirm_yes_no(
                    self.hwnd,
                    "Hapus untuk semua",
                    "Tarik kembali pesan ini untuk semua peserta di percakapan?",
                ) {
                    self.backend.send(BackendCmd::DeleteMessageForEveryone {
                        chat_jid: msg.chat_jid,
                        msg_id: msg.id,
                    });
                }
            }
            MENU_STAR => {
                self.backend.send(BackendCmd::ToggleStar {
                    chat_jid: msg.chat_jid,
                    msg_id: msg.id,
                    sender_jid: msg.sender_jid,
                    from_me: msg.from_me,
                    starred: !msg.starred,
                });
            }
            MENU_FORWARD => {
                let preview = if !msg.body.is_empty() {
                    msg.body.chars().take(72).collect()
                } else {
                    format!("[{}]", msg.kind.label())
                };
                self.forward_target = Some((msg.chat_jid, msg.id, preview));
                self.forward_scroll = 0;
                self.picker_open = false;
                self.sync_child_controls();
                unsafe { SetFocus(self.hwnd) };
                self.invalidate();
            }
            MENU_SAVE_STICKER => {
                if let Some(path) = msg
                    .media
                    .as_ref()
                    .and_then(|m| m.local_path.clone())
                {
                    self.backend.send(BackendCmd::SaveFavSticker { path });
                }
            }
            MENU_REACT_OTHER => {
                self.picker_open = true;
                self.picker_tab = PickerTab::Emoji;
                self.picker_reaction_target =
                    Some((msg.chat_jid, msg.id, msg.sender_jid, msg.from_me));
                self.invalidate();
            }
            MENU_REACT_THUMBS | MENU_REACT_HEART | MENU_REACT_LAUGH | MENU_REACT_PRAY => {
                let emoji = match choice {
                    MENU_REACT_THUMBS => "👍",
                    MENU_REACT_HEART => "❤️",
                    MENU_REACT_LAUGH => "😂",
                    _ => "🙏",
                };
                self.backend.send(BackendCmd::SendReaction {
                    chat_jid: msg.chat_jid,
                    msg_id: msg.id,
                    sender_jid: msg.sender_jid,
                    from_me: msg.from_me,
                    emoji: emoji.to_owned(),
                });
            }
            _ => {}
        }
    }

    fn show_fav_sticker_context_menu(&mut self, idx: usize) {
        let Some(stkr) = self.fav_stickers.get(idx).cloned() else {
            return;
        };
        let choice = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            append_menu_item(menu, MENU_REMOVE_FAV_STICKER, "Hapus dari Stiker Favorit");
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            cmd as u32
        };
        if choice == MENU_REMOVE_FAV_STICKER {
            self.backend.send(BackendCmd::RemoveFavSticker { id: stkr.id });
        }
    }

    fn show_chat_context_menu(&mut self, chat_idx: usize) {
        let Some(chat) = self.chats.get(chat_idx).cloned() else {
            return;
        };
        let choice = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            append_menu_item(
                menu,
                CHAT_MENU_PIN,
                if chat.pinned {
                    "Lepas sematan (Unpin)"
                } else {
                    "Sematkan di atas (Pin)"
                },
            );
            append_menu_item(
                menu,
                CHAT_MENU_MUTE,
                if chat.muted {
                    "Bunyikan notifikasi"
                } else {
                    "Bisukan notifikasi (Mute)"
                },
            );
            append_menu_item(
                menu,
                CHAT_MENU_ARCHIVE,
                if chat.archived {
                    "Keluarkan dari arsip"
                } else {
                    "Arsipkan chat"
                },
            );
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            append_menu_item(
                menu,
                CHAT_MENU_UNREAD,
                if chat.unread > 0 {
                    "Tandai sudah dibaca"
                } else {
                    "Tandai belum dibaca"
                },
            );
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            cmd as u32
        };
        match choice {
            CHAT_MENU_PIN => self.backend.send(BackendCmd::SetChatPin {
                chat_jid: chat.jid,
                pinned: !chat.pinned,
            }),
            CHAT_MENU_MUTE => self.backend.send(BackendCmd::SetChatMute {
                chat_jid: chat.jid,
                muted: !chat.muted,
            }),
            CHAT_MENU_ARCHIVE => self.backend.send(BackendCmd::SetChatArchive {
                chat_jid: chat.jid,
                archived: !chat.archived,
            }),
            CHAT_MENU_UNREAD => self.mark_chat_unread_action(chat.jid, chat.unread == 0),
            _ => {}
        }
    }

    fn show_settings_menu(&mut self) {
        let is_connected = matches!(self.link, LinkState::Connected { .. });
        let choice = unsafe {
            let root = CreatePopupMenu();
            if root.is_null() {
                return;
            }
            append_checked_item(
                root,
                SETTINGS_TOPMOST,
                "Always-on-Top (Ctrl+T)",
                self.always_on_top,
            );
            append_menu_item(root, SETTINGS_TRAY, "Sembunyikan ke Tray (Ctrl+M)");
            append_checked_item(
                root,
                SETTINGS_CLOSE_TO_TRAY,
                "Tetap jalan di latar belakang saat ditutup (×)",
                self.appearance.close_to_tray,
            );
            append_checked_item(
                root,
                SETTINGS_AUTOSTART,
                "Jalankan di latar belakang saat Windows menyala",
                dialogs::is_autostart_enabled(),
            );
            append_checked_item(
                root,
                SETTINGS_REGISTER_PROTO,
                "Tangani tautan whatsapp:// di WhatsLite",
                dialogs::is_whatsapp_protocol_registered(),
            );
            AppendMenuW(root, MF_SEPARATOR, 0, std::ptr::null());
            append_menu_item(root, SETTINGS_STORAGE, "Penyimpanan & Bersihkan Cache...");
            AppendMenuW(root, MF_SEPARATOR, 0, std::ptr::null());

            // Tema & Warna submenu
            let theme_sub = CreatePopupMenu();
            if !theme_sub.is_null() {
                append_checked_item(
                    theme_sub,
                    THEME_AUTO,
                    "Tema: Ikuti Windows (Auto)",
                    self.appearance.theme_mode == ThemeMode::Auto,
                );
                append_checked_item(
                    theme_sub,
                    THEME_DARK,
                    "Tema: Gelap (Dark)",
                    self.appearance.theme_mode == ThemeMode::Dark,
                );
                append_checked_item(
                    theme_sub,
                    THEME_LIGHT,
                    "Tema: Terang (Light)",
                    self.appearance.theme_mode == ThemeMode::Light,
                );
                append_checked_item(
                    theme_sub,
                    THEME_OLED,
                    "Tema: Hitam Pekat (OLED)",
                    self.appearance.theme_mode == ThemeMode::Oled,
                );
                AppendMenuW(theme_sub, MF_SEPARATOR, 0, std::ptr::null());
                for (i, (name, rgb_opt)) in ACCENT_PRESETS.iter().enumerate() {
                    append_checked_item(
                        theme_sub,
                        THEME_ACCENT_BASE + i as u32,
                        name,
                        self.appearance.accent_rgb == *rgb_opt,
                    );
                }
                AppendMenuW(theme_sub, MF_SEPARATOR, 0, std::ptr::null());
                let is_custom = self.appearance.accent_rgb.is_some()
                    && !ACCENT_PRESETS
                        .iter()
                        .any(|(_, c)| *c == self.appearance.accent_rgb);
                append_checked_item(
                    theme_sub,
                    THEME_ACCENT_CUSTOM,
                    "Pilih Warna Bebas...",
                    is_custom,
                );
                AppendMenuW(theme_sub, MF_SEPARATOR, 0, std::ptr::null());
                append_menu_item(theme_sub, THEME_RESET_ALL, "Reset Tampilan ke Default");
                let lbl = to_wide("Tema & Warna");
                AppendMenuW(root, MF_POPUP, theme_sub as usize, lbl.as_ptr());
            }

            // Wallpaper submenu
            let wp_sub = CreatePopupMenu();
            if !wp_sub.is_null() {
                append_checked_item(
                    wp_sub,
                    THEME_WP_SOLID,
                    "Polos (0 KB RAM)",
                    self.appearance.wallpaper_kind == WallpaperKind::Solid,
                );
                append_checked_item(
                    wp_sub,
                    THEME_WP_PATTERN,
                    "Pola Halus Geometris (0 KB RAM)",
                    self.appearance.wallpaper_kind == WallpaperKind::Pattern,
                );
                append_checked_item(
                    wp_sub,
                    THEME_WP_IMAGE,
                    "Pilih Foto Wallpaper...",
                    self.appearance.wallpaper_kind == WallpaperKind::Image,
                );
                AppendMenuW(wp_sub, MF_SEPARATOR, 0, std::ptr::null());
                for (id, pct) in [
                    (THEME_DIM_20, 20u8),
                    (THEME_DIM_40, 40u8),
                    (THEME_DIM_60, 60u8),
                    (THEME_DIM_80, 80u8),
                ] {
                    append_checked_item(
                        wp_sub,
                        id,
                        &format!("Lapisan Redup {pct}%"),
                        self.appearance.wallpaper_dim == pct,
                    );
                }
                if self.appearance.wallpaper_kind == WallpaperKind::Image {
                    AppendMenuW(wp_sub, MF_SEPARATOR, 0, std::ptr::null());
                    append_menu_item(wp_sub, THEME_WP_CLEAR, "Hapus Foto Wallpaper");
                }
                let lbl = to_wide("Wallpaper Area Chat");
                AppendMenuW(root, MF_POPUP, wp_sub as usize, lbl.as_ptr());
            }

            // Font zoom submenu
            let zoom_sub = CreatePopupMenu();
            if !zoom_sub.is_null() {
                append_menu_item(zoom_sub, THEME_ZOOM_IN, "Perbesar Teks (Ctrl++)");
                append_menu_item(zoom_sub, THEME_ZOOM_OUT, "Perkecil Teks (Ctrl+-)");
                append_menu_item(
                    zoom_sub,
                    THEME_ZOOM_RESET,
                    &format!("Normal 100% — saat ini {}% (Ctrl+0)", self.appearance.font_zoom),
                );
                let lbl = to_wide("Ukuran Huruf");
                AppendMenuW(root, MF_POPUP, zoom_sub as usize, lbl.as_ptr());
            }

            // Smart Notification Sound & Privacy submenu
            let notif_sub = CreatePopupMenu();
            if !notif_sub.is_null() {
                append_checked_item(
                    notif_sub,
                    NOTIF_SOUND_CHIME,
                    "Nada Lembut WhatsLite (0 KB Aset)",
                    self.appearance.notif_sound == NotifSoundKind::SoftChime,
                );
                append_checked_item(
                    notif_sub,
                    NOTIF_SOUND_SYSTEM,
                    "Suara Bawaan Windows",
                    self.appearance.notif_sound == NotifSoundKind::System,
                );
                let wav_lbl = self
                    .appearance
                    .notif_wav_path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    .map(|n| format!("File .wav Custom ({n})..."))
                    .unwrap_or_else(|| "Pilih File .wav Custom...".to_owned());
                append_checked_item(
                    notif_sub,
                    NOTIF_SOUND_CUSTOM,
                    &wav_lbl,
                    self.appearance.notif_sound == NotifSoundKind::CustomWav,
                );
                append_checked_item(
                    notif_sub,
                    NOTIF_SOUND_OFF,
                    "Mati (Senyap)",
                    self.appearance.notif_sound == NotifSoundKind::Off,
                );
                AppendMenuW(notif_sub, MF_SEPARATOR, 0, std::ptr::null());
                append_menu_item(notif_sub, NOTIF_SOUND_TEST, "▶ Tes Suara Notifikasi");
                AppendMenuW(notif_sub, MF_SEPARATOR, 0, std::ptr::null());
                append_checked_item(
                    notif_sub,
                    NOTIF_HIDE_PREVIEW,
                    "Sembunyikan Isi Pesan di Notifikasi (Privasi)",
                    self.appearance.hide_notif_preview,
                );
                let lbl = to_wide("Suara Notifikasi");
                AppendMenuW(root, MF_POPUP, notif_sub as usize, lbl.as_ptr());
            }

            AppendMenuW(root, MF_SEPARATOR, 0, std::ptr::null());
            if is_connected {
                append_menu_item(root, SETTINGS_LOGOUT, "Putuskan Tautan WhatsApp");
            } else {
                append_menu_item(root, SETTINGS_RELINK, "Tautkan QR / Kode 8 Digit");
            }
            append_menu_item(root, SETTINGS_QUIT, "Keluar dari WhatsLite");

            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let cmd = TrackPopupMenu(
                root,
                TPM_LEFTALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(root);
            cmd as u32
        };

        match choice {
            SETTINGS_TOPMOST => self.toggle_always_on_top(),
            SETTINGS_TRAY => self.hide_to_tray(),
            SETTINGS_CLOSE_TO_TRAY => {
                self.appearance.close_to_tray = !self.appearance.close_to_tray;
                self.save_appearance_and_apply();
                self.notice = Some((
                    if self.appearance.close_to_tray {
                        "Mode Latar Belakang aktif: tombol × akan menyembunyikan WhatsLite ke Tray."
                            .into()
                    } else {
                        "Tombol × sekarang langsung menutup WhatsLite sepenuhnya.".into()
                    },
                    false,
                ));
                self.invalidate();
            }
            SETTINGS_AUTOSTART => {
                let next = !dialogs::is_autostart_enabled();
                match dialogs::set_autostart_background(next) {
                    Ok(()) => {
                        self.notice = Some((
                            if next {
                                "WhatsLite akan otomatis berjalan di latar belakang (Tray) saat Windows menyala."
                                    .into()
                            } else {
                                "Autostart saat Windows menyala dimatikan.".into()
                            },
                            false,
                        ));
                    }
                    Err(err) => self.notice = Some((err, true)),
                }
                self.invalidate();
            }
            SETTINGS_REGISTER_PROTO => {
                let next = !dialogs::is_whatsapp_protocol_registered();
                match dialogs::set_whatsapp_protocol_registered(next) {
                    Ok(()) => {
                        self.notice = Some((
                            if next {
                                "Tautan whatsapp:// sekarang otomatis membuka WhatsLite.".into()
                            } else {
                                "Penangan tautan whatsapp:// dihapus dari Windows.".into()
                            },
                            false,
                        ));
                    }
                    Err(err) => self.notice = Some((err, true)),
                }
                self.invalidate();
            }
            SETTINGS_STORAGE => self.open_storage_panel(),
            SETTINGS_QUIT => {
                self.force_quit = true;
                unsafe { DestroyWindow(self.hwnd) };
            }
            SETTINGS_LOGOUT => self.handle_action(UiAction::ClickLogout),
            SETTINGS_RELINK => self.handle_action(UiAction::ClickRelink),
            THEME_AUTO => {
                self.appearance.theme_mode = ThemeMode::Auto;
                self.save_appearance_and_apply();
            }
            THEME_DARK => {
                self.appearance.theme_mode = ThemeMode::Dark;
                self.save_appearance_and_apply();
            }
            THEME_LIGHT => {
                self.appearance.theme_mode = ThemeMode::Light;
                self.save_appearance_and_apply();
            }
            THEME_OLED => {
                self.appearance.theme_mode = ThemeMode::Oled;
                self.save_appearance_and_apply();
            }
            c if (THEME_ACCENT_BASE..THEME_ACCENT_BASE + ACCENT_PRESETS.len() as u32).contains(&c) => {
                let idx = (c - THEME_ACCENT_BASE) as usize;
                self.appearance.accent_rgb = ACCENT_PRESETS[idx].1;
                self.save_appearance_and_apply();
            }
            THEME_ACCENT_CUSTOM => {
                let init = self.appearance.accent_rgb.unwrap_or(0x00A884);
                if let Some(chosen) = dialogs::pick_custom_color(self.hwnd, init) {
                    self.appearance.accent_rgb = Some(chosen);
                    self.save_appearance_and_apply();
                }
            }
            THEME_WP_SOLID | THEME_WP_CLEAR => {
                self.appearance.wallpaper_kind = WallpaperKind::Solid;
                if choice == THEME_WP_CLEAR {
                    self.appearance.wallpaper_path = None;
                }
                self.d2d.clear_wallpaper_cache();
                self.save_appearance_and_apply();
            }
            THEME_WP_PATTERN => {
                self.appearance.wallpaper_kind = WallpaperKind::Pattern;
                self.d2d.clear_wallpaper_cache();
                self.save_appearance_and_apply();
            }
            THEME_WP_IMAGE => {
                if let Some(src) = dialogs::pick_wallpaper_image(self.hwnd) {
                    let dst = self.data_dir.join("wallpaper.png");
                    match wic::prepare_wallpaper_cache(&src, &dst) {
                        Ok(()) => {
                            self.appearance.wallpaper_kind = WallpaperKind::Image;
                            self.appearance.wallpaper_path = Some(dst);
                            self.d2d.clear_wallpaper_cache();
                            self.save_appearance_and_apply();
                            self.notice = Some((
                                "Wallpaper berhasil dipasang (dioptimalkan otomatis via WIC)."
                                    .into(),
                                false,
                            ));
                            self.invalidate();
                        }
                        Err(err) => {
                            self.notice = Some((err, true));
                            self.invalidate();
                        }
                    }
                }
            }
            THEME_DIM_20 | THEME_DIM_40 | THEME_DIM_60 | THEME_DIM_80 => {
                self.appearance.wallpaper_dim = match choice {
                    THEME_DIM_20 => 20,
                    THEME_DIM_40 => 40,
                    THEME_DIM_60 => 60,
                    _ => 80,
                };
                self.save_appearance_and_apply();
            }
            THEME_ZOOM_IN => self.adjust_zoom(10),
            THEME_ZOOM_OUT => self.adjust_zoom(-10),
            THEME_ZOOM_RESET => self.adjust_zoom(0),
            NOTIF_SOUND_CHIME => {
                self.appearance.notif_sound = NotifSoundKind::SoftChime;
                self.save_appearance_and_apply();
                crate::audio::play_notification_sound(NotifSoundKind::SoftChime, None);
            }
            NOTIF_SOUND_SYSTEM => {
                self.appearance.notif_sound = NotifSoundKind::System;
                self.save_appearance_and_apply();
                crate::audio::play_notification_sound(NotifSoundKind::System, None);
            }
            NOTIF_SOUND_CUSTOM => {
                if let Some(wav) = dialogs::pick_notification_wav(self.hwnd) {
                    self.appearance.notif_sound = NotifSoundKind::CustomWav;
                    self.appearance.notif_wav_path = Some(wav.clone());
                    self.save_appearance_and_apply();
                    crate::audio::play_notification_sound(
                        NotifSoundKind::CustomWav,
                        Some(wav.as_path()),
                    );
                    self.notice = Some(("Suara notifikasi custom (.wav) diterapkan.".into(), false));
                    self.invalidate();
                }
            }
            NOTIF_SOUND_OFF => {
                self.appearance.notif_sound = NotifSoundKind::Off;
                self.save_appearance_and_apply();
                self.notice = Some(("Suara notifikasi dimatikan (senyap).".into(), false));
                self.invalidate();
            }
            NOTIF_SOUND_TEST => {
                if self.appearance.notif_sound == NotifSoundKind::Off {
                    self.notice = Some((
                        "Suara notifikasi sedang mati — pilih Nada Lembut / Windows / .wav dulu."
                            .into(),
                        false,
                    ));
                    self.invalidate();
                } else {
                    crate::audio::play_notification_sound(
                        self.appearance.notif_sound,
                        self.appearance.notif_wav_path.as_deref(),
                    );
                }
            }
            NOTIF_HIDE_PREVIEW => {
                self.appearance.hide_notif_preview = !self.appearance.hide_notif_preview;
                self.save_appearance_and_apply();
                self.notice = Some((
                    if self.appearance.hide_notif_preview {
                        "Mode Privasi Notifikasi aktif: isi pesan disembunyikan di balon Windows."
                            .into()
                    } else {
                        "Pratinjau isi pesan di notifikasi Windows diaktifkan kembali.".into()
                    },
                    false,
                ));
                self.invalidate();
            }
            THEME_RESET_ALL => {
                self.appearance = AppearanceConfig::default();
                self.d2d.clear_wallpaper_cache();
                self.save_appearance_and_apply();
                self.notice = Some(("Tampilan dikembalikan ke default WhatsLite.".into(), false));
                self.invalidate();
            }
            _ => {}
        }
    }

    fn show_tray_menu(&mut self) {
        let visible = unsafe { IsWindowVisible(self.hwnd) != 0 };
        let choice = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            append_menu_item(menu, TRAY_OPEN, "Buka WhatsLite");
            if visible {
                append_menu_item(menu, TRAY_HIDE, "Sembunyikan ke Latar Belakang");
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            append_menu_item(menu, TRAY_QUIT, "Keluar Sepenuhnya");
            let mut pt = POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            SetForegroundWindow(self.hwnd);
            let cmd = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD,
                pt.x,
                pt.y,
                0,
                self.hwnd,
                std::ptr::null(),
            );
            DestroyMenu(menu);
            cmd as u32
        };
        match choice {
            TRAY_OPEN => self.restore_from_tray(),
            TRAY_HIDE => self.hide_to_tray(),
            TRAY_QUIT => {
                self.force_quit = true;
                unsafe {
                    DestroyWindow(self.hwnd);
                }
            }
            _ => {}
        }
    }

    fn restore_from_tray(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_SHOW);
            ShowWindow(self.hwnd, SW_RESTORE);
            SetForegroundWindow(self.hwnd);
        }
    }

    fn switch_chat_delta(&mut self, delta: isize) {
        if self.chats.is_empty() {
            return;
        }
        let current = self
            .active_chat
            .as_deref()
            .and_then(|jid| self.chats.iter().position(|c| c.jid == jid))
            .unwrap_or(0);
        let next = (current as isize + delta).clamp(0, self.chats.len() as isize - 1) as usize;
        if let Some(chat) = self.chats.get(next) {
            self.open_chat(chat.jid.clone());
        }
    }
}

struct CreateParams {
    data_dir: PathBuf,
    demo: bool,
    open_target: Option<String>,
}

/// Starts the native Win32 event loop and runs until the user exits.
pub fn run(
    data_dir: PathBuf,
    demo: bool,
    start_in_background: bool,
    open_target: Option<String>,
) -> anyhow::Result<()> {
    let _com_guard = wic::ComGuard::init_sta();
    // SAFETY: per-monitor DPI v2 ensures crisp rendering on 125%-200% displays.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let hinstance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class_name = to_wide("WhatsLiteMainWindow");
    let class_icon_big = tray::load_app_icon(32);
    let class_icon_small = tray::load_app_icon(16);

    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: 0x0008, // CS_DBLCLKS
        lpfnWndProc: Some(wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: class_icon_big,
        hCursor: unsafe { LoadCursorW(std::ptr::null_mut(), IDC_ARROW) },
        hbrBackground: std::ptr::null_mut(),
        lpszMenuName: std::ptr::null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: class_icon_small,
    };
    unsafe {
        RegisterClassExW(&wc);
    }

    let title = to_wide(if demo {
        "WhatsLite — Mode Demo Offline"
    } else {
        "WhatsLite — WhatsApp Ringan"
    });
    let mut params = CreateParams {
        data_dir,
        demo,
        open_target,
    };

    // WS_EX_APPWINDOW ensures WhatsLite and its 32x32 icon always appear on the Windows Taskbar.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW,
            class_name.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            980,
            660,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            (&mut params as *mut CreateParams).cast(),
        )
    };
    if hwnd.is_null() {
        anyhow::bail!("Gagal membuat jendela Win32 WhatsLite");
    }

    let palette = Palette::for_system();
    theme::apply_titlebar_theme(hwnd, &palette);
    if start_in_background {
        // Stay hidden in System Tray on startup and trim memory once initial connect settles.
        unsafe {
            SetTimer(hwnd, ID_TIMER_TRIM, 4000, None);
        }
    } else {
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
        }
    }

    // Event-driven message pump: blocks in kernel at 0% idle CPU.
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    unsafe {
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    Ok(())
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = lparam as *const windows_sys::Win32::UI::WindowsAndMessaging::CREATESTRUCTW;
        let params = unsafe { &*((*cs).lpCreateParams as *const CreateParams) };
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        let appearance = AppearanceConfig::default();
        let palette = Palette::from_appearance(&appearance);
        let gdi = GdiResources::new(dpi, &palette, appearance.font_zoom);
        let Ok(d2d) = D2dRenderer::new(dpi, appearance.font_zoom) else {
            return -1;
        };
        theme::apply_titlebar_theme(hwnd, &palette);

        let tray = TrayIcon::install(hwnd);
        if !tray.icon_small().is_null() {
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    ICON_SMALL as WPARAM,
                    tray.icon_small() as LPARAM,
                );
            }
        }
        if !tray.icon_big().is_null() {
            unsafe {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    ICON_BIG as WPARAM,
                    tray.icon_big() as LPARAM,
                );
            }
        }

        let search_edit = unsafe {
            create_edit(
                hwnd,
                ID_SEARCH_EDIT,
                WS_CHILD | ES_AUTOHSCROLL as u32,
                gdi.font_regular,
                dpi,
                "Cari chat / pesan (Ctrl+K)",
                false,
                search_edit_proc,
            )
        };
        // No WS_VSCROLL: avoids bright white classic Win32 scrollbar in Dark Mode; ES_AUTOVSCROLL still scrolls cleanly.
        let composer_edit = unsafe {
            create_edit(
                hwnd,
                ID_COMPOSER_EDIT,
                WS_CHILD | ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32,
                gdi.font_regular,
                dpi,
                "Ketik pesan... (Enter kirim, Shift+Enter baris baru)",
                true,
                composer_edit_proc,
            )
        };
        let phone_edit = unsafe {
            create_edit(
                hwnd,
                ID_PHONE_EDIT,
                WS_CHILD | ES_AUTOHSCROLL as u32,
                gdi.font_regular,
                dpi,
                "6281234567890",
                false,
                phone_edit_proc,
            )
        };
        let inchat_edit = unsafe {
            create_edit(
                hwnd,
                ID_INCHAT_EDIT,
                WS_CHILD | ES_AUTOHSCROLL as u32,
                gdi.font_regular,
                dpi,
                "Cari dalam chat ini... (Enter/Shift+Enter, Esc tutup)",
                false,
                inchat_edit_proc,
            )
        };
        let newchat_edit = unsafe {
            create_edit(
                hwnd,
                ID_NEWCHAT_EDIT,
                WS_CHILD | ES_AUTOHSCROLL as u32,
                gdi.font_regular,
                dpi,
                "Nomor HP (0812... / 62812...)",
                false,
                newchat_edit_proc,
            )
        };

        // Accept native Win32 drag-and-drop on both the main window and the message composer.
        unsafe {
            DragAcceptFiles(hwnd, 1);
            if !composer_edit.is_null() {
                DragAcceptFiles(composer_edit, 1);
            }
        }

        let hwnd_raw = hwnd as usize;
        let waker = Arc::new(move || unsafe {
            let _ = PostMessageW(hwnd_raw as HWND, WM_APP_BACKEND, 0, 0);
        });
        let backend = BackendHandle::spawn(params.data_dir.clone(), params.demo, waker);

        let mut rc: RECT = unsafe { std::mem::zeroed() };
        unsafe { GetClientRect(hwnd, &mut rc) };

        let mut state = Box::new(AppState {
            hwnd,
            data_dir: params.data_dir.clone(),
            dpi,
            width: rc.right - rc.left,
            height: rc.bottom - rc.top,
            appearance,
            palette,
            gdi,
            d2d,
            backend,
            tray,
            search_edit,
            composer_edit,
            phone_edit,
            inchat_edit,
            newchat_edit,
            link: LinkState::Connecting,
            force_offline_view: false,
            want_pairing_view: false,
            sidebar_hidden: false,
            always_on_top: false,
            chat_filter: ChatFilter::All,
            new_chat_open: false,
            inchat_search_open: false,
            inchat_matches: Vec::new(),
            inchat_match_pos: 0,
            inchat_match_label: String::new(),
            highlight_msg_id: None,
            unread_below: 0,
            gallery_open: false,
            gallery_tab: GalleryTab::Media,
            gallery_items: Vec::new(),
            gallery_scroll: 0,
            info_open: false,
            chat_info: None,
            info_scroll: 0,
            group_members: Vec::new(),
            mention_candidates: Vec::new(),
            mention_selected: 0,
            mention_token_range: None,
            pending_mentions: Vec::new(),
            chats: Vec::new(),
            active_chat: None,
            messages: Vec::new(),
            has_more_messages: false,
            loading_older: false,
            search_hits: None,
            starred_hits: None,
            pending_jump_msg_id: None,
            drafts: HashMap::new(),
            reply_to: None,
            edit_target: None,
            pending_files: Vec::new(),
            typing_entries: HashMap::new(),
            typing_labels: HashMap::new(),
            typing_timer_active: false,
            last_typing_sent: None,
            notice: None,
            chat_scroll: 0,
            msg_scroll: 0,
            hover_chat: None,
            hover_hand: false,
            layout: FrameLayout::default(),
            suppress_search_event: false,
            suppress_composer_event: false,
            voice: VoicePlayer::default(),
            voice_error: Arc::new(Mutex::new(None)),
            picker_open: false,
            picker_tab: PickerTab::Emoji,
            picker_reaction_target: None,
            fav_stickers: Vec::new(),
            fav_stickers_loaded: false,
            forward_target: None,
            forward_scroll: 0,
            lightbox_path: None,
            lightbox_zoom: 100,
            lightbox_pan: (0, 0),
            lightbox_drag: None,
            requested_avatars: HashSet::new(),
            last_notif_sound: None,
            last_notified_chat_jid: None,
            censor_pending_idx: None,
            censor_kind: CensorKind::BlackBox,
            censor_rects: Vec::new(),
            censor_drag_start: None,
            censor_draft: None,
            force_quit: false,
            loading_older_from_phone: false,
            pending_hd_mode: false,
            pending_scroll_to_msg_id: None,
            pending_open_target: params.open_target.clone(),
            storage_open: false,
            storage_stats: None,
            storage_loading: false,
        });
        state.sync_child_controls();
        let ptr = Box::into_raw(state);
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize) };
        return 0;
    }

    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppState;
    if state_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *state_ptr };

    match msg {
        WM_ERASEBKGND => 1,
        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam as *mut MINMAXINFO) };
            mmi.ptMinTrackSize.x = scale(640, state.dpi);
            mmi.ptMinTrackSize.y = scale(440, state.dpi);
            0
        }
        WM_SIZE => {
            if wparam == SIZE_MINIMIZED {
                state.trim_idle_memory(true);
                return 0;
            }
            state.width = (lparam & 0xFFFF) as i16 as i32;
            state.height = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            state.sync_child_controls();
            state.invalidate();
            0
        }
        WM_DPICHANGED => {
            state.dpi = (wparam & 0xFFFF) as u32;
            state.apply_theme_and_fonts();
            state.sync_child_controls();
            0
        }
        WM_SETTINGCHANGE => {
            if state.appearance.theme_mode == ThemeMode::Auto {
                let dark = theme::system_uses_dark_mode();
                if dark != state.palette.dark {
                    state.apply_theme_and_fonts();
                }
            }
            0
        }
        WM_POWERBROADCAST => {
            if matches!(wparam, PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND) {
                state.backend.send(BackendCmd::ReconnectIfNeeded);
            }
            1
        }
        WM_CTLCOLOREDIT => {
            let hdc = wparam as HDC;
            unsafe {
                SetTextColor(hdc, state.palette.text as COLORREF);
                SetBkColor(hdc, state.palette.input_bg as COLORREF);
            }
            state.gdi.brush_input as LRESULT
        }
        WM_APP_BACKEND => {
            state.drain_backend_events();
            0
        }
        WM_APP_SEND => {
            state.send_composer();
            0
        }
        WM_APP_SEARCH_SUBMIT => {
            let q = read_edit_text(state.search_edit);
            if q.trim().is_empty() {
                state.search_hits = None;
                state.backend.send(BackendCmd::LoadChats {
                    query: String::new(),
                    filter: state.chat_filter,
                });
            } else {
                state.backend.send(BackendCmd::SearchMessages { query: q });
            }
            state.invalidate();
            0
        }
        WM_APP_PAIR_SUBMIT => {
            state.submit_phone_pairing();
            0
        }
        WM_APP_HOTKEY_ESCAPE => {
            if state.censor_pending_idx.is_some() {
                state.close_censor();
            } else if state.lightbox_path.is_some() {
                state.close_lightbox();
            } else if state.forward_target.is_some() {
                state.handle_action(UiAction::ClickCloseForwardModal);
            } else if state.picker_open {
                state.picker_open = false;
                state.picker_reaction_target = None;
                state.invalidate();
            } else if !state.mention_candidates.is_empty() {
                state.mention_candidates.clear();
                state.mention_token_range = None;
                state.mention_selected = 0;
                state.invalidate();
            } else if state.inchat_search_open {
                state.toggle_inchat_search();
            } else if state.storage_open {
                state.close_storage_panel();
            } else if state.info_open {
                state.close_chat_info();
            } else if state.gallery_open {
                state.close_gallery();
            } else if state.new_chat_open {
                state.toggle_new_chat_bar();
            } else if state.edit_target.is_some() {
                state.edit_target = None;
                state.set_composer_text_silently("");
                state.invalidate();
            } else if !state.pending_files.is_empty() {
                state.clear_pending_files(true);
                state.notice = None;
                state.invalidate();
            } else if state.reply_to.is_some() {
                state.reply_to = None;
                state.invalidate();
            } else if state.search_hits.is_some() || !read_edit_text(state.search_edit).is_empty()
            {
                state.handle_action(UiAction::ClearSearchHits);
            }
            0
        }
        WM_APP_VOICE_UPDATE => {
            if wparam == 1
                && let Ok(mut slot) = state.voice_error.lock()
                && let Some(err) = slot.take()
            {
                state.notice = Some((err, true));
            }
            state.invalidate();
            0
        }
        WM_APP_MENTION_UP => {
            state.step_mention_selection(-1);
            0
        }
        WM_APP_MENTION_DOWN => {
            state.step_mention_selection(1);
            0
        }
        WM_APP_MENTION_ACCEPT => {
            let idx = state.mention_selected;
            state.accept_mention(idx);
            0
        }
        WM_APP_PASTE => isize::from(state.handle_paste()),
        WM_APP_HOTKEY_FIND => {
            state.toggle_inchat_search();
            0
        }
        WM_APP_HOTKEY_NEWCHAT => {
            state.toggle_new_chat_bar();
            0
        }
        WM_APP_HOTKEY_FOCUS => {
            state.handle_action(UiAction::ClickToggleSidebar);
            0
        }
        WM_APP_HOTKEY_TOPMOST => {
            state.toggle_always_on_top();
            0
        }
        WM_APP_HOTKEY_ZOOM_IN => {
            state.adjust_zoom(10);
            0
        }
        WM_APP_HOTKEY_ZOOM_OUT => {
            state.adjust_zoom(-10);
            0
        }
        WM_APP_HOTKEY_ZOOM_RESET => {
            state.adjust_zoom(0);
            0
        }
        WM_APP_INCHAT_NEXT => {
            state.step_inchat_match(-1);
            0
        }
        WM_APP_INCHAT_PREV => {
            state.step_inchat_match(1);
            0
        }
        WM_APP_NEWCHAT_SUBMIT => {
            state.submit_new_chat();
            0
        }
        WM_TIMER => {
            if wparam == ID_TIMER_TYPING {
                state.expire_stale_typing();
            } else if wparam == ID_TIMER_HIGHLIGHT {
                unsafe {
                    KillTimer(hwnd, ID_TIMER_HIGHLIGHT);
                }
                state.highlight_msg_id = None;
                state.invalidate();
            } else if wparam == ID_TIMER_TRIM {
                unsafe {
                    KillTimer(hwnd, ID_TIMER_TRIM);
                }
                let hidden_or_min =
                    unsafe { IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 };
                state.trim_idle_memory(hidden_or_min);
            }
            0
        }
        WM_APP_HOTKEY_SEARCH => {
            if !state.show_pairing_screen() {
                if state.sidebar_hidden {
                    state.sidebar_hidden = false;
                    state.sync_child_controls();
                    state.invalidate();
                }
                unsafe { SetFocus(state.search_edit) };
            }
            0
        }
        WM_APP_HOTKEY_ATTACH => {
            state.pick_and_send_file();
            0
        }
        WM_APP_HOTKEY_TRAY => {
            state.hide_to_tray();
            0
        }
        WM_COMMAND => {
            let id = (wparam & 0xFFFF) as isize;
            let code = ((wparam >> 16) & 0xFFFF) as u16;
            if id == ID_SEARCH_EDIT && code == EN_CHANGE && !state.suppress_search_event {
                let query = read_edit_text(state.search_edit);
                if query.trim().is_empty() {
                    state.search_hits = None;
                }
                state.backend.send(BackendCmd::LoadChats {
                    query,
                    filter: state.chat_filter,
                });
            }
            if id == ID_INCHAT_EDIT && code == EN_CHANGE {
                state.refresh_inchat_matches(true);
            }
            if id == ID_COMPOSER_EDIT && code == EN_CHANGE && !state.suppress_composer_event {
                if unsafe { GetWindowTextLengthW(state.composer_edit) } > 0 {
                    state.notify_local_typing();
                } else {
                    state.clear_local_typing();
                }
                state.update_mention_candidates();
            }
            // Repaint child EDIT when emptied so our custom placeholder reappears immediately.
            if code == EN_CHANGE {
                let ctrl = lparam as HWND;
                if !ctrl.is_null() && unsafe { GetWindowTextLengthW(ctrl) } == 0 {
                    unsafe { InvalidateRect(ctrl, std::ptr::null(), 1) };
                }
            }
            0
        }
        WM_KEYDOWN => {
            let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) < 0 };
            let alt = unsafe { GetKeyState(VK_MENU as i32) < 0 };
            let vk = wparam as u16;
            if state.censor_pending_idx.is_some() {
                if ctrl && vk == b'Z' as u16 {
                    state.handle_action(UiAction::ClickCensorUndo);
                    return 0;
                }
                if vk == VK_RETURN {
                    state.apply_censor();
                    return 0;
                }
                if vk == VK_ESCAPE {
                    state.close_censor();
                    return 0;
                }
                return 0;
            }
            if ctrl && vk == b'C' as u16 && state.lightbox_path.is_some() {
                state.handle_action(UiAction::ClickLightboxCopy);
                return 0;
            }
            if ctrl && vk == b'K' as u16 {
                unsafe { PostMessageW(hwnd, WM_APP_HOTKEY_SEARCH, 0, 0) };
                return 0;
            }
            if ctrl && vk == b'F' as u16 {
                state.toggle_inchat_search();
                return 0;
            }
            if ctrl && vk == b'N' as u16 {
                state.toggle_new_chat_bar();
                return 0;
            }
            if ctrl && vk == b'T' as u16 {
                state.toggle_always_on_top();
                return 0;
            }
            if ctrl && vk == 0xDC {
                state.handle_action(UiAction::ClickToggleSidebar);
                return 0;
            }
            if ctrl && matches!(vk, 0xBB | 0x6B) {
                state.adjust_zoom(10);
                return 0;
            }
            if ctrl && matches!(vk, 0xBD | 0x6D) {
                state.adjust_zoom(-10);
                return 0;
            }
            if ctrl && matches!(vk, 0x30 | 0x60) {
                state.adjust_zoom(0);
                return 0;
            }
            if ctrl && vk == b'O' as u16 {
                state.pick_and_send_file();
                return 0;
            }
            if ctrl && vk == b'V' as u16 && state.handle_paste() {
                return 0;
            }
            if ctrl && vk == b'M' as u16 {
                state.hide_to_tray();
                return 0;
            }
            if alt && vk == VK_UP {
                state.switch_chat_delta(-1);
                return 0;
            }
            if alt && vk == VK_DOWN {
                state.switch_chat_delta(1);
                return 0;
            }
            if vk == VK_ESCAPE {
                unsafe { PostMessageW(hwnd, WM_APP_HOTKEY_ESCAPE, 0, 0) };
                return 0;
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_MOUSEMOVE => {
            let (x, y) = unpack_point(lparam);
            if let Some((sx, sy)) = state.censor_drag_start
                && state.censor_pending_idx.is_some()
            {
                let r = state.layout.censor_img_rect;
                let iw = (r.right - r.left).max(1) as f32;
                let ih = (r.bottom - r.top).max(1) as f32;
                let nx = ((x - r.left) as f32 / iw).clamp(0.0, 1.0);
                let ny = ((y - r.top) as f32 / ih).clamp(0.0, 1.0);
                state.censor_draft = Some(CensorRect {
                    x0: sx,
                    y0: sy,
                    x1: nx,
                    y1: ny,
                    kind: state.censor_kind,
                });
                state.invalidate();
                return 0;
            }
            if let Some((sx, sy, ox, oy)) = state.lightbox_drag
                && state.lightbox_path.is_some()
            {
                state.lightbox_pan = (ox + (x - sx), oy + (y - sy));
                state.invalidate();
                return 0;
            }
            state.hover_hand = state.layout.links.iter().any(|l| pt_in_rect(x, y, l.rect))
                || state.layout.hits.iter().any(|h| {
                    pt_in_rect(x, y, h.rect)
                        && matches!(
                            h.action,
                            UiAction::ClickAttachment(_)
                                | UiAction::ClickQuote(_)
                                | UiAction::ClickJumpToBottom
                                | UiAction::ClickRemovePending(_)
                                | UiAction::ClickClearPending
                                | UiAction::ClickCancelEdit
                                | UiAction::ClickCancelReply
                                | UiAction::SelectFilter(_)
                                | UiAction::SelectStarredHit(_)
                                | UiAction::SelectGalleryTab(_)
                                | UiAction::ActivateGalleryItem(_)
                                | UiAction::JumpToGalleryMsg(_)
                                | UiAction::PickMention(_)
                                | UiAction::ClickSettingsMenu
                                | UiAction::ClickToggleGallery
                                | UiAction::ClickCloseGallery
                                | UiAction::ClickVoicePlay(_)
                                | UiAction::ClickVoiceSpeed
                                | UiAction::ClickPollOption(_, _)
                                | UiAction::ClickLocation(_)
                                | UiAction::ClickContactStartChat(_)
                                | UiAction::ClickToggleEmojiPicker
                                | UiAction::SelectPickerTab(_)
                                | UiAction::PickEmoji(_)
                                | UiAction::PickFavSticker(_)
                                | UiAction::ClickClosePicker
                                | UiAction::ClickOpenChatInfo
                                | UiAction::ClickCloseChatInfo
                                | UiAction::SetChatTimer(_)
                                | UiAction::ClickCopyInviteLink
                                | UiAction::ClickInfoPin
                                | UiAction::ClickInfoMute
                                | UiAction::ClickInfoArchive
                                | UiAction::ClickInfoOpenGallery
                                | UiAction::ClickForwardTarget(_)
                                | UiAction::ClickCloseForwardModal
                                | UiAction::ClickLightboxZoomIn
                                | UiAction::ClickLightboxZoomOut
                                | UiAction::ClickLightboxZoomReset
                                | UiAction::ClickLightboxCopy
                                | UiAction::ClickLightboxSave
                                | UiAction::ClickLightboxOpenExternal
                                | UiAction::ClickCloseLightbox
                                | UiAction::ClickCensorPending(_)
                                | UiAction::SetCensorKind(_)
                                | UiAction::ClickCensorUndo
                                | UiAction::ClickCensorClear
                                | UiAction::ClickCensorApply
                                | UiAction::ClickCensorCancel
                                | UiAction::RequestOlderFromPhone
                                | UiAction::ClickCopyPairCode
                                | UiAction::ClickBackToQr
                                | UiAction::ClickTogglePendingHd
                                | UiAction::ClickCloseStorage
                                | UiAction::ClickClearCache(_)
                                | UiAction::ClickRefreshStorage
                                | UiAction::ClickOpenDataFolder
                                | UiAction::ClickInfoMarkUnread
                        )
                });
            let new_hover = if !state.show_pairing_screen()
                && state.search_hits.is_none()
                && pt_in_rect(x, y, state.layout.chat_list_rect)
            {
                let row_h = scale(58, state.dpi);
                let idx =
                    ((y - state.layout.chat_list_rect.top + state.chat_scroll) / row_h) as usize;
                (idx < state.chats.len()).then_some(idx)
            } else {
                None
            };
            if new_hover != state.hover_chat {
                state.hover_chat = new_hover;
                state.invalidate();
            }
            0
        }
        WM_SETCURSOR => {
            if (lparam & 0xFFFF) as u32 == 1 && state.hover_hand {
                unsafe {
                    SetCursor(LoadCursorW(std::ptr::null_mut(), IDC_HAND));
                }
                return 1;
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_LBUTTONDOWN => {
            let (x, y) = unpack_point(lparam);
            if let Some(link) = state
                .layout
                .links
                .iter()
                .rev()
                .find(|l| pt_in_rect(x, y, l.rect))
                .cloned()
            {
                state.handle_clicked_url(&link.url);
                return 0;
            }
            if let Some(hit) = state
                .layout
                .hits
                .iter()
                .rev()
                .find(|h| pt_in_rect(x, y, h.rect))
                .copied()
            {
                state.handle_action(hit.action);
            } else if state.censor_pending_idx.is_some()
                && pt_in_rect(x, y, state.layout.censor_img_rect)
            {
                let r = state.layout.censor_img_rect;
                let iw = (r.right - r.left).max(1) as f32;
                let ih = (r.bottom - r.top).max(1) as f32;
                let nx = ((x - r.left) as f32 / iw).clamp(0.0, 1.0);
                let ny = ((y - r.top) as f32 / ih).clamp(0.0, 1.0);
                state.censor_drag_start = Some((nx, ny));
                state.censor_draft = Some(CensorRect {
                    x0: nx,
                    y0: ny,
                    x1: nx,
                    y1: ny,
                    kind: state.censor_kind,
                });
                state.invalidate();
            } else if state.lightbox_path.is_some()
                && pt_in_rect(x, y, state.layout.lightbox_viewport)
            {
                state.lightbox_drag = Some((x, y, state.lightbox_pan.0, state.lightbox_pan.1));
            } else if state.picker_open && !pt_in_rect(x, y, state.layout.picker_rect) {
                state.picker_open = false;
                state.picker_reaction_target = None;
                state.invalidate();
            }
            0
        }
        WM_LBUTTONUP => {
            if state.censor_drag_start.take().is_some()
                && let Some(draft) = state.censor_draft.take()
            {
                if (draft.x1 - draft.x0).abs() >= 0.008 && (draft.y1 - draft.y0).abs() >= 0.008 {
                    state.censor_rects.push(draft);
                }
                state.invalidate();
            }
            state.lightbox_drag = None;
            0
        }
        WM_LBUTTONDBLCLK => {
            let (x, y) = unpack_point(lparam);
            if let Some(b) = state
                .layout
                .bubbles
                .iter()
                .rev()
                .find(|b| pt_in_rect(x, y, b.rect))
                .copied()
                && let Some(m) = state.messages.get(b.msg_index).cloned()
                && !m.deleted
            {
                let preview = if !m.body.is_empty() {
                    m.body.chars().take(60).collect()
                } else {
                    format!("[{}]", m.kind.label())
                };
                state.reply_to = Some(Quote {
                    id: m.id,
                    sender: m.sender_name,
                    preview,
                });
                unsafe { SetFocus(state.composer_edit) };
                state.invalidate();
            }
            0
        }
        WM_RBUTTONUP => {
            let (x, y) = unpack_point(lparam);
            if let Some(fh) = state
                .layout
                .fav_sticker_hits
                .iter()
                .rev()
                .find(|f| pt_in_rect(x, y, f.rect))
                .copied()
            {
                state.show_fav_sticker_context_menu(fh.idx);
            } else if let Some(b) = state
                .layout
                .bubbles
                .iter()
                .rev()
                .find(|b| pt_in_rect(x, y, b.rect))
                .copied()
            {
                state.show_message_context_menu(b.msg_index);
            } else if let Some(row) = state
                .layout
                .chat_rows
                .iter()
                .rev()
                .find(|r| pt_in_rect(x, y, r.rect))
                .copied()
            {
                state.show_chat_context_menu(row.chat_index);
            }
            0
        }
        WM_DROPFILES => {
            let hdrop = wparam as HDROP;
            let from_composer = lparam == 1;
            state.handle_dropped_files(hdrop, from_composer);
            0
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) & 0xFFFF) as i16 as i32;
            let step = scale(48, state.dpi);
            let mut pt = POINT {
                x: (lparam & 0xFFFF) as i16 as i32,
                y: ((lparam >> 16) & 0xFFFF) as i16 as i32,
            };
            unsafe {
                ScreenToClient(hwnd, &mut pt);
            }
            if state.lightbox_path.is_some() {
                if delta > 0 {
                    state.lightbox_zoom = (state.lightbox_zoom + 25).min(300);
                } else {
                    state.lightbox_zoom = state.lightbox_zoom.saturating_sub(25).max(50);
                    if state.lightbox_zoom <= 100 {
                        state.lightbox_pan = (0, 0);
                    }
                }
                state.invalidate();
            } else if state.forward_target.is_some() {
                let change = if delta > 0 { -step } else { step };
                state.forward_scroll =
                    (state.forward_scroll + change).clamp(0, state.layout.max_forward_scroll);
                state.invalidate();
            } else if pt_in_rect(pt.x, pt.y, state.layout.chat_list_rect) {
                let change = if delta > 0 { -step } else { step };
                state.chat_scroll =
                    (state.chat_scroll + change).clamp(0, state.layout.max_chat_scroll);
                state.invalidate();
            } else if state.gallery_open && pt_in_rect(pt.x, pt.y, state.layout.gallery_rect) {
                let change = if delta > 0 { -step } else { step };
                state.gallery_scroll =
                    (state.gallery_scroll + change).clamp(0, state.layout.max_gallery_scroll);
                state.invalidate();
            } else if state.info_open && pt_in_rect(pt.x, pt.y, state.layout.info_rect) {
                let change = if delta > 0 { -step } else { step };
                state.info_scroll =
                    (state.info_scroll + change).clamp(0, state.layout.max_info_scroll);
                state.invalidate();
            } else if pt_in_rect(pt.x, pt.y, state.layout.msg_view_rect) {
                let change = if delta > 0 { step } else { -step };
                state.msg_scroll =
                    (state.msg_scroll + change).clamp(0, state.layout.max_msg_scroll);
                if state.msg_scroll < 60 {
                    state.unread_below = 0;
                }
                if state.msg_scroll
                    >= state
                        .layout
                        .max_msg_scroll
                        .saturating_sub(scale(24, state.dpi))
                    && delta > 0
                {
                    state.request_older_messages();
                }
                state.invalidate();
            }
            0
        }
        WM_TRAY_CALLBACK => {
            let ev = (lparam & 0xFFFF) as u32;
            if ev == NIN_BALLOONUSERCLICK {
                state.restore_from_tray();
                if let Some(jid) = state.last_notified_chat_jid.clone() {
                    state.open_chat(jid);
                }
            } else if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                state.restore_from_tray();
            } else if ev == WM_RBUTTONUP {
                state.show_tray_menu();
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let voice_state = state.voice.state();
            let forward_preview = state
                .forward_target
                .as_ref()
                .map(|(_, _, p)| p.as_str())
                .unwrap_or("");
            let censor_path = state
                .censor_pending_idx
                .and_then(|i| state.pending_files.get(i))
                .map(|f| f.path.as_path());
            let paint_state = PaintState {
                width: state.width,
                height: state.height,
                dpi: state.dpi,
                palette: &state.palette,
                appearance: &state.appearance,
                link: &state.link,
                show_pairing: state.show_pairing_screen(),
                sidebar_hidden: state.sidebar_hidden,
                always_on_top: state.always_on_top,
                chat_filter: state.chat_filter,
                new_chat_open: state.new_chat_open,
                inchat_search_open: state.inchat_search_open,
                inchat_match_label: &state.inchat_match_label,
                highlight_msg_id: state.highlight_msg_id.as_deref(),
                unread_below: state.unread_below,
                gallery_open: state.gallery_open,
                gallery_tab: state.gallery_tab,
                gallery_items: &state.gallery_items,
                gallery_scroll: state.gallery_scroll,
                info_open: state.info_open,
                chat_info: state.chat_info.as_ref(),
                info_scroll: state.info_scroll,
                mention_candidates: &state.mention_candidates,
                mention_selected: state.mention_selected,
                chats: &state.chats,
                active_chat: state.active_chat.as_deref(),
                messages: &state.messages,
                has_more_messages: state.has_more_messages,
                search_hits: state.search_hits.as_deref(),
                starred_hits: state.starred_hits.as_deref(),
                drafts: &state.drafts,
                reply_to: state.reply_to.as_ref(),
                edit_target: state.edit_target.as_ref(),
                pending_files: &state.pending_files,
                typing_map: &state.typing_labels,
                notice: state.notice.as_ref(),
                chat_scroll: state.chat_scroll,
                msg_scroll: state.msg_scroll,
                hover_chat: state.hover_chat,
                voice_state: voice_state.as_ref(),
                voice_speed_x10: state.voice.speed_x10(),
                picker_open: state.picker_open,
                picker_tab: state.picker_tab,
                picker_for_reaction: state.picker_reaction_target.is_some(),
                fav_stickers: &state.fav_stickers,
                forward_open: state.forward_target.is_some(),
                forward_preview,
                forward_scroll: state.forward_scroll,
                lightbox_path: state.lightbox_path.as_deref(),
                lightbox_zoom: state.lightbox_zoom,
                lightbox_pan: state.lightbox_pan,
                censor_path,
                censor_kind: state.censor_kind,
                censor_rects: &state.censor_rects,
                censor_draft: state.censor_draft,
                loading_older_from_phone: state.loading_older_from_phone,
                pending_hd_mode: state.pending_hd_mode,
                storage_open: state.storage_open,
                storage_stats: state.storage_stats.as_ref(),
                storage_loading: state.storage_loading,
            };
            paint_window(hdc, &mut state.d2d, &paint_state, &mut state.layout);
            unsafe { EndPaint(hwnd, &ps) };
            // If Jump-to-Quoted just loaded an older page, now that msg_scroll_targets are measured, snap straight to it!
            if let Some(target_id) = state.pending_scroll_to_msg_id.take()
                && let Some(pos) = state.messages.iter().position(|m| m.id == target_id)
                && let Some(&target_scroll) = state.layout.msg_scroll_targets.get(pos)
            {
                state.msg_scroll = target_scroll.clamp(0, state.layout.max_msg_scroll);
                if state.msg_scroll < 60 {
                    state.unread_below = 0;
                }
                state.invalidate();
            }
            0
        }
        WM_COPYDATA => {
            let cds = lparam as *const COPYDATASTRUCT;
            if !cds.is_null() {
                let cds_ref = unsafe { &*cds };
                if cds_ref.dwData == COPYDATA_OPEN_TARGET {
                    state.restore_from_tray();
                    if cds_ref.cbData > 0 && !cds_ref.lpData.is_null() {
                        let bytes = unsafe {
                            std::slice::from_raw_parts(
                                cds_ref.lpData.cast::<u8>(),
                                (cds_ref.cbData as usize).min(4096),
                            )
                        };
                        if let Ok(raw) = std::str::from_utf8(bytes)
                            && !raw.trim().is_empty()
                        {
                            state.open_target_str(raw);
                        }
                    }
                    return 1;
                }
            }
            0
        }
        WM_APP_FORCE_QUIT => {
            state.force_quit = true;
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_CLOSE => {
            if state.appearance.close_to_tray && !state.force_quit {
                state.hide_to_tray();
            } else {
                unsafe { DestroyWindow(hwnd) };
            }
            0
        }
        WM_DESTROY => {
            state.voice.stop();
            if state.typing_timer_active {
                unsafe {
                    KillTimer(hwnd, ID_TIMER_TYPING);
                }
            }
            unsafe {
                KillTimer(hwnd, ID_TIMER_HIGHLIGHT);
                KillTimer(hwnd, ID_TIMER_TRIM);
            }
            state.clear_pending_files(true);
            // Free subclass metadata on child EDIT controls cleanly before dropping AppState.
            for ctrl in [
                state.search_edit,
                state.composer_edit,
                state.phone_edit,
                state.inchat_edit,
                state.newchat_edit,
            ] {
                unsafe { detach_edit_subclass(ctrl) };
            }
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            let mut owned = unsafe { Box::from_raw(state_ptr) };
            owned.backend.shutdown();
            drop(owned);
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn create_edit(
    parent: HWND,
    id: isize,
    style: u32,
    font: windows_sys::Win32::Graphics::Gdi::HFONT,
    dpi: u32,
    placeholder: &str,
    multiline: bool,
    subclass_proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) -> HWND {
    let class = to_wide("EDIT");
    let hinstance = unsafe { GetModuleHandleW(std::ptr::null()) };
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            std::ptr::null(),
            style,
            0,
            0,
            10,
            10,
            parent,
            id as windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
            hinstance,
            std::ptr::null(),
        )
    };
    if !hwnd.is_null() {
        unsafe {
            SendMessageW(hwnd, WM_SETFONT, font as WPARAM, 1);
            let margin = ((scale(6, dpi) as usize) << 16) | (scale(6, dpi) as usize);
            SendMessageW(
                hwnd,
                EM_SETMARGINS,
                EC_LEFTMARGIN | EC_RIGHTMARGIN,
                margin as LPARAM,
            );
            let prev = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, subclass_proc as usize as isize);
            let orig_proc: WNDPROC = std::mem::transmute(prev);
            let data = Box::new(EditSubclassData {
                orig_proc,
                placeholder: to_wide(placeholder),
                multiline,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(data) as isize);
        }
    }
    hwnd
}

unsafe fn detach_edit_subclass(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut EditSubclassData;
    if !ptr.is_null() {
        unsafe {
            let data = Box::from_raw(ptr);
            let proc_addr: isize = std::mem::transmute(data.orig_proc);
            SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc_addr);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
    }
}

unsafe fn position_child(hwnd: HWND, rect: Option<RECT>) {
    if hwnd.is_null() {
        return;
    }
    match rect {
        Some(r) => unsafe {
            MoveWindow(hwnd, r.left, r.top, r.right - r.left, r.bottom - r.top, 1);
            ShowWindow(hwnd, SW_SHOW);
        },
        None => unsafe {
            ShowWindow(hwnd, SW_HIDE);
        },
    }
}

fn call_orig_edit(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const EditSubclassData;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let orig = (*ptr).orig_proc;
        let res = CallWindowProcW(orig, hwnd, msg, wparam, lparam);
        if msg == WM_PAINT && GetWindowTextLengthW(hwnd) == 0 {
            paint_edit_placeholder(hwnd, &*ptr);
        }
        res
    }
}

/// Draws a crisp muted placeholder text directly onto an empty Win32 EDIT control
/// (works reliably on every Windows 10/11 build for both single-line and multiline inputs).
unsafe fn paint_edit_placeholder(hwnd: HWND, data: &EditSubclassData) {
    let parent = unsafe { GetParent(hwnd) };
    let state_ptr = unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const AppState;
    if state_ptr.is_null() || data.placeholder.len() <= 1 {
        return;
    }
    let state = unsafe { &*state_ptr };
    let hdc = unsafe { GetDC(hwnd) };
    if hdc.is_null() {
        return;
    }
    let mut rc: RECT = unsafe { std::mem::zeroed() };
    unsafe {
        GetClientRect(hwnd, &mut rc);
        rc.left += scale(6, state.dpi);
        rc.right -= scale(6, state.dpi);
        let old = SelectObject(hdc, state.gdi.font_regular);
        SetBkMode(hdc, TRANSPARENT as i32);
        SetTextColor(hdc, state.palette.text_muted);
        let flags = if data.multiline {
            rc.top += scale(1, state.dpi);
            DT_LEFT | DT_SINGLELINE | DT_NOPREFIX
        } else {
            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX
        };
        DrawTextW(
            hdc,
            data.placeholder.as_ptr(),
            (data.placeholder.len() - 1) as i32,
            &mut rc,
            flags,
        );
        SelectObject(hdc, old);
        ReleaseDC(hwnd, hdc);
    }
}

/// Forwards mouse wheel scrolling to the parent window whenever the pointer is over
/// the chat list or message history, even while an EDIT box holds keyboard focus.
unsafe fn maybe_forward_wheel(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> bool {
    let parent = unsafe { GetParent(hwnd) };
    let state_ptr = unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const AppState;
    if state_ptr.is_null() {
        return false;
    }
    let state = unsafe { &*state_ptr };
    let mut pt = POINT {
        x: (lparam & 0xFFFF) as i16 as i32,
        y: ((lparam >> 16) & 0xFFFF) as i16 as i32,
    };
    unsafe { ScreenToClient(parent, &mut pt) };
    if pt_in_rect(pt.x, pt.y, state.layout.chat_list_rect)
        || pt_in_rect(pt.x, pt.y, state.layout.msg_view_rect)
        || (state.gallery_open && pt_in_rect(pt.x, pt.y, state.layout.gallery_rect))
        || (state.info_open && pt_in_rect(pt.x, pt.y, state.layout.info_rect))
    {
        unsafe { SendMessageW(parent, WM_MOUSEWHEEL, wparam, lparam) };
        return true;
    }
    false
}

unsafe extern "system" fn composer_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_DROPFILES {
        let parent = unsafe { GetParent(hwnd) };
        unsafe { SendMessageW(parent, WM_DROPFILES, wparam, 1) };
        return 0;
    }
    if msg == WM_PASTE {
        let parent = unsafe { GetParent(hwnd) };
        if unsafe { SendMessageW(parent, WM_APP_PASTE, 0, 0) } != 0 {
            return 0;
        }
    }
    if msg == WM_MOUSEWHEEL && unsafe { maybe_forward_wheel(hwnd, wparam, lparam) } {
        return 0;
    }
    if msg == WM_CHAR {
        let ch = wparam as u32;
        let shift = unsafe { GetKeyState(VK_SHIFT as i32) < 0 };
        if (ch == 0x0D && !shift) || ch == 0x1B || (ch == 0x09 && unsafe { composer_has_mention_popup(hwnd) }) {
            return 0; // Suppress Windows beep and unwanted newline/tab on Enter/Esc/Mention Tab.
        }
    }
    if msg == WM_KEYDOWN {
        let vk = wparam as u16;
        let shift = unsafe { GetKeyState(VK_SHIFT as i32) < 0 };
        let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) < 0 };
        let parent = unsafe { GetParent(hwnd) };
        if unsafe { composer_has_mention_popup(hwnd) } {
            if vk == VK_UP {
                unsafe { PostMessageW(parent, WM_APP_MENTION_UP, 0, 0) };
                return 0;
            }
            if vk == VK_DOWN {
                unsafe { PostMessageW(parent, WM_APP_MENTION_DOWN, 0, 0) };
                return 0;
            }
            if (vk == VK_RETURN && !shift) || vk == VK_TAB {
                unsafe { PostMessageW(parent, WM_APP_MENTION_ACCEPT, 0, 0) };
                return 0;
            }
        }
        if vk == VK_RETURN && !shift {
            unsafe { PostMessageW(parent, WM_APP_SEND, 0, 0) };
            return 0;
        }
        if vk == VK_ESCAPE {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_ESCAPE, 0, 0) };
            return 0;
        }
        if ctrl && vk == b'K' as u16 {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_SEARCH, 0, 0) };
            return 0;
        }
        if ctrl && vk == b'F' as u16 {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_FIND, 0, 0) };
            return 0;
        }
        if ctrl && vk == b'N' as u16 {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_NEWCHAT, 0, 0) };
            return 0;
        }
        if ctrl && vk == b'T' as u16 {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_TOPMOST, 0, 0) };
            return 0;
        }
        if ctrl && vk == 0xDC {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_FOCUS, 0, 0) };
            return 0;
        }
        if ctrl && matches!(vk, 0xBB | 0x6B) {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_ZOOM_IN, 0, 0) };
            return 0;
        }
        if ctrl && matches!(vk, 0xBD | 0x6D) {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_ZOOM_OUT, 0, 0) };
            return 0;
        }
        if ctrl && matches!(vk, 0x30 | 0x60) {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_ZOOM_RESET, 0, 0) };
            return 0;
        }
        if ctrl && vk == b'O' as u16 {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_ATTACH, 0, 0) };
            return 0;
        }
        if ctrl && vk == b'M' as u16 {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_TRAY, 0, 0) };
            return 0;
        }
    }
    call_orig_edit(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn search_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_MOUSEWHEEL && unsafe { maybe_forward_wheel(hwnd, wparam, lparam) } {
        return 0;
    }
    if msg == WM_CHAR && matches!(wparam as u32, 0x0D | 0x1B) {
        return 0;
    }
    if msg == WM_KEYDOWN {
        let vk = wparam as u16;
        let parent = unsafe { GetParent(hwnd) };
        if vk == VK_RETURN {
            unsafe { PostMessageW(parent, WM_APP_SEARCH_SUBMIT, 0, 0) };
            return 0;
        }
        if vk == VK_ESCAPE {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_ESCAPE, 0, 0) };
            return 0;
        }
    }
    call_orig_edit(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn inchat_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CHAR && matches!(wparam as u32, 0x0D | 0x1B) {
        return 0;
    }
    if msg == WM_KEYDOWN {
        let vk = wparam as u16;
        let shift = unsafe { GetKeyState(VK_SHIFT as i32) < 0 };
        let parent = unsafe { GetParent(hwnd) };
        if vk == VK_RETURN {
            let cmd = if shift {
                WM_APP_INCHAT_PREV
            } else {
                WM_APP_INCHAT_NEXT
            };
            unsafe { PostMessageW(parent, cmd, 0, 0) };
            return 0;
        }
        if vk == VK_ESCAPE {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_ESCAPE, 0, 0) };
            return 0;
        }
    }
    call_orig_edit(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn newchat_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CHAR && matches!(wparam as u32, 0x0D | 0x1B) {
        return 0;
    }
    if msg == WM_KEYDOWN {
        let vk = wparam as u16;
        let parent = unsafe { GetParent(hwnd) };
        if vk == VK_RETURN {
            unsafe { PostMessageW(parent, WM_APP_NEWCHAT_SUBMIT, 0, 0) };
            return 0;
        }
        if vk == VK_ESCAPE {
            unsafe { PostMessageW(parent, WM_APP_HOTKEY_ESCAPE, 0, 0) };
            return 0;
        }
    }
    call_orig_edit(hwnd, msg, wparam, lparam)
}

unsafe extern "system" fn phone_edit_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CHAR && (wparam as u32) == 0x0D {
        return 0;
    }
    if msg == WM_KEYDOWN && (wparam as u16) == VK_RETURN {
        let parent = unsafe { GetParent(hwnd) };
        unsafe { PostMessageW(parent, WM_APP_PAIR_SUBMIT, 0, 0) };
        return 0;
    }
    call_orig_edit(hwnd, msg, wparam, lparam)
}

unsafe fn composer_has_mention_popup(hwnd: HWND) -> bool {
    let parent = unsafe { GetParent(hwnd) };
    let state_ptr = unsafe { GetWindowLongPtrW(parent, GWLP_USERDATA) } as *const AppState;
    if state_ptr.is_null() {
        return false;
    }
    let state = unsafe { &*state_ptr };
    !state.mention_candidates.is_empty()
}

fn read_edit_utf16(hwnd: HWND) -> Vec<u16> {
    if hwnd.is_null() {
        return Vec::new();
    }
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return Vec::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let written = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        buf.truncate(written.max(0) as usize);
        buf
    }
}

fn read_edit_text(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let written = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..written.max(0) as usize])
    }
}

fn set_edit_text(hwnd: HWND, text: &str) {
    if hwnd.is_null() {
        return;
    }
    let wide = to_wide(text);
    unsafe {
        SetWindowTextW(hwnd, wide.as_ptr());
        InvalidateRect(hwnd, std::ptr::null(), 1);
    }
}

unsafe fn append_menu_item(
    menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
    id: u32,
    label: &str,
) {
    let wide = to_wide(label);
    unsafe {
        AppendMenuW(menu, MF_STRING, id as usize, wide.as_ptr());
    }
}

unsafe fn append_checked_item(
    menu: windows_sys::Win32::UI::WindowsAndMessaging::HMENU,
    id: u32,
    label: &str,
    checked: bool,
) {
    let wide = to_wide(label);
    let flags = if checked {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING
    };
    unsafe {
        AppendMenuW(menu, flags, id as usize, wide.as_ptr());
    }
}

fn unpack_point(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam & 0xFFFF) as i16 as i32,
        ((lparam >> 16) & 0xFFFF) as i16 as i32,
    )
}

fn pt_in_rect(x: i32, y: i32, r: RECT) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}
