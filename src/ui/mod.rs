//! Pure Win32 event-driven desktop UI (0% idle CPU, native Light/Dark theme, Direct2D/DirectWrite color emoji).

pub mod d2d;
pub mod dialogs;
pub mod paint;
pub mod theme;
pub mod tray;
pub mod wic;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DrawTextW, EndPaint, GetDC, HDC,
    InvalidateRect, PAINTSTRUCT, ReleaseDC, ScreenToClient, SelectObject, SetBkColor, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_MENU, VK_RETURN, VK_SHIFT, VK_UP,
};
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CW_USEDEFAULT, CallWindowProcW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, ES_AUTOVSCROLL, ES_MULTILINE,
    GWLP_USERDATA, GWLP_WNDPROC, GetClientRect, GetCursorPos, GetMessageW, GetParent,
    GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, IDC_ARROW, IDC_HAND, ICON_BIG,
    ICON_SMALL, IsIconic, IsWindowVisible, KillTimer, LoadCursorW, MF_SEPARATOR, MF_STRING,
    MINMAXINFO, MSG, MoveWindow, PostMessageW, PostQuitMessage, RegisterClassExW, SW_HIDE,
    SW_RESTORE, SW_SHOW, SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowTextW, ShowWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TrackPopupMenu,
    TranslateMessage, WM_APP, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLOREDIT,
    WM_DESTROY, WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_PASTE, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFONT, WM_SETICON, WM_SETTINGCHANGE, WM_SIZE,
    WM_TIMER, WNDCLASSEXW, WNDPROC, WS_CHILD, WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
};

use crate::backend::BackendHandle;
use crate::model::{
    BackendCmd, ChatMessage, ChatSummary, EditTarget, LinkState, MessageKind, PAGE_SIZE,
    PendingFile, Quote, TypingActivity, UiEvent,
};
use crate::ui::d2d::D2dRenderer;
use crate::ui::paint::{
    FrameLayout, PaintState, UiAction, compute_child_rects, paint_window, scale,
};
use crate::ui::theme::{GdiResources, Palette, to_wide};
use crate::ui::tray::{TrayIcon, WM_TRAY_CALLBACK};

const WM_APP_BACKEND: u32 = WM_APP + 1;
const WM_APP_SEND: u32 = WM_APP + 3;
const WM_APP_SEARCH_SUBMIT: u32 = WM_APP + 4;
const WM_APP_PAIR_SUBMIT: u32 = WM_APP + 5;
const WM_APP_HOTKEY_ESCAPE: u32 = WM_APP + 6;
const WM_APP_HOTKEY_SEARCH: u32 = WM_APP + 7;
const WM_APP_HOTKEY_ATTACH: u32 = WM_APP + 8;
const WM_APP_HOTKEY_TRAY: u32 = WM_APP + 9;
const WM_APP_PASTE: u32 = WM_APP + 10;

const ID_TIMER_TYPING: usize = 1;
const TYPING_TTL: Duration = Duration::from_secs(12);
const COMPOSING_THROTTLE: Duration = Duration::from_secs(4);

const ID_SEARCH_EDIT: isize = 101;
const ID_COMPOSER_EDIT: isize = 102;
const ID_PHONE_EDIT: isize = 103;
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
const MENU_REACT_THUMBS: u32 = 2010;
const MENU_REACT_HEART: u32 = 2011;
const MENU_REACT_LAUGH: u32 = 2012;
const MENU_REACT_PRAY: u32 = 2013;

const TRAY_OPEN: u32 = 3001;
const TRAY_QUIT: u32 = 3002;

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
    palette: Palette,
    gdi: GdiResources,
    d2d: D2dRenderer,
    backend: BackendHandle,
    tray: TrayIcon,
    search_edit: HWND,
    composer_edit: HWND,
    phone_edit: HWND,
    link: LinkState,
    force_offline_view: bool,
    want_pairing_view: bool,
    chats: Vec<ChatSummary>,
    active_chat: Option<String>,
    messages: Vec<ChatMessage>,
    has_more_messages: bool,
    loading_older: bool,
    search_hits: Option<Vec<ChatMessage>>,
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
        let rects = compute_child_rects(
            self.width,
            self.height,
            self.dpi,
            show_pairing,
            self.active_chat.is_some(),
        );
        // SAFETY: child HWNDs belong to this window and remain valid until WM_DESTROY.
        unsafe {
            position_child(self.search_edit, rects.search_edit);
            position_child(self.composer_edit, rects.composer_edit);
            position_child(self.phone_edit, rects.phone_edit);
        }
    }

    fn apply_theme_and_fonts(&mut self) {
        self.palette = Palette::for_system();
        self.gdi = GdiResources::new(self.dpi, &self.palette);
        self.d2d.update_dpi(self.dpi);
        theme::apply_titlebar_theme(self.hwnd, &self.palette);
        // SAFETY: sending WM_SETFONT and repainting valid child EDIT controls.
        unsafe {
            let margin = ((scale(6, self.dpi) as usize) << 16) | (scale(6, self.dpi) as usize);
            for ctrl in [self.search_edit, self.composer_edit, self.phone_edit] {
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
                    }
                    self.link = state;
                    need_layout = true;
                }
                UiEvent::ChatsLoaded(chats) => {
                    self.chats = chats;
                    if self.active_chat.is_none()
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
                            }
                        }
                        if notify && self.window_is_active() {
                            self.backend.send(BackendCmd::MarkRead {
                                chat_jid: chat_jid.clone(),
                            });
                        }
                    }
                    if notify && !self.window_is_active() {
                        let preview = if !message.body.is_empty() {
                            message.body.chars().take(90).collect::<String>()
                        } else {
                            format!("[{}]", message.kind.label())
                        };
                        self.tray.show_balloon(&chat_name, &preview);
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
                    if self.active_chat.as_deref() == Some(chat_jid.as_str())
                        && let Some(msg) = self.messages.iter_mut().find(|m| m.id == msg_id)
                        && let Some(media) = &mut msg.media
                    {
                        media.local_path = Some(path.clone());
                    }
                    self.d2d.clear_thumb_cache();
                    self.notice = Some((
                        if open_after {
                            "Lampiran selesai diunduh.".into()
                        } else {
                            "Foto selesai diunduh — klik foto untuk membuka ukuran penuh.".into()
                        },
                        false,
                    ));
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
                            chat_jid: active,
                            before_ts: None,
                            limit: count,
                        });
                    }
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
        self.clear_local_typing();
        self.clear_pending_files(true);
        self.edit_target = None;
        self.set_composer_text_silently("");
        self.active_chat = Some(jid.clone());
        self.messages.clear();
        self.has_more_messages = false;
        self.loading_older = false;
        self.msg_scroll = 0;
        self.reply_to = None;
        self.backend.send(BackendCmd::LoadMessages {
            chat_jid: jid.clone(),
            before_ts: None,
            limit: PAGE_SIZE,
        });
        self.backend.send(BackendCmd::MarkRead { chat_jid: jid });
        self.sync_child_controls();
        // SAFETY: focus composer for instant keyboard typing.
        unsafe {
            SetFocus(self.composer_edit);
        }
        self.invalidate();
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
            self.clear_local_typing();
            for pf in files {
                let file_caption = std::mem::take(&mut caption);
                self.backend.send(BackendCmd::SendFile {
                    chat_jid: chat_jid.clone(),
                    path: pf.path,
                    caption: file_caption,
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
        self.set_composer_text_silently("");
        self.clear_local_typing();
        let reply_to = self.reply_to.take();
        self.backend.send(BackendCmd::SendText {
            chat_jid,
            text,
            reply_to,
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
            UiAction::SelectSearchHit(idx) => {
                if let Some(hit) = self
                    .search_hits
                    .as_ref()
                    .and_then(|list| list.get(idx))
                    .cloned()
                {
                    self.search_hits = None;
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
                });
                self.invalidate();
            }
            UiAction::LoadOlder => self.request_older_messages(),
            UiAction::ClickSend => self.send_composer(),
            UiAction::ClickAttach => self.pick_and_send_file(),
            UiAction::ClickTray => {
                // SAFETY: hides main window into tray cleanly.
                unsafe {
                    ShowWindow(self.hwnd, SW_HIDE);
                }
            }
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
        if let Some(media) = &msg.media {
            if let Some(path) = &media.local_path
                && path.is_file()
            {
                dialogs::open_attachment_safely(self.hwnd, path);
                return;
            }
            self.backend.send(BackendCmd::DownloadMedia {
                chat_jid: msg.chat_jid.clone(),
                msg_id: msg.id.clone(),
                open_after: force_open || msg.kind != MessageKind::Image,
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
                append_menu_item(menu, MENU_COPY, "Salin teks");
                if msg.media.is_some() {
                    let lbl = if msg
                        .media
                        .as_ref()
                        .and_then(|m| m.local_path.as_ref())
                        .is_some()
                    {
                        "Buka lampiran"
                    } else {
                        "Unduh lampiran"
                    };
                    append_menu_item(menu, MENU_MEDIA, lbl);
                }
                if msg.from_me && msg.kind == MessageKind::Text {
                    append_menu_item(menu, MENU_EDIT, "Edit pesan");
                }
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                append_menu_item(menu, MENU_REACT_THUMBS, "Reaksi 👍");
                append_menu_item(menu, MENU_REACT_HEART, "Reaksi ❤️");
                append_menu_item(menu, MENU_REACT_LAUGH, "Reaksi 😂");
                append_menu_item(menu, MENU_REACT_PRAY, "Reaksi 🙏");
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

    fn show_tray_menu(&mut self) {
        let choice = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            append_menu_item(menu, TRAY_OPEN, "Buka WhatsLite");
            append_menu_item(menu, TRAY_QUIT, "Keluar");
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
            TRAY_QUIT => unsafe {
                DestroyWindow(self.hwnd);
            },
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
}

/// Starts the native Win32 event loop and runs until the user exits.
pub fn run(data_dir: PathBuf, demo: bool) -> anyhow::Result<()> {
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
    let mut params = CreateParams { data_dir, demo };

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
    unsafe {
        ShowWindow(hwnd, SW_SHOW);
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
        let palette = Palette::for_system();
        let gdi = GdiResources::new(dpi, &palette);
        let Ok(d2d) = D2dRenderer::new(dpi) else {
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
            palette,
            gdi,
            d2d,
            backend,
            tray,
            search_edit,
            composer_edit,
            phone_edit,
            link: LinkState::Connecting,
            force_offline_view: false,
            want_pairing_view: false,
            chats: Vec::new(),
            active_chat: None,
            messages: Vec::new(),
            has_more_messages: false,
            loading_older: false,
            search_hits: None,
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
            let dark = theme::system_uses_dark_mode();
            if dark != state.palette.dark {
                state.apply_theme_and_fonts();
            }
            0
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
            if state.edit_target.is_some() {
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
        WM_APP_PASTE => isize::from(state.handle_paste()),
        WM_TIMER => {
            if wparam == ID_TIMER_TYPING {
                state.expire_stale_typing();
            }
            0
        }
        WM_APP_HOTKEY_SEARCH => {
            if !state.show_pairing_screen() {
                unsafe { SetFocus(state.search_edit) };
            }
            0
        }
        WM_APP_HOTKEY_ATTACH => {
            state.pick_and_send_file();
            0
        }
        WM_APP_HOTKEY_TRAY => {
            unsafe { ShowWindow(hwnd, SW_HIDE) };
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
                state.backend.send(BackendCmd::LoadChats { query });
            }
            if id == ID_COMPOSER_EDIT && code == EN_CHANGE && !state.suppress_composer_event {
                if unsafe { GetWindowTextLengthW(state.composer_edit) } > 0 {
                    state.notify_local_typing();
                } else {
                    state.clear_local_typing();
                }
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
            if ctrl && vk == b'K' as u16 {
                unsafe { SetFocus(state.search_edit) };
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
                unsafe { ShowWindow(hwnd, SW_HIDE) };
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
            state.hover_hand = state.layout.links.iter().any(|l| pt_in_rect(x, y, l.rect))
                || state.layout.hits.iter().any(|h| {
                    pt_in_rect(x, y, h.rect)
                        && matches!(
                            h.action,
                            UiAction::ClickAttachment(_)
                                | UiAction::ClickRemovePending(_)
                                | UiAction::ClickClearPending
                                | UiAction::ClickCancelEdit
                                | UiAction::ClickCancelReply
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
                if !dialogs::open_url_safely(hwnd, &link.url) {
                    state.notice = Some(("Tautan tidak valid atau diblokir.".into(), true));
                    state.invalidate();
                }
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
            }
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
            if let Some(b) = state
                .layout
                .bubbles
                .iter()
                .rev()
                .find(|b| pt_in_rect(x, y, b.rect))
                .copied()
            {
                state.show_message_context_menu(b.msg_index);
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
            if pt_in_rect(pt.x, pt.y, state.layout.chat_list_rect) {
                let change = if delta > 0 { -step } else { step };
                state.chat_scroll =
                    (state.chat_scroll + change).clamp(0, state.layout.max_chat_scroll);
                state.invalidate();
            } else if pt_in_rect(pt.x, pt.y, state.layout.msg_view_rect) {
                let change = if delta > 0 { step } else { -step };
                state.msg_scroll =
                    (state.msg_scroll + change).clamp(0, state.layout.max_msg_scroll);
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
            if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                state.restore_from_tray();
            } else if ev == WM_RBUTTONUP {
                state.show_tray_menu();
            }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { std::mem::zeroed() };
            let hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let paint_state = PaintState {
                width: state.width,
                height: state.height,
                dpi: state.dpi,
                palette: &state.palette,
                link: &state.link,
                show_pairing: state.show_pairing_screen(),
                chats: &state.chats,
                active_chat: state.active_chat.as_deref(),
                messages: &state.messages,
                has_more_messages: state.has_more_messages,
                search_hits: state.search_hits.as_deref(),
                reply_to: state.reply_to.as_ref(),
                edit_target: state.edit_target.as_ref(),
                pending_files: &state.pending_files,
                typing_map: &state.typing_labels,
                notice: state.notice.as_ref(),
                chat_scroll: state.chat_scroll,
                msg_scroll: state.msg_scroll,
                hover_chat: state.hover_chat,
            };
            paint_window(hdc, &mut state.d2d, &paint_state, &mut state.layout);
            unsafe { EndPaint(hwnd, &ps) };
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            if state.typing_timer_active {
                unsafe {
                    KillTimer(hwnd, ID_TIMER_TYPING);
                }
            }
            state.clear_pending_files(true);
            // Free subclass metadata on child EDIT controls cleanly before dropping AppState.
            for ctrl in [state.search_edit, state.composer_edit, state.phone_edit] {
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
        if (ch == 0x0D && !shift) || ch == 0x1B {
            return 0; // Suppress Windows beep and unwanted newline on Enter/Esc.
        }
    }
    if msg == WM_KEYDOWN {
        let vk = wparam as u16;
        let shift = unsafe { GetKeyState(VK_SHIFT as i32) < 0 };
        let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) < 0 };
        let parent = unsafe { GetParent(hwnd) };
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

fn unpack_point(lparam: LPARAM) -> (i32, i32) {
    (
        (lparam & 0xFFFF) as i16 as i32,
        ((lparam >> 16) & 0xFFFF) as i16 as i32,
    )
}

fn pt_in_rect(x: i32, y: i32, r: RECT) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}
