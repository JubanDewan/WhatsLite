//! Single-threaded Tokio backend managing WhatsApp protocol (`whatsapp-rust`) and local SQLite archive.
//!
//! Architecture:
//! - Runs on ONE OS thread (`tokio::runtime::Builder::new_current_thread()`), avoiding thread-pool RAM overhead.
//! - Communicates with the Win32 UI strictly via `BackendCmd` / `UiEvent` channels and a `Waker` callback.
//! - Never logs message bodies, phone numbers, keys, or QR payloads.

use std::collections::{HashSet, VecDeque};
use std::io::{self, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc as std_mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

use tokio::sync::mpsc as tokio_mpsc;
use whatsapp_rust::download::MediaType;
use whatsapp_rust::features::{
    PollVoteCiphertext, ProfilePictureRequest, ProfilePictureTarget, ProfilePictureType,
};
use whatsapp_rust::http::HttpRequest;
use whatsapp_rust::media::{DocumentOptions, ImageOptions, document_message, image_message};
use whatsapp_rust::pair::NATIVE_CAMERA_DEEP_LINK_PREFIX;
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::prelude::{
    Bot, BotHandle, Client, EditOptions, Jid, MessageBuilderExt, MessageExt, MessageField,
    MessageId, MessageRef, SendOptions, wa,
};
use whatsapp_rust::store::SqliteStore;
use whatsapp_rust::types::events as wa_events;
use whatsapp_rust::types::message::MessageInfo;
use whatsapp_rust::upload::UploadOptions;
use whatsapp_rust::wacore::download::{DownloadWriter, Downloadable};
use whatsapp_rust::wacore::history_sync::{HistorySyncStream, MAX_DECOMPRESSED};
use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction;
use whatsapp_rust::wacore::store::DevicePropsOverride;
use whatsapp_rust::wacore::types::presence::{ChatActivity, ReceiptType};
use whatsapp_rust::wacore_binary::jid::JidExt;
use whatsapp_rust::waproto::protobuf::Message as _;
use whatsapp_rust::RevokeType;

use crate::model::{
    BackendCmd, CacheClearScope, ChatFilter, ChatInfoDetails, ChatMessage, ChatSummary,
    ContactCardData, GroupMember, LinkState, LocationData, MAX_DOWNLOAD_BYTES, MediaMeta,
    MessageKind, MessageStatus, PAGE_SIZE, Quote, StorageStats, TypingActivity, UiEvent,
    extract_vcard_phone, format_bytes, format_ephemeral_duration, is_placeholder_phone_name,
    jid_user_tag, normalize_phone_digits, normalize_phone_to_jid, now_unix, short_jid,
};
use crate::safety;
use crate::storage::Archive;

pub type Waker = Arc<dyn Fn() + Send + Sync>;

pub struct BackendHandle {
    cmd_tx: tokio_mpsc::UnboundedSender<BackendCmd>,
    event_rx: std_mpsc::Receiver<UiEvent>,
    thread: Option<JoinHandle<()>>,
}

impl BackendHandle {
    pub fn spawn(data_dir: PathBuf, demo: bool, waker: Waker) -> Self {
        let (cmd_tx, cmd_rx) = tokio_mpsc::unbounded_channel();
        let (event_tx, event_rx) = std_mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("whatslite-worker".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(err) => {
                        let _ = event_tx.send(UiEvent::Error(format!(
                            "Gagal memulai runtime backend: {err}"
                        )));
                        waker();
                        return;
                    }
                };
                rt.block_on(async move {
                    let mut worker = Worker::new(data_dir, demo, cmd_rx, event_tx, waker);
                    worker.run().await;
                });
            })
            .expect("gagal membuat thread backend");

        Self {
            cmd_tx,
            event_rx,
            thread: Some(thread),
        }
    }

    pub fn send(&self, cmd: BackendCmd) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn drain_events(&self) -> Vec<UiEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.event_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    pub fn shutdown(&mut self) {
        let _ = self.cmd_tx.send(BackendCmd::Shutdown);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for BackendHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct WaEventBridge {
    gen_id: u64,
    tx: tokio_mpsc::UnboundedSender<(u64, Arc<wa_events::Event>)>,
}

impl wa_events::EventHandler for WaEventBridge {
    fn handle_event(&self, event: Arc<wa_events::Event>) {
        let _ = self.tx.send((self.gen_id, event));
    }
}

struct Worker {
    data_dir: PathBuf,
    demo: bool,
    archive: Option<Archive>,
    cmd_rx: tokio_mpsc::UnboundedReceiver<BackendCmd>,
    wa_tx: tokio_mpsc::UnboundedSender<(u64, Arc<wa_events::Event>)>,
    wa_rx: tokio_mpsc::UnboundedReceiver<(u64, Arc<wa_events::Event>)>,
    internal_tx: tokio_mpsc::UnboundedSender<InternalMsg>,
    internal_rx: tokio_mpsc::UnboundedReceiver<InternalMsg>,
    event_tx: std_mpsc::Sender<UiEvent>,
    waker: Waker,
    client: Option<Arc<Client>>,
    bot_handle: Option<BotHandle>,
    bot_gen: u64,
    me_jid: String,
    me_lid: String,
    me_name: String,
    active_downloads: HashSet<(String, String)>,
    auto_sticker_inflight: usize,
    fetched_groups: HashSet<String>,
    fetched_avatars: HashSet<String>,
    avatar_queue: VecDeque<String>,
    avatar_inflight: usize,
    connected: bool,
    logged_out: bool,
    contacts_syncing: bool,
    current_query: String,
    current_filter: ChatFilter,
    pair_code_active: bool,
    latest_qr_payload: Option<String>,
    history_request_chat: Option<String>,
    demo_older_batches: u32,
}

enum InternalMsg {
    Downloaded {
        chat_jid: String,
        msg_id: String,
        open_after: bool,
        play_after: bool,
        silent: bool,
        result: Result<PathBuf, String>,
    },
    SentFile {
        chat_jid: String,
        result: Result<ChatMessage, String>,
    },
    Edited {
        chat_jid: String,
        msg_id: String,
        new_text: String,
        result: Result<(), String>,
    },
    Revoked {
        chat_jid: String,
        msg_id: String,
        result: Result<(), String>,
    },
    DeletedForMe {
        chat_jid: String,
        msg_id: String,
        result: Result<(), String>,
    },
    PairCode(Result<String, String>),
    HistoryParsed(Result<ParsedHistory, String>),
    GroupNameResolved {
        chat_jid: String,
        subject: String,
    },
    GroupMetadataLoaded {
        chat_jid: String,
        subject: Option<String>,
        description: Option<String>,
        participant_count: Option<u32>,
        ephemeral_secs: Option<u32>,
        lids: Vec<(String, String)>,
        members: Vec<(String, bool)>,
        emit_info: bool,
    },
    AvatarFetched {
        chat_jid: String,
        result: Option<PathBuf>,
    },
    PollVoteDecrypted {
        chat_jid: String,
        poll_msg_id: String,
        voter_jid: String,
        choices: Vec<usize>,
        ts: i64,
    },
    PollVoted {
        chat_jid: String,
        msg_id: String,
        choices: Vec<usize>,
        result: Result<(), String>,
    },
    DisappearingTimerSet {
        chat_jid: String,
        secs: u32,
        result: Result<(), String>,
    },
    InviteLinkFetched {
        chat_jid: String,
        result: Result<String, String>,
    },
    ContactsSynced(bool),
    StorageInspected(StorageStats),
    CacheCleared {
        scope: CacheClearScope,
        freed_bytes: u64,
        stats: StorageStats,
    },
    OlderHistoryRequested {
        chat_jid: String,
        result: Result<(), String>,
    },
    NeedRelink {
        gen_id: u64,
        reset_session: bool,
    },
}

struct ParsedHistory {
    chats: Vec<ParsedHistoryChat>,
    push_names: Vec<(String, String)>,
    lids: Vec<(String, String)>,
}

struct ParsedHistoryChat {
    jid: String,
    lid_jid: Option<String>,
    pn_jid: Option<String>,
    name: Option<String>,
    unread: u32,
    ephemeral_secs: u32,
    messages: Vec<(ChatMessage, Option<Vec<u8>>, Vec<String>, bool, Option<ExtractedPoll>)>,
}

impl Worker {
    fn new(
        data_dir: PathBuf,
        demo: bool,
        cmd_rx: tokio_mpsc::UnboundedReceiver<BackendCmd>,
        event_tx: std_mpsc::Sender<UiEvent>,
        waker: Waker,
    ) -> Self {
        let (wa_tx, wa_rx) = tokio_mpsc::unbounded_channel();
        let (internal_tx, internal_rx) = tokio_mpsc::unbounded_channel();
        Self {
            data_dir,
            demo,
            archive: None,
            cmd_rx,
            wa_tx,
            wa_rx,
            internal_tx,
            internal_rx,
            event_tx,
            waker,
            client: None,
            bot_handle: None,
            bot_gen: 0,
            me_jid: String::new(),
            me_lid: String::new(),
            me_name: String::new(),
            active_downloads: HashSet::new(),
            auto_sticker_inflight: 0,
            fetched_groups: HashSet::new(),
            fetched_avatars: HashSet::new(),
            avatar_queue: VecDeque::new(),
            avatar_inflight: 0,
            connected: false,
            logged_out: false,
            contacts_syncing: false,
            current_query: String::new(),
            current_filter: ChatFilter::All,
            pair_code_active: false,
            latest_qr_payload: None,
            history_request_chat: None,
            demo_older_batches: 0,
        }
    }

    fn emit(&self, event: UiEvent) {
        let _ = self.event_tx.send(event);
        (self.waker)();
    }

    async fn run(&mut self) {
        let archive_path = self.data_dir.join(if self.demo {
            "demo_archive.db"
        } else {
            "archive.db"
        });
        match Archive::open(&archive_path) {
            Ok(mut db) => {
                if self.demo {
                    let _ = db.seed_demo_data();
                    if let Some(demo_img) = ensure_demo_sample_image(&self.data_dir) {
                        let _ = db.set_media_path("62811100002@s.whatsapp.net", "demo-5", &demo_img);
                    }
                    if let Some(demo_sticker) = ensure_demo_sample_sticker(&self.data_dir) {
                        let _ = db.set_media_path(
                            "62811100001@s.whatsapp.net",
                            "demo-sticker",
                            &demo_sticker,
                        );
                        let _ = db.add_fav_sticker("demo-fav-1", &demo_sticker, now_unix());
                    }
                    if let Some(demo_voice) = crate::audio::ensure_demo_voice_ogg(&self.data_dir) {
                        let _ = db.set_media_path(
                            "62811100001@s.whatsapp.net",
                            "demo-voice",
                            &demo_voice,
                        );
                    }
                    for (jid, fname, bg, fg) in [
                        (
                            "62811100001@s.whatsapp.net",
                            "demo-av-budi.bmp",
                            (22u8, 128u8, 108u8),
                            (245u8, 252u8, 250u8),
                        ),
                        (
                            "120363000099@g.us",
                            "demo-av-grup.bmp",
                            (43u8, 118u8, 224u8),
                            (240u8, 248u8, 255u8),
                        ),
                        (
                            "62811100002@s.whatsapp.net",
                            "demo-av-siti.bmp",
                            (142u8, 86u8, 214u8),
                            (252u8, 246u8, 255u8),
                        ),
                    ] {
                        if let Some(av) = ensure_demo_avatar(&self.data_dir, fname, bg, fg) {
                            let _ = db.set_chat_avatar(jid, &av);
                        }
                    }
                }
                self.me_jid = db.get_meta("me_jid").ok().flatten().unwrap_or_default();
                self.me_lid = db.get_meta("me_lid").ok().flatten().unwrap_or_default();
                self.me_name = db.get_meta("me_name").ok().flatten().unwrap_or_default();
                let appearance = db.load_appearance();
                let favs = db.list_fav_stickers(48).unwrap_or_default();
                self.archive = Some(db);
                self.emit(UiEvent::AppearanceLoaded(appearance));
                self.emit(UiEvent::FavStickersLoaded(favs));
            }
            Err(err) => {
                self.emit(UiEvent::Error(format!("Gagal membuka arsip lokal: {err}")));
                return;
            }
        }

        // Offline-first: immediately load local chats before network connects.
        self.emit_chats_current();

        if self.demo {
            self.connected = true;
            self.me_jid = "me@s.whatsapp.net".into();
            self.me_name = "Mode Demo Offline".into();
            self.emit(UiEvent::LinkChanged(LinkState::Connected {
                me_jid: self.me_jid.clone(),
                me_name: self.me_name.clone(),
            }));
        } else {
            self.start_whatsapp(false).await;
        }

        loop {
            tokio::select! {
                cmd = self.cmd_rx.recv() => {
                    match cmd {
                        Some(BackendCmd::Shutdown) | None => break,
                        Some(cmd) => self.handle_cmd(cmd).await,
                    }
                }
                ev = self.wa_rx.recv() => {
                    if let Some((gen_id, ev)) = ev
                        && gen_id == self.bot_gen
                    {
                        self.handle_wa_event(&ev).await;
                    }
                }
                internal = self.internal_rx.recv() => {
                    if let Some(msg) = internal {
                        self.handle_internal(msg).await;
                    }
                }
            }
        }

        self.stop_whatsapp().await;
    }

    async fn start_whatsapp(&mut self, reset_session: bool) {
        // Always shut down the previous BotHandle cleanly BEFORE touching session.db
        // so Windows releases SQLite file locks before any session reset.
        self.stop_whatsapp().await;
        self.pair_code_active = false;
        self.latest_qr_payload = None;
        self.bot_gen = self.bot_gen.wrapping_add(1);
        let gen_id = self.bot_gen;
        self.emit(UiEvent::LinkChanged(LinkState::Connecting));

        if let Err(err) = std::fs::create_dir_all(&self.data_dir) {
            self.emit(UiEvent::Error(format!(
                "Gagal membuat folder data lokal: {err}"
            )));
            return;
        }

        if reset_session || self.logged_out {
            if let Err(err) = self.clear_session_files().await {
                self.emit(UiEvent::Error(format!(
                    "Gagal mereset sesi lama sebelum membuat QR baru: {err}"
                )));
                return;
            }
            self.logged_out = false;
        }

        let session_path = self.data_dir.join("session.db");
        let store = match SqliteStore::open(&session_path.to_string_lossy()).await {
            Ok(store) => store,
            Err(err) => {
                self.emit(UiEvent::Error(format!("Gagal membuka session store: {err}")));
                return;
            }
        };

        let bridge = WaEventBridge {
            gen_id,
            tx: self.wa_tx.clone(),
        };
        let built = Bot::builder()
            .with_backend(store)
            .with_device_props(
                DevicePropsOverride::new()
                    .with_os("WhatsLite")
                    .with_version(app_version())
                    .with_platform_type(wa::device_props::PlatformType::DESKTOP),
            )
            .with_event_handler(bridge)
            .build()
            .await;

        let bot = match built {
            Ok(bot) => bot,
            Err(err) => {
                self.emit(UiEvent::Error(format!(
                    "Gagal inisialisasi klien WhatsApp: {err}"
                )));
                return;
            }
        };

        let handle = bot.spawn();
        let client = handle.client();
        self.logged_out = false;
        self.client = Some(client);
        self.bot_handle = Some(handle);
    }

    async fn stop_whatsapp(&mut self) {
        self.connected = false;
        self.client = None;
        if let Some(handle) = self.bot_handle.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), handle.shutdown()).await;
        }
    }

    async fn handle_cmd(&mut self, cmd: BackendCmd) {
        match cmd {
            BackendCmd::LoadChats { query, filter } => {
                self.current_query = query;
                self.current_filter = filter;
                self.emit_chats_current();
            }
            BackendCmd::LoadMessages {
                chat_jid,
                before_ts,
                limit,
            } => {
                let limit = limit.clamp(10, 200);
                if let Some(db) = &self.archive {
                    match db.load_messages(&chat_jid, before_ts, limit) {
                        Ok((messages, has_more)) => {
                            self.emit(UiEvent::MessagesLoaded {
                                chat_jid,
                                messages,
                                prepend: before_ts.is_some(),
                                has_more,
                            });
                        }
                        Err(err) => self.emit(UiEvent::Error(format!("Gagal memuat pesan: {err}"))),
                    }
                }
            }
            BackendCmd::LoadMessagesAround {
                chat_jid,
                target_msg_id,
            } => {
                if let Some(db) = &self.archive {
                    match db.load_messages_until_id(&chat_jid, &target_msg_id, 260) {
                        Ok(Some((messages, has_more))) => {
                            self.emit(UiEvent::MessagesLoaded {
                                chat_jid,
                                messages,
                                prepend: false,
                                has_more,
                            });
                        }
                        Ok(None) => {
                            self.emit(UiEvent::QuoteNotFoundInArchive { target_msg_id });
                        }
                        Err(err) => {
                            self.emit(UiEvent::Error(format!("Gagal mencari pesan asli: {err}")));
                        }
                    }
                }
            }
            BackendCmd::RequestOlderHistory { chat_jid } => {
                self.request_older_history(chat_jid).await;
            }
            BackendCmd::SearchMessages { query } => {
                if let Some(db) = &self.archive {
                    match db.search_messages(&query, 50) {
                        Ok(results) => self.emit(UiEvent::SearchResults { query, results }),
                        Err(err) => {
                            self.emit(UiEvent::Error(format!("Pencarian lokal gagal: {err}")))
                        }
                    }
                }
            }
            BackendCmd::SendText {
                chat_jid,
                text,
                reply_to,
                mentions,
            } => {
                let text = text.trim().to_owned();
                if text.is_empty() {
                    return;
                }
                self.send_text(chat_jid, text, reply_to, mentions).await;
            }
            BackendCmd::SendFile {
                chat_jid,
                path,
                caption,
                as_document,
            } => {
                self.send_file(chat_jid, path, caption, as_document).await;
            }
            BackendCmd::SendReaction {
                chat_jid,
                msg_id,
                sender_jid,
                from_me,
                emoji,
            } => {
                self.send_reaction(chat_jid, msg_id, sender_jid, from_me, emoji)
                    .await;
            }
            BackendCmd::EditMessage {
                chat_jid,
                msg_id,
                new_text,
            } => {
                let new_text = new_text.trim().to_owned();
                if !new_text.is_empty() {
                    self.edit_message(chat_jid, msg_id, new_text).await;
                }
            }
            BackendCmd::DeleteMessageForMe {
                chat_jid,
                msg_id,
                sender_jid,
                from_me,
                ts,
            } => {
                self.delete_message_for_me(chat_jid, msg_id, sender_jid, from_me, ts)
                    .await;
            }
            BackendCmd::DeleteMessageForEveryone { chat_jid, msg_id } => {
                self.delete_message_for_everyone(chat_jid, msg_id).await;
            }
            BackendCmd::SendChatState { chat_jid, typing } => {
                if !self.demo
                    && self.connected
                    && let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>())
                {
                    tokio::spawn(async move {
                        let _ = if typing {
                            client.chatstate().send_composing(&jid).await
                        } else {
                            client.chatstate().send_paused(&jid).await
                        };
                    });
                }
            }
            BackendCmd::DownloadMedia {
                chat_jid,
                msg_id,
                open_after,
            } => {
                self.download_media(chat_jid, msg_id, open_after, false, false);
            }
            BackendCmd::AutoDownloadSticker { chat_jid, msg_id } => {
                if self.auto_sticker_inflight < 2 {
                    self.download_media(chat_jid, msg_id, false, false, true);
                }
            }
            BackendCmd::DownloadAndPlayAudio { chat_jid, msg_id } => {
                self.download_media(chat_jid, msg_id, false, true, false);
            }
            BackendCmd::LoadGallery { chat_jid, tab } => {
                if let Some(db) = &self.archive
                    && let Ok(items) = db.list_gallery_items(&chat_jid, tab, 100)
                {
                    self.emit(UiEvent::GalleryLoaded {
                        chat_jid,
                        tab,
                        items,
                    });
                }
            }
            BackendCmd::LoadGroupMembers { chat_jid } => {
                self.load_group_metadata(chat_jid, false);
            }
            BackendCmd::ToggleStar {
                chat_jid,
                msg_id,
                sender_jid,
                from_me,
                starred,
            } => {
                if let Some(db) = &self.archive {
                    let _ = db.set_message_starred(&chat_jid, &msg_id, starred);
                }
                self.emit(UiEvent::MessageStarred {
                    chat_jid: chat_jid.clone(),
                    msg_id: msg_id.clone(),
                    starred,
                });
                if !self.demo
                    && self.connected
                    && let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>())
                {
                    tokio::spawn(async move {
                        if let Ok(id_obj) = MessageId::new(&msg_id) {
                            let sender = if !from_me && jid.is_group() && !sender_jid.is_empty() {
                                sender_jid.parse::<Jid>().ok()
                            } else {
                                None
                            };
                            if let Ok(target) =
                                MessageRef::new(&jid, id_obj, sender.as_ref(), from_me)
                            {
                                let _ = if starred {
                                    client.chat_actions().star_message(&target).await
                                } else {
                                    client.chat_actions().unstar_message(&target).await
                                };
                            }
                        }
                    });
                }
            }
            BackendCmd::LoadStarredMessages => {
                if let Some(db) = &self.archive
                    && let Ok(items) = db.list_starred_messages(100)
                {
                    self.emit(UiEvent::StarredMessagesLoaded(items));
                }
            }
            BackendCmd::ForwardMessage {
                from_chat_jid,
                msg_id,
                to_chat_jid,
            } => {
                self.forward_message(from_chat_jid, msg_id, to_chat_jid)
                    .await;
            }
            BackendCmd::SaveFavSticker { path } => {
                self.save_fav_sticker(&path);
            }
            BackendCmd::RemoveFavSticker { id } => {
                if let Some(db) = &self.archive {
                    if let Ok(Some(old_path)) = db.remove_fav_sticker(&id) {
                        let _ = std::fs::remove_file(old_path);
                    }
                    let favs = db.list_fav_stickers(48).unwrap_or_default();
                    self.emit(UiEvent::FavStickersLoaded(favs));
                }
            }
            BackendCmd::LoadFavStickers => {
                if let Some(db) = &self.archive {
                    let favs = db.list_fav_stickers(48).unwrap_or_default();
                    self.emit(UiEvent::FavStickersLoaded(favs));
                }
            }
            BackendCmd::SendFavSticker { chat_jid, path } => {
                self.send_sticker_file(chat_jid, path).await;
            }
            BackendCmd::VotePoll {
                chat_jid,
                msg_id,
                option_index,
            } => {
                self.vote_poll(chat_jid, msg_id, option_index).await;
            }
            BackendCmd::SetDisappearingTimer { chat_jid, secs } => {
                self.set_disappearing_timer(chat_jid, secs).await;
            }
            BackendCmd::LoadChatInfo { chat_jid } => {
                if let Some(db) = &self.archive {
                    let description = db.chat_description(&chat_jid);
                    let members = if chat_jid.ends_with("@g.us") {
                        db.list_group_members(&chat_jid, "").unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    self.emit(UiEvent::ChatInfoLoaded(ChatInfoDetails {
                        chat_jid: chat_jid.clone(),
                        description,
                        invite_link: None,
                        participant_count: (!members.is_empty()).then_some(members.len() as u32),
                        members,
                    }));
                }
                if chat_jid.ends_with("@g.us") {
                    self.load_group_metadata(chat_jid, true);
                }
            }
            BackendCmd::RequestGroupInviteLink { chat_jid } => {
                if self.demo {
                    self.emit(UiEvent::GroupInviteLinkReady {
                        chat_jid,
                        url: "https://chat.whatsapp.com/DemoInviteLinkWhatsLite".into(),
                    });
                    return;
                }
                let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>()) else {
                    self.emit(UiEvent::Error(
                        "Hubungkan ke WhatsApp untuk mengambil tautan undangan grup.".into(),
                    ));
                    return;
                };
                let tx = self.internal_tx.clone();
                tokio::spawn(async move {
                    let res = client
                        .groups()
                        .get_invite_link(&jid, false)
                        .await
                        .map_err(|e| e.to_string());
                    let _ = tx.send(InternalMsg::InviteLinkFetched {
                        chat_jid,
                        result: res,
                    });
                });
            }
            BackendCmd::FetchAvatar { chat_jid } => {
                self.fetch_avatar(chat_jid);
            }
            BackendCmd::MarkRead { chat_jid } => {
                if let Some(db) = &self.archive {
                    let _ = db.mark_chat_read(&chat_jid);
                }
                self.emit_chats_current();
                if !self.demo
                    && self.connected
                    && let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>())
                {
                    // Mark latest unread incoming message read if available.
                    let latest_incoming = self
                        .archive
                        .as_ref()
                        .and_then(|db| db.load_messages(&chat_jid, None, 10).ok())
                        .and_then(|(msgs, _)| {
                            msgs.into_iter().rev().find(|m| !m.from_me)
                        });
                    if let Some(msg) = latest_incoming {
                        let sender = if jid.is_group() {
                            msg.sender_jid.parse::<Jid>().ok()
                        } else {
                            None
                        };
                        let msg_id = msg.id;
                        tokio::spawn(async move {
                            let _ = client
                                .mark_as_read(&jid, sender.as_ref(), &[msg_id.as_str()])
                                .await;
                        });
                    }
                }
            }
            BackendCmd::SetChatPin { chat_jid, pinned } => {
                if let Some(db) = &self.archive {
                    let _ = db.set_chat_pin(&chat_jid, pinned);
                }
                self.emit_chats_current();
                if !self.demo
                    && self.connected
                    && let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>())
                {
                    tokio::spawn(async move {
                        let _ = if pinned {
                            client.chat_actions().pin_chat(&jid).await
                        } else {
                            client.chat_actions().unpin_chat(&jid).await
                        };
                    });
                }
            }
            BackendCmd::SetChatArchive { chat_jid, archived } => {
                if let Some(db) = &self.archive {
                    let _ = db.set_chat_archive(&chat_jid, archived);
                }
                self.emit_chats_current();
                if !self.demo
                    && self.connected
                    && let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>())
                {
                    tokio::spawn(async move {
                        let _ = if archived {
                            client.chat_actions().archive_chat(&jid, None).await
                        } else {
                            client.chat_actions().unarchive_chat(&jid, None).await
                        };
                    });
                }
            }
            BackendCmd::SetChatMute { chat_jid, muted } => {
                if let Some(db) = &self.archive {
                    let _ = db.set_chat_mute(&chat_jid, muted);
                }
                self.emit_chats_current();
                if !self.demo
                    && self.connected
                    && let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>())
                {
                    tokio::spawn(async move {
                        let _ = if muted {
                            client.chat_actions().mute_chat(&jid).await
                        } else {
                            client.chat_actions().unmute_chat(&jid).await
                        };
                    });
                }
            }
            BackendCmd::SetChatUnread { chat_jid, unread } => {
                if let Some(db) = &self.archive {
                    let _ = db.set_chat_unread(&chat_jid, unread);
                }
                self.emit_chats_current();
                if !self.demo
                    && self.connected
                    && let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>())
                {
                    tokio::spawn(async move {
                        let _ = client
                            .chat_actions()
                            .mark_chat_as_read(&jid, !unread, None)
                            .await;
                    });
                }
            }
            BackendCmd::StartChatByPhone { phone } => {
                let Some(jid) = normalize_phone_to_jid(&phone) else {
                    self.emit(UiEvent::Error(
                        "Nomor tidak valid. Contoh: 081234567890 atau +6281234567890.".into(),
                    ));
                    return;
                };
                if let Some(db) = &self.archive {
                    let _ = db.ensure_chat_exists(&jid, "");
                }
                self.current_filter = ChatFilter::All;
                self.current_query.clear();
                self.emit_chats_current();
                self.emit(UiEvent::OpenChatRequested(jid));
            }
            BackendCmd::OpenDeepLink {
                phone,
                prefill_text,
            } => {
                let Some(jid) = normalize_phone_to_jid(&phone) else {
                    self.emit(UiEvent::Error(
                        "Tautan WhatsApp tidak berisi nomor telepon yang valid.".into(),
                    ));
                    return;
                };
                if let Some(db) = &self.archive {
                    let _ = db.ensure_chat_exists(&jid, "");
                }
                self.current_filter = ChatFilter::All;
                self.current_query.clear();
                self.emit_chats_current();
                self.emit(UiEvent::OpenChatWithDraft {
                    chat_jid: jid,
                    prefill_text,
                });
            }
            BackendCmd::OpenSelfChat => {
                let self_jid = if self.demo {
                    "62811100003@s.whatsapp.net".to_owned()
                } else if !self.me_jid.is_empty() {
                    self.canonical_jid(&self.me_jid)
                } else {
                    self.emit(UiEvent::Error(
                        "Tautkan WhatsApp terlebih dahulu untuk membuka Pesan ke Diri Sendiri."
                            .into(),
                    ));
                    return;
                };
                if let Some(db) = &self.archive {
                    let label = if self.demo {
                        "Catatan Pribadi"
                    } else {
                        "Catatan Saya (Anda)"
                    };
                    let _ = db.ensure_chat_exists(&self_jid, label);
                }
                self.current_filter = ChatFilter::All;
                self.current_query.clear();
                self.emit_chats_current();
                self.emit(UiEvent::OpenChatRequested(self_jid));
            }
            BackendCmd::SaveAppearance(cfg) => {
                if let Some(db) = &self.archive {
                    let _ = db.save_appearance(&cfg);
                }
            }
            BackendCmd::InspectStorage => {
                let dir = self.data_dir.clone();
                let tx = self.internal_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let stats = scan_storage_stats(&dir);
                    let _ = tx.send(InternalMsg::StorageInspected(stats));
                });
            }
            BackendCmd::ClearCache(scope) => {
                let dir = self.data_dir.clone();
                let tx = self.internal_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let freed_bytes = clear_cache_dirs(&dir, scope);
                    let stats = scan_storage_stats(&dir);
                    let _ = tx.send(InternalMsg::CacheCleared {
                        scope,
                        freed_bytes,
                        stats,
                    });
                });
            }
            BackendCmd::TrimMemory => {
                if let Some(db) = &self.archive {
                    db.shrink_memory();
                }
            }
            BackendCmd::ReconnectIfNeeded => {
                if !self.demo && !self.connected && !self.logged_out {
                    self.emit(UiEvent::StatusNotice(
                        "Menghubungkan ulang setelah perangkat bangun...".into(),
                    ));
                    self.start_whatsapp(false).await;
                }
            }
            BackendCmd::PairWithPhone { phone } => {
                if self.demo {
                    self.emit(UiEvent::StatusNotice(
                        "Tautan kode 8 digit tidak aktif di mode demo.".into(),
                    ));
                    return;
                }
                let Some(digits) = normalize_phone_digits(&phone) else {
                    self.emit(UiEvent::Error(
                        "Masukkan nomor HP yang valid (contoh: 081234567890 atau 6281234567890)."
                            .into(),
                    ));
                    return;
                };
                let Some(client) = self.client.clone() else {
                    self.emit(UiEvent::Error(
                        "Belum terhubung ke server WhatsApp. Klik 'Muat Ulang QR' dulu.".into(),
                    ));
                    return;
                };
                self.emit(UiEvent::StatusNotice(
                    "Meminta kode tautan 8 digit dari WhatsApp...".into(),
                ));
                let tx = self.internal_tx.clone();
                tokio::spawn(async move {
                    // Cancel any previously active pair code so re-requesting with a new number succeeds.
                    let _ = client.cancel_pair_code().await;
                    let res = client
                        .pair_with_code(PairCodeOptions {
                            phone_number: digits,
                            ..Default::default()
                        })
                        .await
                        .map_err(|e| {
                            let s = e.to_string();
                            if s.contains("400") || s.to_ascii_lowercase().contains("throttl") {
                                "WhatsApp membatasi sementara permintaan kode untuk nomor ini (rate-limit). Tunggu sebentar atau pakai QR.".to_owned()
                            } else {
                                s
                            }
                        });
                    let _ = tx.send(InternalMsg::PairCode(res));
                });
            }
            BackendCmd::CancelPairCode => {
                self.pair_code_active = false;
                if let Some(client) = self.client.clone() {
                    tokio::spawn(async move {
                        let _ = client.cancel_pair_code().await;
                    });
                }
                if let Some(qr) = self.latest_qr_payload.clone() {
                    self.emit(UiEvent::LinkChanged(LinkState::QrCode(qr)));
                } else if !self.demo && !self.connected {
                    self.start_whatsapp(false).await;
                }
            }
            BackendCmd::Relink { reset_session } => {
                if !self.demo {
                    self.start_whatsapp(reset_session).await;
                }
            }
            BackendCmd::Logout => {
                if self.demo {
                    self.emit(UiEvent::StatusNotice(
                        "Mode demo: keluar dari jendela untuk menutup.".into(),
                    ));
                    return;
                }
                if let Some(client) = self.client.clone() {
                    let _ = tokio::time::timeout(Duration::from_secs(10), client.logout()).await;
                }
                self.stop_whatsapp().await;
                self.logged_out = true;
                let _ = self.clear_session_files().await;
                self.emit(UiEvent::LinkChanged(LinkState::LoggedOut));
            }
            BackendCmd::Shutdown => {}
        }
    }

    async fn handle_wa_event(&mut self, event: &wa_events::Event) {
        use wa_events::Event as E;
        match event {
            E::PairingQrCode(qr) => {
                let payload = format!("{NATIVE_CAMERA_DEEP_LINK_PREFIX}{}", qr.code);
                self.latest_qr_payload = Some(payload.clone());
                // Never let background 20s QR rotations wipe out an active 8-digit pairing code!
                if !self.pair_code_active {
                    self.emit(UiEvent::LinkChanged(LinkState::QrCode(payload)));
                }
            }
            E::PairingCode(code) => {
                self.pair_code_active = true;
                self.emit(UiEvent::LinkChanged(LinkState::PairingCode(
                    code.code.clone(),
                )));
            }
            E::PairingCodeError(err) => {
                self.pair_code_active = false;
                self.emit(UiEvent::Error(format!(
                    "Gagal menautkan nomor telepon: {}",
                    err.error
                )));
            }
            E::PairingQrCodesExhausted(ex) => {
                if ex.disconnected && !self.pair_code_active {
                    let _ = self.internal_tx.send(InternalMsg::NeedRelink {
                        gen_id: self.bot_gen,
                        reset_session: false,
                    });
                }
            }
            E::PairSuccess(pair) => {
                self.pair_code_active = false;
                self.latest_qr_payload = None;
                self.me_jid = pair.id.to_non_ad_string();
                if let Some(db) = &self.archive {
                    let _ = db.set_meta("me_jid", &self.me_jid);
                }
                self.emit(UiEvent::LinkChanged(LinkState::Connecting));
            }
            E::Connected(_) => {
                self.connected = true;
                self.logged_out = false;
                self.pair_code_active = false;
                self.latest_qr_payload = None;
                if let Some(client) = &self.client {
                    if let Some(pn) = client.pn() {
                        self.me_jid = pn.to_non_ad_string();
                    }
                    if let Some(lid) = client.lid() {
                        self.me_lid = lid.to_non_ad_string();
                    }
                    let push = client.push_name();
                    if !push.is_empty() {
                        self.me_name = push;
                    }
                }
                if let Some(db) = &self.archive {
                    if !self.me_jid.is_empty() {
                        let _ = db.set_meta("me_jid", &self.me_jid);
                    }
                    if !self.me_lid.is_empty() {
                        let _ = db.set_meta("me_lid", &self.me_lid);
                        if !self.me_jid.is_empty() {
                            let _ = db.upsert_lid_pair(&self.me_lid, &self.me_jid);
                        }
                    }
                    if !self.me_name.is_empty() {
                        let _ = db.set_meta("me_name", &self.me_name);
                    }
                }
                self.emit(UiEvent::LinkChanged(LinkState::Connected {
                    me_jid: self.me_jid.clone(),
                    me_name: if self.me_name.is_empty() {
                        short_jid(&self.me_jid)
                    } else {
                        self.me_name.clone()
                    },
                }));
                self.emit_chats("");
                self.sync_phone_contacts();
                self.resolve_unnamed_groups();
                self.drain_avatar_queue();
            }
            E::Disconnected(disc) => {
                self.connected = false;
                self.emit(UiEvent::LinkChanged(LinkState::Disconnected(
                    disc.reason.to_string(),
                )));
            }
            E::ConnectFailure(failure) => {
                self.connected = false;
                if failure.reason.is_logged_out() {
                    self.logged_out = true;
                    self.stop_whatsapp().await;
                    let _ = self.clear_session_files().await;
                    self.emit(UiEvent::LinkChanged(LinkState::LoggedOut));
                    self.emit(UiEvent::Error(
                        "Sesi WhatsApp telah dicabut dari HP. Klik 'Tautkan QR' untuk menautkan ulang."
                            .into(),
                    ));
                } else {
                    let detail = failure
                        .message
                        .as_deref()
                        .map(|m| format!(": {m}"))
                        .unwrap_or_default();
                    let msg = format!("Koneksi WhatsApp gagal ({:?}){detail}", failure.reason);
                    self.emit(UiEvent::LinkChanged(LinkState::Disconnected(msg.clone())));
                    self.emit(UiEvent::Error(msg));
                }
            }
            E::StreamReplaced(_) => {
                self.connected = false;
                let msg = "Sesi WhatsApp digantikan oleh koneksi lain.".to_owned();
                self.emit(UiEvent::LinkChanged(LinkState::Disconnected(msg.clone())));
                self.emit(UiEvent::Error(msg));
            }
            E::LoggedOut(_) => {
                self.connected = false;
                self.logged_out = true;
                self.stop_whatsapp().await;
                let _ = self.clear_session_files().await;
                self.emit(UiEvent::LinkChanged(LinkState::LoggedOut));
                self.emit(UiEvent::Error(
                    "Perangkat terputus (Logged Out). Klik 'Tautkan QR' untuk menautkan ulang."
                        .into(),
                ));
            }
            E::TemporaryBan(ban) => {
                self.connected = false;
                self.emit(UiEvent::Error(format!(
                    "Akun diblokir sementara oleh WhatsApp ({:?}).",
                    ban.code
                )));
            }
            E::ClientOutdated(_) => {
                self.emit(UiEvent::Error(
                    "Versi protokol WhatsApp ditolak server. Perbarui dependensi whatsapp-rust."
                        .into(),
                ));
            }
            E::Messages(batch) => {
                for inbound in batch.messages.iter() {
                    self.ingest_live(&inbound.message, &inbound.info);
                }
                self.emit_chats("");
            }
            E::ServerAck(ack) => {
                if ack.class.as_deref() == Some("message")
                    && ack.error.is_none()
                    && !ack.id.is_empty()
                    && let Some(db) = &self.archive
                    && let Ok(Some(chat_jid)) =
                        db.update_message_status_by_id(&ack.id, MessageStatus::Sent)
                {
                    self.emit(UiEvent::MessageStatusUpdated {
                        chat_jid,
                        msg_ids: vec![ack.id.clone()],
                        status: MessageStatus::Sent,
                    });
                }
            }
            E::Receipt(receipt) => {
                let chat_jid = self.canonical_jid(&receipt.source.chat.to_non_ad_string());
                match receipt.r#type {
                    ReceiptType::ReadSelf => {
                        if let Some(db) = &self.archive {
                            let _ = db.mark_chat_read(&chat_jid);
                        }
                        self.emit_chats("");
                    }
                    ReceiptType::Delivered | ReceiptType::Read | ReceiptType::Played => {
                        let status = match receipt.r#type {
                            ReceiptType::Delivered => MessageStatus::Delivered,
                            ReceiptType::Read | ReceiptType::Played => MessageStatus::Read,
                            _ => MessageStatus::Sent,
                        };
                        let ids: Vec<String> = receipt
                            .message_ids
                            .iter()
                            .map(|id| id.as_str().to_owned())
                            .collect();
                        if !ids.is_empty()
                            && let Some(db) = &self.archive
                            && let Ok(changed) = db.update_message_status(&chat_jid, &ids, status)
                            && !changed.is_empty()
                        {
                            self.emit(UiEvent::MessageStatusUpdated {
                                chat_jid,
                                msg_ids: changed,
                                status,
                            });
                        }
                    }
                    _ => {}
                }
            }
            E::ChatPresence(cp) => {
                if cp.source.is_from_me {
                    return;
                }
                let chat_jid = self.canonical_jid(&cp.source.chat.to_non_ad_string());
                if chat_jid == "status@broadcast" || chat_jid.ends_with("@newsletter") {
                    return;
                }
                let activity = match cp.state {
                    ChatActivity::Typing => TypingActivity::Typing,
                    ChatActivity::RecordingAudio => TypingActivity::Recording,
                    _ => TypingActivity::Idle,
                };
                let actor = if chat_jid.ends_with("@g.us") {
                    let sender_jid = self.canonical_jid(&cp.source.sender.to_non_ad_string());
                    let name = self
                        .archive
                        .as_ref()
                        .and_then(|db| db.contact_name(&sender_jid))
                        .unwrap_or_else(|| short_jid(&sender_jid));
                    Some(name)
                } else {
                    None
                };
                self.emit(UiEvent::ChatTyping {
                    chat_jid,
                    actor,
                    activity,
                });
            }
            E::DeleteMessageForMeUpdate(upd) => {
                let chat_jid = self.canonical_jid(&upd.chat_jid.to_non_ad_string());
                if let Some(db) = &self.archive
                    && db
                        .delete_message_local(&chat_jid, &upd.message_id)
                        .unwrap_or(false)
                {
                    self.emit(UiEvent::MessageDeletedLocal {
                        chat_jid,
                        msg_id: upd.message_id.clone(),
                    });
                    self.emit_chats_current();
                }
            }
            E::PinUpdate(upd) => {
                let chat_jid = self.canonical_jid(&upd.jid.to_non_ad_string());
                let pinned = upd.action.pinned.unwrap_or(false);
                if let Some(db) = &self.archive {
                    let _ = db.set_chat_pin(&chat_jid, pinned);
                }
                self.emit_chats_current();
            }
            E::ArchiveUpdate(upd) => {
                let chat_jid = self.canonical_jid(&upd.jid.to_non_ad_string());
                let archived = upd.action.archived.unwrap_or(false);
                if let Some(db) = &self.archive {
                    let _ = db.set_chat_archive(&chat_jid, archived);
                }
                self.emit_chats_current();
            }
            E::MuteUpdate(upd) => {
                let chat_jid = self.canonical_jid(&upd.jid.to_non_ad_string());
                let muted = upd.action.muted.unwrap_or(false);
                if let Some(db) = &self.archive {
                    let _ = db.set_chat_mute(&chat_jid, muted);
                }
                self.emit_chats_current();
            }
            E::MarkChatAsReadUpdate(upd) => {
                let chat_jid = self.canonical_jid(&upd.jid.to_non_ad_string());
                let is_read = upd.action.read.unwrap_or(true);
                if let Some(db) = &self.archive {
                    let _ = db.set_chat_unread(&chat_jid, !is_read);
                }
                self.emit_chats_current();
            }
            E::StarUpdate(upd) => {
                let chat_jid = self.canonical_jid(&upd.chat_jid.to_non_ad_string());
                let starred = upd.action.starred.unwrap_or(false);
                if let Some(db) = &self.archive
                    && db
                        .set_message_starred(&chat_jid, &upd.message_id, starred)
                        .unwrap_or(false)
                {
                    self.emit(UiEvent::MessageStarred {
                        chat_jid,
                        msg_id: upd.message_id.clone(),
                        starred,
                    });
                }
            }
            E::GroupUpdate(upd) => {
                let chat_jid = self.canonical_jid(&upd.group_jid.to_non_ad_string());
                if let GroupNotificationAction::Ephemeral { expiration, .. } = &*upd.action {
                    if let Some(db) = &self.archive {
                        let _ = db.set_chat_ephemeral(&chat_jid, *expiration);
                    }
                    self.emit_chats_current();
                }
            }
            E::DisappearingModeChanged(upd) => {
                let chat_jid = self.canonical_jid(&upd.from.to_non_ad_string());
                if let Some(db) = &self.archive {
                    let _ = db.set_chat_ephemeral(&chat_jid, upd.duration);
                }
                self.emit_chats_current();
            }
            E::HistorySync(lazy) => {
                let compressed = lazy.compressed_bytes().clone();
                let thumbs_dir = self.data_dir.join("thumbs");
                let tx = self.internal_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let res = parse_history_chunk(&compressed, &thumbs_dir);
                    let _ = tx.send(InternalMsg::HistoryParsed(res));
                });
            }
            E::ContactUpdate(update) => {
                if let Some(db) = &self.archive {
                    if let (Some(lid), Some(pn)) = (&update.action.lid_jid, &update.action.pn_jid) {
                        let _ = db.upsert_lid_pair(
                            &strip_device_suffix(lid),
                            &strip_device_suffix(pn),
                        );
                    }
                    let raw_jid = strip_device_suffix(&update.jid.to_non_ad_string());
                    if raw_jid.ends_with("@lid")
                        && let Some(pn) = &update.action.pn_jid
                    {
                        let _ = db.upsert_lid_pair(&raw_jid, &strip_device_suffix(pn));
                    } else if raw_jid.ends_with("@s.whatsapp.net")
                        && let Some(lid) = &update.action.lid_jid
                    {
                        let _ = db.upsert_lid_pair(&strip_device_suffix(lid), &raw_jid);
                    }
                    let jid = self.canonical_jid(&raw_jid);
                    let name = update
                        .action
                        .full_name
                        .as_deref()
                        .filter(|s| !is_placeholder_phone_name(s))
                        .or_else(|| {
                            update
                                .action
                                .first_name
                                .as_deref()
                                .filter(|s| !is_placeholder_phone_name(s))
                        })
                        .unwrap_or("");
                    if !name.is_empty() {
                        let _ = db.upsert_saved_contact(&jid, name);
                    }
                }
                self.emit_chats("");
                self.emit(UiEvent::ContactsUpdated);
            }
            E::ContactRemoved(removed) => {
                let jid = self.canonical_jid(&removed.jid.to_non_ad_string());
                if let Some(db) = &self.archive {
                    let _ = db.clear_saved_contact(&jid);
                }
                self.emit_chats("");
                self.emit(UiEvent::ContactsUpdated);
            }
            E::OfflineSyncCompleted(_) => {
                if let Some(db) = &self.archive {
                    db.shrink_memory();
                }
                self.emit_chats("");
                self.emit(UiEvent::TrimMemoryHint);
            }
            _ => {}
        }
    }

    async fn handle_internal(&mut self, msg: InternalMsg) {
        match msg {
            InternalMsg::Downloaded {
                chat_jid,
                msg_id,
                open_after,
                play_after,
                silent,
                result,
            } => {
                self.active_downloads
                    .remove(&(chat_jid.clone(), msg_id.clone()));
                if silent {
                    self.auto_sticker_inflight = self.auto_sticker_inflight.saturating_sub(1);
                }
                match result {
                    Ok(path) => {
                        if let Some(db) = &self.archive {
                            let _ = db.set_media_path(&chat_jid, &msg_id, &path);
                        }
                        if play_after {
                            self.emit(UiEvent::AudioReadyToPlay {
                                chat_jid,
                                msg_id,
                                path,
                            });
                        } else {
                            self.emit(UiEvent::MediaReady {
                                chat_jid,
                                msg_id,
                                path,
                                open_after,
                            });
                        }
                    }
                    Err(err) => {
                        if !silent {
                            self.emit(UiEvent::Error(format!("Gagal mengunduh lampiran: {err}")));
                        }
                    }
                }
            }
            InternalMsg::Edited {
                chat_jid,
                msg_id,
                new_text,
                result,
            } => match result {
                Ok(()) => {
                    if let Some(db) = &self.archive {
                        let _ = db.edit_message(&chat_jid, &msg_id, &new_text);
                    }
                    self.emit(UiEvent::MessageEdited {
                        chat_jid,
                        msg_id,
                        new_body: new_text,
                    });
                    self.emit_chats("");
                }
                Err(err) => self.emit(UiEvent::Error(format!("Gagal mengedit pesan: {err}"))),
            },
            InternalMsg::Revoked {
                chat_jid,
                msg_id,
                result,
            } => match result {
                Ok(()) => {
                    if let Some(db) = &self.archive {
                        let _ = db.revoke_message(&chat_jid, &msg_id);
                    }
                    self.emit(UiEvent::MessageRevoked { chat_jid, msg_id });
                    self.emit_chats("");
                }
                Err(err) => self.emit(UiEvent::Error(format!(
                    "Gagal menghapus pesan untuk semua: {err}"
                ))),
            },
            InternalMsg::DeletedForMe {
                chat_jid,
                msg_id,
                result,
            } => match result {
                Ok(()) => {
                    if let Some(db) = &self.archive {
                        let _ = db.delete_message_local(&chat_jid, &msg_id);
                    }
                    self.emit(UiEvent::MessageDeletedLocal { chat_jid, msg_id });
                    self.emit_chats("");
                }
                Err(err) => self.emit(UiEvent::Error(format!(
                    "Gagal menghapus pesan untuk saya: {err}"
                ))),
            },
            InternalMsg::SentFile { chat_jid, result } => match result {
                Ok(message) => {
                    if let Some(db) = &self.archive {
                        let _ = db.upsert_message(&message, None, false);
                    }
                    let chat_name = self
                        .archive
                        .as_ref()
                        .map(|db| db.chat_name(&chat_jid))
                        .unwrap_or_else(|| short_jid(&chat_jid));
                    self.emit(UiEvent::MessageIncoming {
                        chat_jid,
                        chat_name,
                        message,
                        notify: false,
                    });
                    self.emit_chats("");
                }
                Err(err) => self.emit(UiEvent::Error(format!("Gagal mengirim file: {err}"))),
            },
            InternalMsg::PairCode(res) => match res {
                Ok(code) => {
                    self.pair_code_active = true;
                    self.emit(UiEvent::LinkChanged(LinkState::PairingCode(code)));
                    self.emit(UiEvent::StatusNotice(
                        "Kode 8 digit siap! Buka WhatsApp HP → Perangkat Tertaut → Tautkan dengan nomor telepon.".into(),
                    ));
                }
                Err(err) => {
                    self.pair_code_active = false;
                    self.emit(UiEvent::Error(format!("Gagal meminta kode 8 digit: {err}")));
                }
            },
            InternalMsg::HistoryParsed(Ok(parsed)) => {
                let me_jid = self.me_jid.clone();
                let me_lid = self.me_lid.clone();
                let mut total_msgs: usize = 0;
                let mut matched_requested_chat: Option<String> = None;
                let requested = self.history_request_chat.clone();
                if let Some(db) = &mut self.archive {
                    let _ = db.in_transaction(|tx| {
                        for (lid, pn) in &parsed.lids {
                            let _ = tx.upsert_lid_pair(lid, pn);
                        }
                        for chat in &parsed.chats {
                            if let (Some(lid), Some(pn)) = (&chat.lid_jid, &chat.pn_jid) {
                                let _ = tx.upsert_lid_pair(lid, pn);
                            } else if chat.jid.ends_with("@lid")
                                && let Some(pn) = &chat.pn_jid
                            {
                                let _ = tx.upsert_lid_pair(&chat.jid, pn);
                            } else if chat.jid.ends_with("@s.whatsapp.net")
                                && let Some(lid) = &chat.lid_jid
                            {
                                let _ = tx.upsert_lid_pair(lid, &chat.jid);
                            }
                        }
                        for (jid, name) in &parsed.push_names {
                            let canonical = tx.resolve_lid(jid).unwrap_or_else(|| jid.clone());
                            let _ = tx.upsert_push_name(&canonical, name);
                        }
                        let me_refs: Vec<&str> = [me_jid.as_str(), me_lid.as_str()]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect();
                        for chat in &parsed.chats {
                            let chat_jid = tx
                                .resolve_lid(&chat.jid)
                                .unwrap_or_else(|| chat.jid.clone());
                            if requested.as_deref() == Some(chat_jid.as_str()) {
                                matched_requested_chat = Some(chat_jid.clone());
                            }
                            let is_group = chat_jid.ends_with("@g.us");
                            if let Some(name) = &chat.name {
                                // HistorySync Conversation.name is only a fallback label (and may be a masked
                                // placeholder like "+62∙∙∙∙∙∙∙∙24"); never let it overwrite saved_name!
                                if !is_group && !is_placeholder_phone_name(name) {
                                    let _ = tx.upsert_push_name(&chat_jid, name);
                                }
                                let _ = tx.upsert_chat(&ChatSummary {
                                    jid: chat_jid.clone(),
                                    name: name.clone(),
                                    is_group,
                                    last_ts: 0,
                                    last_preview: String::new(),
                                    unread: chat.unread,
                                    pinned: false,
                                    archived: false,
                                    muted: false,
                                    ephemeral_secs: chat.ephemeral_secs,
                                    unread_mentions: 0,
                                    avatar_path: None,
                                });
                            } else if chat.ephemeral_secs > 0 {
                                let _ = tx.set_chat_ephemeral(&chat_jid, chat.ephemeral_secs);
                            }
                            total_msgs = total_msgs.saturating_add(chat.messages.len());
                            for (msg, raw, mentioned_jids, mention_all, poll_opt) in &chat.messages {
                                let mut m = msg.clone();
                                m.chat_jid = chat_jid.clone();
                                if let Some(resolved_sender) = tx.resolve_lid(&m.sender_jid) {
                                    m.sender_jid = strip_device_suffix(&resolved_sender);
                                }
                                if !mentioned_jids.is_empty() {
                                    m.body = tx.resolve_mention_text(&m.body, mentioned_jids, &me_refs);
                                }
                                m.mentions_me = is_group
                                    && !m.from_me
                                    && (*mention_all
                                        || mentions_target_me(tx, mentioned_jids, &me_refs));
                                if !m.from_me {
                                    if let Some(contact) = tx.contact_name(&m.sender_jid) {
                                        m.sender_name = contact;
                                    } else if is_group && m.sender_jid == m.chat_jid {
                                        m.sender_name = "Anggota".into();
                                    } else if m.sender_name.is_empty() {
                                        m.sender_name = short_jid(&m.sender_jid);
                                    }
                                }
                                if let Some(ep) = poll_opt {
                                    let creator = if m.from_me {
                                        me_jid.clone()
                                    } else {
                                        m.sender_jid.clone()
                                    };
                                    let _ = tx.upsert_poll(
                                        &chat_jid,
                                        &m.id,
                                        &creator,
                                        ep.secret.as_deref(),
                                        &ep.question,
                                        ep.selectable,
                                        &ep.options,
                                    );
                                }
                                let _ = tx.upsert_message(&m, raw.as_deref(), false);
                            }
                        }
                        Ok(())
                    });
                    db.shrink_memory();
                }
                if matched_requested_chat.is_some() {
                    self.history_request_chat = None;
                }
                self.emit_chats_current();
                self.emit(UiEvent::ContactsUpdated);
                self.emit(UiEvent::HistorySynced {
                    chat_jid: matched_requested_chat,
                    added_messages: total_msgs,
                });
                self.resolve_unnamed_groups();
                self.emit(UiEvent::TrimMemoryHint);
            }
            InternalMsg::HistoryParsed(Err(err)) => {
                log::warn!("history chunk gagal diparsing: {err}");
            }
            InternalMsg::GroupNameResolved { chat_jid, subject } => {
                if let Some(db) = &self.archive {
                    let _ = db.set_chat_name(&chat_jid, &subject);
                }
                self.emit_chats("");
            }
            InternalMsg::GroupMetadataLoaded {
                chat_jid,
                subject,
                description,
                participant_count,
                ephemeral_secs,
                lids,
                members,
                emit_info,
            } => {
                if let Some(db) = &self.archive {
                    for (l, p) in &lids {
                        let _ = db.upsert_lid_pair(l, p);
                    }
                    if let Some(subj) = &subject {
                        let _ = db.set_chat_name(&chat_jid, subj);
                    }
                    if let Some(desc) = &description {
                        let _ = db.set_chat_description(&chat_jid, desc);
                    }
                    if let Some(secs) = ephemeral_secs {
                        let _ = db.set_chat_ephemeral(&chat_jid, secs);
                    }
                    let _ = db.upsert_group_members_with_roles(&chat_jid, &members);
                    if let Ok(list) = db.list_group_members(&chat_jid, &self.me_jid) {
                        self.emit(UiEvent::GroupMembersLoaded {
                            chat_jid: chat_jid.clone(),
                            members: list,
                        });
                    }
                    if emit_info {
                        let full_members = db.list_group_members(&chat_jid, "").unwrap_or_default();
                        let desc = description.unwrap_or_else(|| db.chat_description(&chat_jid));
                        self.emit(UiEvent::ChatInfoLoaded(ChatInfoDetails {
                            chat_jid: chat_jid.clone(),
                            description: desc,
                            invite_link: None,
                            participant_count: participant_count
                                .or_else(|| (!full_members.is_empty()).then_some(full_members.len() as u32)),
                            members: full_members,
                        }));
                    }
                }
                self.emit_chats_current();
            }
            InternalMsg::AvatarFetched { chat_jid, result } => {
                self.avatar_inflight = self.avatar_inflight.saturating_sub(1);
                if let Some(path) = result {
                    if let Some(db) = &self.archive {
                        let _ = db.set_chat_avatar(&chat_jid, &path);
                    }
                    self.emit(UiEvent::AvatarReady { chat_jid, path });
                    self.emit_chats_current();
                }
                self.drain_avatar_queue();
            }
            InternalMsg::PollVoteDecrypted {
                chat_jid,
                poll_msg_id,
                voter_jid,
                choices,
                ts,
            } => {
                if let Some(db) = &self.archive {
                    let _ = db.save_poll_vote(&chat_jid, &poll_msg_id, &voter_jid, &choices, ts);
                    if let Some(poll) = db.load_poll_data(&chat_jid, &poll_msg_id, &self.me_jid) {
                        self.emit(UiEvent::PollUpdated {
                            chat_jid,
                            msg_id: poll_msg_id,
                            poll,
                        });
                    }
                }
            }
            InternalMsg::PollVoted {
                chat_jid,
                msg_id,
                choices,
                result,
            } => match result {
                Ok(()) => {
                    if let Some(db) = &self.archive {
                        let voter = if self.me_jid.is_empty() {
                            "me".to_owned()
                        } else {
                            self.me_jid.clone()
                        };
                        let _ = db.save_poll_vote(&chat_jid, &msg_id, &voter, &choices, now_unix());
                        if let Some(poll) = db.load_poll_data(&chat_jid, &msg_id, &self.me_jid) {
                            self.emit(UiEvent::PollUpdated {
                                chat_jid,
                                msg_id,
                                poll,
                            });
                        }
                    }
                }
                Err(err) => self.emit(UiEvent::Error(format!("Gagal mengirim suara polling: {err}"))),
            },
            InternalMsg::DisappearingTimerSet {
                chat_jid,
                secs,
                result,
            } => match result {
                Ok(()) => {
                    if let Some(db) = &self.archive {
                        let _ = db.set_chat_ephemeral(&chat_jid, secs);
                    }
                    self.emit_chats_current();
                    let label = if secs == 0 {
                        "Pesan sementara dimatikan.".to_owned()
                    } else {
                        format!("Pesan sementara diatur ke {}.", format_ephemeral_duration(secs))
                    };
                    self.emit(UiEvent::StatusNotice(label));
                }
                Err(err) => self.emit(UiEvent::Error(format!(
                    "Gagal mengubah timer pesan sementara: {err}"
                ))),
            },
            InternalMsg::InviteLinkFetched { chat_jid, result } => match result {
                Ok(url) => self.emit(UiEvent::GroupInviteLinkReady { chat_jid, url }),
                Err(err) => self.emit(UiEvent::Error(format!(
                    "Gagal mengambil tautan undangan grup: {err}"
                ))),
            },
            InternalMsg::ContactsSynced(complete) => {
                self.contacts_syncing = false;
                if complete
                    && let Some(db) = &self.archive
                {
                    let _ = db.set_meta("contacts_synced_v2", "complete");
                }
                if let Some(db) = &self.archive {
                    db.shrink_memory();
                }
                self.emit_chats("");
                self.emit(UiEvent::ContactsUpdated);
                self.emit(UiEvent::TrimMemoryHint);
            }
            InternalMsg::StorageInspected(stats) => {
                self.emit(UiEvent::StorageStatsLoaded(stats));
            }
            InternalMsg::CacheCleared {
                scope,
                freed_bytes,
                stats,
            } => {
                if let Some(db) = &self.archive {
                    match scope {
                        CacheClearScope::Media => {
                            let _ = db.clear_cached_media_paths();
                        }
                        CacheClearScope::Avatars => {
                            let _ = db.clear_cached_avatar_paths();
                            self.fetched_avatars.clear();
                            self.avatar_queue.clear();
                        }
                        CacheClearScope::AllCache => {
                            let _ = db.clear_cached_media_paths();
                            let _ = db.clear_cached_avatar_paths();
                            self.fetched_avatars.clear();
                            self.avatar_queue.clear();
                        }
                    }
                    db.checkpoint_and_shrink();
                }
                self.emit(UiEvent::StorageStatsLoaded(stats));
                self.emit_chats_current();
                self.emit(UiEvent::TrimMemoryHint);
                let label = match scope {
                    CacheClearScope::Media => "cache media & foto",
                    CacheClearScope::Avatars => "cache avatar",
                    CacheClearScope::AllCache => "seluruh cache",
                };
                self.emit(UiEvent::StatusNotice(format!(
                    "Berhasil membersihkan {label} ({} dibebaskan).",
                    format_bytes(freed_bytes)
                )));
            }
            InternalMsg::OlderHistoryRequested { chat_jid, result } => match result {
                Ok(()) => {
                    self.emit(UiEvent::StatusNotice(
                        "Permintaan riwayat lama dikirim ke HP — menunggu balasan...".into(),
                    ));
                }
                Err(err) => {
                    if self.history_request_chat.as_deref() == Some(chat_jid.as_str()) {
                        self.history_request_chat = None;
                    }
                    self.emit(UiEvent::HistorySynced {
                        chat_jid: Some(chat_jid),
                        added_messages: 0,
                    });
                    self.emit(UiEvent::Error(format!(
                        "Gagal meminta riwayat lama dari HP: {err}"
                    )));
                }
            },
            InternalMsg::NeedRelink {
                gen_id,
                reset_session,
            } => {
                if gen_id == self.bot_gen {
                    self.start_whatsapp(reset_session).await;
                }
            }
        }
    }

    /// Replays WhatsApp's `CriticalUnblockLow` App State snapshot once per archive
    /// so every saved phone contact name (`ContactUpdate`) arrives and matches WhatsApp.
    fn sync_phone_contacts(&mut self) {
        if self.demo || !self.connected || self.contacts_syncing {
            return;
        }
        let already_synced = self
            .archive
            .as_ref()
            .and_then(|db| db.get_meta("contacts_synced_v2").ok().flatten())
            .is_some_and(|v| v == "complete");
        if already_synced {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        self.contacts_syncing = true;
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            use whatsapp_rust::{AppStateResyncMode, WAPatchName};
            let complete = match client
                .resync_app_state(
                    [WAPatchName::CriticalUnblockLow],
                    AppStateResyncMode::Snapshot,
                )
                .await
            {
                Ok(report) => report.synced.contains(&WAPatchName::CriticalUnblockLow),
                Err(err) => {
                    log::warn!("sinkronisasi nama kontak WhatsApp tertunda: {err}");
                    false
                }
            };
            let _ = tx.send(InternalMsg::ContactsSynced(complete));
        });
    }

    /// Removes `session.db` (plus WAL/SHM sidecars) with a short retry loop in case Windows
    /// finishes releasing SQLite handles asynchronously. Never touches `archive.db`.
    async fn clear_session_files(&self) -> Result<(), String> {
        let files = [
            self.data_dir.join("session.db"),
            self.data_dir.join("session.db-wal"),
            self.data_dir.join("session.db-shm"),
        ];
        for attempt in 0..5 {
            let mut last_err = None;
            for path in &files {
                if path.exists()
                    && let Err(err) = std::fs::remove_file(path)
                    && err.kind() != io::ErrorKind::NotFound
                {
                    last_err = Some(err.to_string());
                }
            }
            if last_err.is_none() {
                return Ok(());
            }
            if attempt == 4 {
                return Err(last_err.unwrap_or_default());
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        Ok(())
    }

    fn load_group_metadata(&mut self, chat_jid: String, emit_info: bool) {
        if !chat_jid.ends_with("@g.us") {
            return;
        }
        if let Some(db) = &self.archive
            && let Ok(members) = db.list_group_members(&chat_jid, &self.me_jid)
        {
            self.emit(UiEvent::GroupMembersLoaded {
                chat_jid: chat_jid.clone(),
                members,
            });
        }
        let should_fetch = emit_info || self.fetched_groups.insert(chat_jid.clone());
        if !self.demo
            && self.connected
            && should_fetch
            && let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>())
        {
            self.fetched_groups.insert(chat_jid.clone());
            let tx = self.internal_tx.clone();
            tokio::spawn(async move {
                if let Ok(meta) = client.groups().fetch_metadata(&jid).await {
                    let mut lids = Vec::new();
                    let mut members = Vec::with_capacity(meta.participants.len());
                    for part in &meta.participants {
                        let raw = strip_device_suffix(&part.jid.to_non_ad_string());
                        let pn = part
                            .phone_number
                            .as_ref()
                            .map(|j| strip_device_suffix(&j.to_non_ad_string()));
                        let lid = part
                            .lid
                            .as_ref()
                            .map(|j| strip_device_suffix(&j.to_non_ad_string()));
                        if let (Some(l), Some(p)) = (&lid, &pn) {
                            lids.push((l.clone(), p.clone()));
                        } else if raw.ends_with("@lid")
                            && let Some(p) = &pn
                        {
                            lids.push((raw.clone(), p.clone()));
                        }
                        let canonical = pn.unwrap_or(raw);
                        let is_admin = part.is_admin() || part.is_super_admin();
                        if !canonical.is_empty() {
                            members.push((canonical, is_admin));
                        }
                    }
                    let ephemeral_secs = meta.ephemeral.and_then(|e| e.expiration);
                    let subject = meta.subject.filter(|s| !s.trim().is_empty());
                    let description = meta.description.filter(|s| !s.trim().is_empty());
                    let _ = tx.send(InternalMsg::GroupMetadataLoaded {
                        chat_jid,
                        subject,
                        description,
                        participant_count: meta.participant_count,
                        ephemeral_secs,
                        lids,
                        members,
                        emit_info,
                    });
                }
            });
        }
    }

    fn fetch_avatar(&mut self, chat_jid: String) {
        if self.demo || !self.fetched_avatars.insert(chat_jid.clone()) {
            return;
        }
        let avatars_dir = self.data_dir.join("avatars");
        let stem = safety::sanitize_filename(&chat_jid.replace(['@', '.'], "_"), "avatar", "");
        let target = avatars_dir.join(format!("{stem}.jpg"));
        if target.is_file() {
            if let Some(db) = &self.archive {
                let _ = db.set_chat_avatar(&chat_jid, &target);
            }
            self.emit(UiEvent::AvatarReady {
                chat_jid,
                path: target,
            });
            return;
        }
        if self.avatar_queue.len() < 48 {
            self.avatar_queue.push_back(chat_jid);
        }
        self.drain_avatar_queue();
    }

    fn drain_avatar_queue(&mut self) {
        if self.demo || !self.connected {
            return;
        }
        while self.avatar_inflight < 3 {
            let Some(chat_jid) = self.avatar_queue.pop_front() else {
                break;
            };
            let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>()) else {
                continue;
            };
            let avatars_dir = self.data_dir.join("avatars");
            let stem = safety::sanitize_filename(&chat_jid.replace(['@', '.'], "_"), "avatar", "");
            let target = avatars_dir.join(format!("{stem}.jpg"));
            self.avatar_inflight += 1;
            let tx = self.internal_tx.clone();
            tokio::spawn(async move {
                let result = async {
                    let target_ref = if jid.is_group() {
                        ProfilePictureTarget::Group(&jid)
                    } else {
                        ProfilePictureTarget::Contact(&jid)
                    };
                    let req = ProfilePictureRequest::new(target_ref, ProfilePictureType::Preview);
                    let pic = client.pictures().lookup(req).await.ok()?.into_found()?;
                    if pic.url.is_empty() {
                        return None;
                    }
                    let resp = client
                        .http_client()
                        .execute(HttpRequest::get(pic.url))
                        .await
                        .ok()?;
                    if resp.status_code != 200
                        || resp.body.is_empty()
                        || resp.body.len() > 512 * 1024
                    {
                        return None;
                    }
                    std::fs::create_dir_all(&avatars_dir).ok()?;
                    std::fs::write(&target, &resp.body).ok()?;
                    Some(target)
                }
                .await;
                let _ = tx.send(InternalMsg::AvatarFetched { chat_jid, result });
            });
        }
    }

    fn save_fav_sticker(&mut self, src: &Path) {
        if !src.is_file() {
            self.emit(UiEvent::Error(
                "Unduh stiker terlebih dahulu sebelum menyimpannya ke favorit.".into(),
            ));
            return;
        }
        let fav_dir = self.data_dir.join("fav_stickers");
        if let Err(err) = std::fs::create_dir_all(&fav_dir) {
            self.emit(UiEvent::Error(format!(
                "Gagal membuat folder stiker favorit: {err}"
            )));
            return;
        }
        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("webp");
        let ts = now_unix();
        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("sticker");
        let id = format!("fav-{ts}-{}", safety::sanitize_filename(stem, "st", ""));
        let dst = fav_dir.join(format!("{id}.{ext}"));
        if let Err(err) = std::fs::copy(src, &dst) {
            self.emit(UiEvent::Error(format!("Gagal menyalin stiker favorit: {err}")));
            return;
        }
        if let Some(db) = &self.archive {
            let _ = db.add_fav_sticker(&id, &dst, ts);
            let favs = db.list_fav_stickers(48).unwrap_or_default();
            self.emit(UiEvent::FavStickersLoaded(favs));
        }
        self.emit(UiEvent::StatusNotice(
            "Stiker disimpan ke Favorit (buka tombol ☺ di kotak ketik untuk mengirim).".into(),
        ));
    }

    async fn send_sticker_file(&mut self, chat_jid: String, path: PathBuf) {
        let bytes = match tokio::fs::read(&path).await {
            Ok(b) if !b.is_empty() && b.len() <= 2 * 1024 * 1024 => b,
            Ok(_) => {
                self.emit(UiEvent::Error(
                    "Ukuran stiker tidak valid atau melebihi 2 MB.".into(),
                ));
                return;
            }
            Err(err) => {
                self.emit(UiEvent::Error(format!("Gagal membaca file stiker: {err}")));
                return;
            }
        };
        let size = bytes.len() as u64;
        if self.demo {
            let msg = ChatMessage {
                id: format!("st-{}", now_unix()),
                chat_jid: chat_jid.clone(),
                sender_jid: self.me_jid.clone(),
                sender_name: "Saya".into(),
                from_me: true,
                ts: now_unix(),
                kind: MessageKind::Sticker,
                body: String::new(),
                quote: None,
                reactions: String::new(),
                media: Some(MediaMeta {
                    file_name: None,
                    mime: Some("image/webp".into()),
                    size: Some(size),
                    local_path: Some(path),
                    thumb_path: None,
                    has_download_key: false,
                }),
                status: MessageStatus::Delivered,
                edited: false,
                deleted: false,
                view_once: false,
                mentions_me: false,
                starred: false,
                forwarded: false,
                poll: None,
                location: None,
                contact: None,
            };
            let _ = self.internal_tx.send(InternalMsg::SentFile {
                chat_jid,
                result: Ok(msg),
            });
            return;
        }

        let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>()) else {
            self.emit(UiEvent::Error(
                "Tidak dapat mengirim stiker: belum terhubung ke WhatsApp.".into(),
            ));
            return;
        };
        let ephemeral = self
            .archive
            .as_ref()
            .map(|db| db.chat_ephemeral(&chat_jid))
            .unwrap_or(0);
        let me_jid = self.me_jid.clone();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let result = async {
                let upload = client
                    .upload(bytes, MediaType::Sticker, UploadOptions::default())
                    .await
                    .map_err(|e| e.to_string())?;
                let mut proto = wa::message::StickerMessage::default();
                proto.url = Some(upload.url);
                proto.direct_path = Some(upload.direct_path);
                proto.media_key = Some(upload.media_key.to_vec());
                proto.file_enc_sha256 = Some(upload.file_enc_sha256.to_vec());
                proto.file_sha256 = Some(upload.file_sha256.to_vec());
                proto.file_length = Some(upload.file_length);
                proto.media_key_timestamp = Some(upload.media_key_timestamp);
                proto.mimetype = Some("image/webp".into());
                proto.width = Some(512);
                proto.height = Some(512);
                proto.is_animated = Some(false);
                if ephemeral > 0 {
                    let mut ctx = wa::ContextInfo::default();
                    ctx.expiration = Some(ephemeral);
                    proto.context_info = MessageField::some(ctx);
                }
                let mut wa_msg = wa::Message::default();
                wa_msg.sticker_message = MessageField::some(proto);

                let msg_id = client.generate_message_id().into_string();
                let id_obj =
                    whatsapp_rust::MessageId::new(&msg_id).map_err(|e| e.to_string())?;
                client
                    .send(
                        whatsapp_rust::SendRequest::new(&jid, wa_msg)
                            .with_options(SendOptions::default().with_message_id(id_obj)),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(ChatMessage {
                    id: msg_id,
                    chat_jid: chat_jid.clone(),
                    sender_jid: me_jid,
                    sender_name: "Saya".into(),
                    from_me: true,
                    ts: now_unix(),
                    kind: MessageKind::Sticker,
                    body: String::new(),
                    quote: None,
                    reactions: String::new(),
                    media: Some(MediaMeta {
                        file_name: None,
                        mime: Some("image/webp".into()),
                        size: Some(size),
                        local_path: Some(path),
                        thumb_path: None,
                        has_download_key: false,
                    }),
                    status: MessageStatus::Sent,
                    edited: false,
                    deleted: false,
                    view_once: false,
                    mentions_me: false,
                    starred: false,
                    forwarded: false,
                    poll: None,
                    location: None,
                    contact: None,
                })
            }
            .await;
            let _ = tx.send(InternalMsg::SentFile { chat_jid, result });
        });
    }

    async fn forward_message(&mut self, from_chat_jid: String, msg_id: String, to_chat_jid: String) {
        let Some(src) = self
            .archive
            .as_ref()
            .and_then(|db| db.get_message(&from_chat_jid, &msg_id).ok().flatten())
        else {
            self.emit(UiEvent::Error("Pesan sumber tidak ditemukan.".into()));
            return;
        };
        if src.deleted || src.view_once {
            self.emit(UiEvent::Error(
                "Pesan yang dihapus atau sekali lihat tidak dapat diteruskan.".into(),
            ));
            return;
        }
        // Media files forward cleanly if already downloaded locally.
        if matches!(
            src.kind,
            MessageKind::Image | MessageKind::Document | MessageKind::Video
        ) {
            if let Some(p) = src
                .media
                .as_ref()
                .and_then(|m| m.local_path.clone())
                .filter(|p| p.is_file())
            {
                self.send_file(to_chat_jid, p, src.body, src.kind == MessageKind::Document)
                    .await;
                self.emit(UiEvent::StatusNotice("Lampiran sedang diteruskan...".into()));
                return;
            }
            self.emit(UiEvent::Error(
                "Unduh lampiran terlebih dahulu sebelum meneruskannya.".into(),
            ));
            return;
        }
        if src.kind == MessageKind::Sticker {
            if let Some(p) = src
                .media
                .as_ref()
                .and_then(|m| m.local_path.clone())
                .filter(|p| p.is_file())
            {
                self.send_sticker_file(to_chat_jid, p).await;
                self.emit(UiEvent::StatusNotice("Stiker diteruskan.".into()));
                return;
            }
            self.emit(UiEvent::Error("Stiker belum selesai diunduh.".into()));
            return;
        }

        let body_text = if !src.body.is_empty() {
            src.body.clone()
        } else if let Some(loc) = &src.location {
            format!(
                "📍 {} ({:.5}, {:.5}) https://maps.google.com/?q={},{}",
                loc.name, loc.lat, loc.lon, loc.lat, loc.lon
            )
        } else if let Some(c) = &src.contact {
            format!("👤 {} ({})", c.display_name, c.phone)
        } else {
            self.emit(UiEvent::Error(
                "Jenis pesan ini belum mendukung penerusan langsung.".into(),
            ));
            return;
        };

        if self.demo {
            let row = ChatMessage {
                id: format!("fwd-{}", now_unix()),
                chat_jid: to_chat_jid.clone(),
                sender_jid: self.me_jid.clone(),
                sender_name: "Saya".into(),
                from_me: true,
                ts: now_unix(),
                kind: MessageKind::Text,
                body: body_text,
                quote: None,
                reactions: String::new(),
                media: None,
                status: MessageStatus::Delivered,
                edited: false,
                deleted: false,
                view_once: false,
                mentions_me: false,
                starred: false,
                forwarded: true,
                poll: None,
                location: None,
                contact: None,
            };
            if let Some(db) = &self.archive {
                let _ = db.upsert_message(&row, None, false);
            }
            let chat_name = self
                .archive
                .as_ref()
                .map(|db| db.chat_name(&to_chat_jid))
                .unwrap_or_else(|| short_jid(&to_chat_jid));
            self.emit(UiEvent::MessageIncoming {
                chat_jid: to_chat_jid,
                chat_name: chat_name.clone(),
                message: row,
                notify: false,
            });
            self.emit_chats_current();
            self.emit(UiEvent::StatusNotice(format!(
                "Pesan diteruskan ke {chat_name}."
            )));
            return;
        }

        let (Some(client), Ok(jid)) = (self.client.clone(), to_chat_jid.parse::<Jid>()) else {
            self.emit(UiEvent::Error(
                "Tidak dapat meneruskan pesan: belum terhubung ke WhatsApp.".into(),
            ));
            return;
        };
        let ephemeral = self
            .archive
            .as_ref()
            .map(|db| db.chat_ephemeral(&to_chat_jid))
            .unwrap_or(0);
        let mut ctx = wa::ContextInfo::default();
        ctx.is_forwarded = Some(true);
        ctx.forwarding_score = Some(1);
        if ephemeral > 0 {
            ctx.expiration = Some(ephemeral);
        }
        let wa_msg = wa::Message::text_with_context(body_text.clone(), ctx);
        let msg_id = client.generate_message_id().into_string();
        let row = ChatMessage {
            id: msg_id.clone(),
            chat_jid: to_chat_jid.clone(),
            sender_jid: self.me_jid.clone(),
            sender_name: "Saya".into(),
            from_me: true,
            ts: now_unix(),
            kind: MessageKind::Text,
            body: body_text,
            quote: None,
            reactions: String::new(),
            media: None,
            status: MessageStatus::Pending,
            edited: false,
            deleted: false,
            view_once: false,
            mentions_me: false,
            starred: false,
            forwarded: true,
            poll: None,
            location: None,
            contact: None,
        };
        if let Some(db) = &self.archive {
            let _ = db.upsert_message(&row, None, false);
        }
        let chat_name = self
            .archive
            .as_ref()
            .map(|db| db.chat_name(&to_chat_jid))
            .unwrap_or_else(|| short_jid(&to_chat_jid));
        self.emit(UiEvent::MessageIncoming {
            chat_jid: to_chat_jid,
            chat_name: chat_name.clone(),
            message: row,
            notify: false,
        });
        self.emit_chats_current();
        self.emit(UiEvent::StatusNotice(format!(
            "Pesan diteruskan ke {chat_name}."
        )));

        let err_tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            let send_res = async {
                let id_obj =
                    whatsapp_rust::MessageId::new(&msg_id).map_err(|e| e.to_string())?;
                client
                    .send(
                        whatsapp_rust::SendRequest::new(&jid, wa_msg)
                            .with_options(SendOptions::default().with_message_id(id_obj)),
                    )
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            if let Err(err) = send_res {
                let _ = err_tx.send(UiEvent::Error(format!("Gagal meneruskan pesan: {err}")));
                waker();
            }
        });
    }

    async fn vote_poll(&mut self, chat_jid: String, msg_id: String, option_index: usize) {
        let Some(db) = &self.archive else {
            return;
        };
        let Some((creator_jid, secret_opt, _q, selectable, options)) =
            db.poll_meta(&chat_jid, &msg_id).ok().flatten()
        else {
            return;
        };
        if option_index >= options.len() {
            return;
        }
        let current = db.load_poll_data(&chat_jid, &msg_id, &self.me_jid);
        let mut next_choices: Vec<usize> = current
            .as_ref()
            .map(|p| {
                p.options
                    .iter()
                    .enumerate()
                    .filter_map(|(i, o)| o.voted_by_me.then_some(i))
                    .collect()
            })
            .unwrap_or_default();

        if selectable == 1 {
            if next_choices == [option_index] {
                next_choices.clear();
            } else {
                next_choices = vec![option_index];
            }
        } else if let Some(pos) = next_choices.iter().position(|&i| i == option_index) {
            next_choices.remove(pos);
        } else {
            next_choices.push(option_index);
            if selectable > 0 && next_choices.len() > selectable as usize {
                next_choices.remove(0);
            }
        }
        next_choices.sort_unstable();
        next_choices.dedup();

        if self.demo {
            let _ = self.internal_tx.send(InternalMsg::PollVoted {
                chat_jid,
                msg_id,
                choices: next_choices,
                result: Ok(()),
            });
            return;
        }

        let (Some(client), Ok(jid), Ok(creator), Some(secret)) = (
            self.client.clone(),
            chat_jid.parse::<Jid>(),
            creator_jid.parse::<Jid>(),
            secret_opt.filter(|s| s.len() == 32),
        ) else {
            self.emit(UiEvent::Error(
                "Polling belum siap divote (kunci enkripsi polling tidak tersedia atau offline)."
                    .into(),
            ));
            return;
        };
        let chosen_names: Vec<String> = next_choices
            .iter()
            .filter_map(|&i| options.get(i).cloned())
            .collect();
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let res = client
                .polls()
                .vote_raw(jid, &msg_id, &creator, &secret, &chosen_names)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string());
            let _ = tx.send(InternalMsg::PollVoted {
                chat_jid,
                msg_id,
                choices: next_choices,
                result: res,
            });
        });
    }

    async fn set_disappearing_timer(&mut self, chat_jid: String, secs: u32) {
        if self.demo {
            let _ = self.internal_tx.send(InternalMsg::DisappearingTimerSet {
                chat_jid,
                secs,
                result: Ok(()),
            });
            return;
        }
        let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>()) else {
            self.emit(UiEvent::Error(
                "Hubungkan ke WhatsApp untuk mengubah timer pesan sementara.".into(),
            ));
            return;
        };
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let res = if jid.is_group() {
                client
                    .groups()
                    .set_ephemeral(&jid, secs)
                    .await
                    .map_err(|e| e.to_string())
            } else {
                client
                    .set_chat_disappearing_timer(jid, secs)
                    .await
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            };
            let _ = tx.send(InternalMsg::DisappearingTimerSet {
                chat_jid,
                secs,
                result: res,
            });
        });
    }

    fn resolve_unnamed_groups(&self) {
        if self.demo || !self.connected {
            return;
        }
        let (Some(client), Some(db)) = (self.client.clone(), &self.archive) else {
            return;
        };
        let Ok(jids) = db.list_unnamed_groups(12) else {
            return;
        };
        if jids.is_empty() {
            return;
        }
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            for chat_jid in jids {
                if let Ok(jid) = chat_jid.parse::<Jid>()
                    && let Ok(meta) = client.groups().fetch_metadata(&jid).await
                    && let Some(subject) = meta.subject.filter(|s| !s.trim().is_empty())
                {
                    let _ = tx.send(InternalMsg::GroupNameResolved { chat_jid, subject });
                }
            }
        });
    }

    fn canonical_jid(&self, raw: &str) -> String {
        let stripped = strip_device_suffix(raw);
        if let Some(db) = &self.archive
            && let Some(pn) = db.resolve_lid(&stripped)
        {
            return strip_device_suffix(&pn);
        }
        stripped
    }

    fn ingest_live(&mut self, proto: &wa::Message, info: &MessageInfo) {
        let base = proto.get_base_message();
        let chat_jid = self.canonical_jid(&info.source.chat.to_non_ad_string());
        // Skip broadcast status feed to keep client strictly chat-focused.
        if chat_jid == "status@broadcast" || chat_jid.ends_with("@newsletter") {
            return;
        }
        let sender_jid = self.canonical_jid(&info.source.sender.to_non_ad_string());
        let from_me = info.source.is_from_me;

        if !info.push_name.is_empty()
            && !from_me
            && let Some(db) = &self.archive
        {
            let _ = db.upsert_push_name(&sender_jid, &info.push_name);
        }

        // Protocol updates: disappearing timer, remote revoke, and remote edit sync.
        if let Some(pm) = base.protocol_message.as_option() {
            if pm.r#type == Some(wa::message::protocol_message::Type::EPHEMERAL_SETTING) {
                if let Some(secs) = pm.ephemeral_expiration
                    && let Some(db) = &self.archive
                {
                    let _ = db.set_chat_ephemeral(&chat_jid, secs);
                }
                return;
            }
            let target_id = pm
                .key
                .as_option()
                .and_then(|k| k.id.as_deref())
                .filter(|id| !id.is_empty());
            if let Some(target_id) = target_id {
                match pm.r#type {
                    Some(wa::message::protocol_message::Type::REVOKE) => {
                        if let Some(db) = &self.archive
                            && db.revoke_message(&chat_jid, target_id).unwrap_or(false)
                        {
                            self.emit(UiEvent::MessageRevoked {
                                chat_jid: chat_jid.clone(),
                                msg_id: target_id.to_owned(),
                            });
                        }
                        return;
                    }
                    Some(wa::message::protocol_message::Type::MESSAGE_EDIT) => {
                        if let Some(edited_msg) = pm.edited_message.as_option()
                            && let Some(new_body) = extract_edited_text(edited_msg)
                            && let Some(db) = &self.archive
                            && db
                                .edit_message(&chat_jid, target_id, &new_body)
                                .unwrap_or(false)
                        {
                            self.emit(UiEvent::MessageEdited {
                                chat_jid: chat_jid.clone(),
                                msg_id: target_id.to_owned(),
                                new_body,
                            });
                        }
                        return;
                    }
                    _ => {}
                }
            }
        }

        // Reaction updates attach to target message instead of creating a new bubble.
        if let Some(reaction) = base.reaction_message.as_option() {
            if let Some(target_id) = reaction
                .key
                .as_option()
                .and_then(|k| k.id.as_deref())
                .filter(|id| !id.is_empty())
            {
                let emoji = reaction.text.as_deref().unwrap_or("");
                if let Some(db) = &self.archive {
                    let _ = db.add_reaction(&chat_jid, target_id, emoji);
                }
                self.reload_chat_tail(&chat_jid);
            }
            return;
        }

        // Poll vote updates decrypt asynchronously using stored poll secret and update tally.
        if let Some(upd) = base.poll_update_message.as_option() {
            if let Some(poll_id) = upd
                .poll_creation_message_key
                .as_option()
                .and_then(|k| k.id.as_deref())
                .filter(|s| !s.is_empty())
                && let Some(vote) = upd.vote.as_option()
                && let (Some(enc_payload), Some(enc_iv)) =
                    (vote.enc_payload.clone(), vote.enc_iv.clone())
                && let Some(db) = &self.archive
                && let Ok(Some((creator_jid, Some(secret), _, _, options))) =
                    db.poll_meta(&chat_jid, poll_id)
                && secret.len() == 32
                && let (Some(client), Ok(creator), Ok(voter)) = (
                    self.client.clone(),
                    creator_jid.parse::<Jid>(),
                    sender_jid.parse::<Jid>(),
                )
            {
                let poll_msg_id = poll_id.to_owned();
                let chat_c = chat_jid.clone();
                let voter_str = sender_jid.clone();
                let ts = info.timestamp.as_secs();
                let tx = self.internal_tx.clone();
                tokio::spawn(async move {
                    let cipher = PollVoteCiphertext {
                        enc_payload: &enc_payload,
                        enc_iv: &enc_iv,
                    };
                    if let Ok(hashes) = client
                        .polls()
                        .decrypt_vote_raw(cipher, &secret, &poll_msg_id, &creator, &voter)
                        .await
                    {
                        let mut choices = Vec::new();
                        for h in &hashes {
                            if let Some(idx) = options.iter().position(|opt| {
                                whatsapp_rust::wacore::poll::compute_option_hash(opt).as_slice()
                                    == h.as_slice()
                            }) && !choices.contains(&idx)
                            {
                                choices.push(idx);
                            }
                        }
                        choices.sort_unstable();
                        let _ = tx.send(InternalMsg::PollVoteDecrypted {
                            chat_jid: chat_c,
                            poll_msg_id,
                            voter_jid: voter_str,
                            choices,
                            ts,
                        });
                    }
                });
            }
            return;
        }

        let msg_id = info.id.to_string();
        let thumbs_dir = self.data_dir.join("thumbs");
        let Some(ext) = extract_message_fields(base, proto, &msg_id, &thumbs_dir) else {
            return;
        };

        if let Some(secs) = ext.ephemeral_secs
            && let Some(db) = &self.archive
        {
            let _ = db.set_chat_ephemeral(&chat_jid, secs);
        }

        let me_refs: Vec<&str> = [self.me_jid.as_str(), self.me_lid.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        let is_group = chat_jid.ends_with("@g.us");
        let body = if !ext.mentioned_jids.is_empty()
            && let Some(db) = &self.archive
        {
            db.resolve_mention_text(&ext.body, &ext.mentioned_jids, &me_refs)
        } else {
            ext.body
        };
        let mentions_me = is_group
            && !from_me
            && (ext.mention_all
                || self
                    .archive
                    .as_ref()
                    .is_some_and(|db| mentions_target_me(db, &ext.mentioned_jids, &me_refs)));

        let sender_name = if from_me {
            "Saya".to_owned()
        } else if let Some(saved_or_known) =
            self.archive.as_ref().and_then(|db| db.contact_name(&sender_jid))
        {
            saved_or_known
        } else if !info.push_name.is_empty() {
            info.push_name.to_string()
        } else {
            short_jid(&sender_jid)
        };

        let mut poll_data = None;
        if let Some(ep) = &ext.poll
            && let Some(db) = &self.archive
        {
            let creator = if from_me {
                self.me_jid.clone()
            } else {
                sender_jid.clone()
            };
            let _ = db.upsert_poll(
                &chat_jid,
                &msg_id,
                &creator,
                ep.secret.as_deref(),
                &ep.question,
                ep.selectable,
                &ep.options,
            );
            poll_data = db.load_poll_data(&chat_jid, &msg_id, &self.me_jid);
        }

        let msg = ChatMessage {
            id: msg_id,
            chat_jid: chat_jid.clone(),
            sender_jid,
            sender_name,
            from_me,
            ts: info.timestamp.as_secs(),
            kind: ext.kind,
            body,
            quote: ext.quote,
            reactions: String::new(),
            media: ext.media,
            status: MessageStatus::Sent,
            edited: ext.edited,
            deleted: false,
            view_once: ext.view_once,
            mentions_me,
            starred: false,
            forwarded: ext.forwarded,
            poll: poll_data,
            location: ext.location,
            contact: ext.contact,
        };

        if let Some(db) = &self.archive {
            let _ = db.upsert_message(&msg, ext.raw_proto.as_deref(), !from_me);
        }
        // Clear typing indicator once a real message arrives from that chat.
        if !from_me {
            self.emit(UiEvent::ChatTyping {
                chat_jid: chat_jid.clone(),
                actor: None,
                activity: TypingActivity::Idle,
            });
        }
        let muted = self
            .archive
            .as_ref()
            .is_some_and(|db| db.is_chat_muted(&chat_jid));
        let chat_name = self
            .archive
            .as_ref()
            .map(|db| db.chat_name(&chat_jid))
            .unwrap_or_else(|| short_jid(&chat_jid));
        self.emit(UiEvent::MessageIncoming {
            chat_jid,
            chat_name,
            message: msg,
            notify: !from_me && !muted,
        });
    }

    async fn send_text(
        &mut self,
        chat_jid: String,
        text: String,
        reply_to: Option<Quote>,
        mentions: Vec<GroupMember>,
    ) {
        if self.demo {
            let msg = ChatMessage {
                id: format!("local-{}", now_unix()),
                chat_jid: chat_jid.clone(),
                sender_jid: self.me_jid.clone(),
                sender_name: "Saya".into(),
                from_me: true,
                ts: now_unix(),
                kind: MessageKind::Text,
                body: text,
                quote: reply_to,
                reactions: String::new(),
                media: None,
                status: MessageStatus::Delivered,
                edited: false,
                deleted: false,
                view_once: false,
                mentions_me: false,
                starred: false,
                forwarded: false,
                poll: None,
                location: None,
                contact: None,
            };
            if let Some(db) = &self.archive {
                let _ = db.upsert_message(&msg, None, false);
            }
            let chat_name = self
                .archive
                .as_ref()
                .map(|db| db.chat_name(&chat_jid))
                .unwrap_or_else(|| short_jid(&chat_jid));
            self.emit(UiEvent::MessageIncoming {
                chat_jid,
                chat_name,
                message: msg,
                notify: false,
            });
            self.emit_chats("");
            return;
        }

        let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>()) else {
            self.emit(UiEvent::Error(
                "Tidak dapat mengirim pesan: belum terhubung ke WhatsApp.".into(),
            ));
            return;
        };

        // Build WhatsApp wire text replacing picked `@NamaAnggota` with `@<user_tag>` + `mentioned_jid`.
        let mut wire_text = text.clone();
        let mut mentioned_jids = Vec::new();
        for m in &mentions {
            let display_tok = format!("@{}", m.display_name);
            if !m.user_tag.is_empty() && wire_text.contains(&display_tok) {
                wire_text = wire_text.replace(&display_tok, &format!("@{}", m.user_tag));
                if !mentioned_jids.contains(&m.jid) {
                    mentioned_jids.push(m.jid.clone());
                }
            }
        }
        let ephemeral = self
            .archive
            .as_ref()
            .map(|db| db.chat_ephemeral(&chat_jid))
            .unwrap_or(0);

        let needs_ctx = reply_to.is_some() || !mentioned_jids.is_empty() || ephemeral > 0;
        let wa_msg = if needs_ctx {
            let mut ctx = wa::ContextInfo::default();
            if let Some(q) = &reply_to {
                ctx.stanza_id = Some(q.id.clone());
                ctx.quoted_message = MessageField::some(wa::Message::text(q.preview.clone()));
            }
            if !mentioned_jids.is_empty() {
                ctx.mentioned_jid = mentioned_jids;
            }
            if ephemeral > 0 {
                ctx.expiration = Some(ephemeral);
            }
            wa::Message::text_with_context(wire_text, ctx)
        } else {
            wa::Message::text(wire_text)
        };

        let msg_id = client.generate_message_id().into_string();
        let row = ChatMessage {
            id: msg_id.clone(),
            chat_jid: chat_jid.clone(),
            sender_jid: self.me_jid.clone(),
            sender_name: "Saya".into(),
            from_me: true,
            ts: now_unix(),
            kind: MessageKind::Text,
            body: text,
            quote: reply_to,
            reactions: String::new(),
            media: None,
            status: MessageStatus::Pending,
            edited: false,
            deleted: false,
            view_once: false,
            mentions_me: false,
            starred: false,
            forwarded: false,
            poll: None,
            location: None,
            contact: None,
        };
        if let Some(db) = &self.archive {
            let _ = db.upsert_message(&row, None, false);
        }
        let chat_name = self
            .archive
            .as_ref()
            .map(|db| db.chat_name(&chat_jid))
            .unwrap_or_else(|| short_jid(&chat_jid));
        self.emit(UiEvent::MessageIncoming {
            chat_jid: chat_jid.clone(),
            chat_name,
            message: row,
            notify: false,
        });
        self.emit_chats("");

        let err_tx = self.event_tx.clone();
        let waker = Arc::clone(&self.waker);
        tokio::spawn(async move {
            let send_res = async {
                let id_obj =
                    whatsapp_rust::MessageId::new(&msg_id).map_err(|e| e.to_string())?;
                let opts = SendOptions::default().with_message_id(id_obj);
                client
                    .send(whatsapp_rust::SendRequest::new(&jid, wa_msg).with_options(opts))
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            if let Err(err) = send_res {
                let _ = err_tx.send(UiEvent::Error(format!("Gagal mengirim pesan: {err}")));
                waker();
            }
        });
    }

    async fn request_older_history(&mut self, chat_jid: String) {
        if self.demo {
            if self.demo_older_batches >= 3 {
                self.emit(UiEvent::HistorySynced {
                    chat_jid: Some(chat_jid),
                    added_messages: 0,
                });
                self.emit(UiEvent::StatusNotice(
                    "Seluruh riwayat demo untuk chat ini sudah dimuat.".into(),
                ));
                return;
            }
            self.demo_older_batches += 1;
            let batch = self.demo_older_batches;
            if let Some(db) = &self.archive {
                let oldest_ts = db
                    .oldest_message_anchor(&chat_jid)
                    .ok()
                    .flatten()
                    .map(|(_, _, ts)| ts)
                    .unwrap_or_else(now_unix);
                let peer_name = db.chat_name(&chat_jid);
                for i in 1..=6i64 {
                    let ts = oldest_ts - i * 3600;
                    let from_me = i % 2 == 0;
                    let msg = ChatMessage {
                        id: format!("demo-hist-{batch}-{i}"),
                        chat_jid: chat_jid.clone(),
                        sender_jid: if from_me {
                            self.me_jid.clone()
                        } else {
                            chat_jid.clone()
                        },
                        sender_name: if from_me {
                            "Saya".into()
                        } else {
                            peer_name.clone()
                        },
                        from_me,
                        ts,
                        kind: MessageKind::Text,
                        body: format!("Arsip pesan lebih lama #{i} (batch riwayat {batch})"),
                        quote: None,
                        reactions: String::new(),
                        media: None,
                        status: MessageStatus::Read,
                        edited: false,
                        deleted: false,
                        view_once: false,
                        mentions_me: false,
                        starred: false,
                        forwarded: false,
                        poll: None,
                        location: None,
                        contact: None,
                    };
                    let _ = db.upsert_message(&msg, None, false);
                }
            }
            self.emit(UiEvent::HistorySynced {
                chat_jid: Some(chat_jid),
                added_messages: 6,
            });
            self.emit(UiEvent::StatusNotice(
                "Berhasil menarik 6 pesan riwayat lebih lama (mode demo).".into(),
            ));
            return;
        }

        let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>()) else {
            self.emit(UiEvent::HistorySynced {
                chat_jid: Some(chat_jid),
                added_messages: 0,
            });
            self.emit(UiEvent::Error(
                "Tidak dapat menarik riwayat: belum terhubung ke WhatsApp.".into(),
            ));
            return;
        };
        let anchor = self
            .archive
            .as_ref()
            .and_then(|db| db.oldest_message_anchor(&chat_jid).ok().flatten());
        let Some((oldest_id, oldest_from_me, oldest_ts)) = anchor else {
            self.emit(UiEvent::HistorySynced {
                chat_jid: Some(chat_jid),
                added_messages: 0,
            });
            self.emit(UiEvent::StatusNotice(
                "Belum ada pesan jangkar untuk meminta riwayat lama.".into(),
            ));
            return;
        };
        self.history_request_chat = Some(chat_jid.clone());
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let res = client
                .fetch_message_history(&jid, &oldest_id, oldest_from_me, oldest_ts * 1000, 50)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string());
            let _ = tx.send(InternalMsg::OlderHistoryRequested {
                chat_jid,
                result: res,
            });
        });
    }

    async fn send_file(
        &mut self,
        chat_jid: String,
        path: PathBuf,
        caption: String,
        as_document: bool,
    ) {
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_owned();
        let (mime, detected_image) = safety::classify_upload_file(&path);
        let is_image = detected_image && !as_document;
        let bytes = match tokio::fs::read(&path).await {
            Ok(b) => b,
            Err(err) => {
                self.emit(UiEvent::Error(format!("Gagal membaca file: {err}")));
                return;
            }
        };
        let size = bytes.len() as u64;
        if size > MAX_DOWNLOAD_BYTES {
            self.emit(UiEvent::Error(
                "Ukuran file melebihi batas 100 MB.".into(),
            ));
            return;
        }

        if self.demo {
            let msg = ChatMessage {
                id: format!("file-{}", now_unix()),
                chat_jid: chat_jid.clone(),
                sender_jid: self.me_jid.clone(),
                sender_name: "Saya".into(),
                from_me: true,
                ts: now_unix(),
                kind: if is_image {
                    MessageKind::Image
                } else {
                    MessageKind::Document
                },
                body: caption,
                quote: None,
                reactions: String::new(),
                media: Some(MediaMeta {
                    file_name: Some(file_name),
                    mime: Some(mime.into()),
                    size: Some(size),
                    local_path: Some(path),
                    thumb_path: None,
                    has_download_key: false,
                }),
                status: MessageStatus::Delivered,
                edited: false,
                deleted: false,
                view_once: false,
                mentions_me: false,
                starred: false,
                forwarded: false,
                poll: None,
                location: None,
                contact: None,
            };
            let _ = self.internal_tx.send(InternalMsg::SentFile {
                chat_jid,
                result: Ok(msg),
            });
            return;
        }

        let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>()) else {
            self.emit(UiEvent::Error(
                "Tidak dapat mengirim file: belum terhubung ke WhatsApp.".into(),
            ));
            return;
        };
        let me_jid = self.me_jid.clone();
        let tx = self.internal_tx.clone();
        self.emit(UiEvent::StatusNotice(format!("Mengunggah {file_name}...")));

        tokio::spawn(async move {
            let result = async {
                let media_type = if is_image {
                    MediaType::Image
                } else {
                    MediaType::Document
                };
                let upload = client
                    .upload(bytes, media_type, UploadOptions::default())
                    .await
                    .map_err(|e| e.to_string())?;
                let wa_msg = if is_image {
                    let mut opts = ImageOptions::default().with_mimetype(mime.to_owned());
                    if !caption.is_empty() {
                        opts = opts.with_caption(caption.clone());
                    }
                    image_message(upload, opts)
                } else {
                    let mut opts = DocumentOptions::default()
                        .with_mimetype(mime.to_owned())
                        .with_file_name(file_name.clone())
                        .with_title(file_name.clone());
                    if !caption.is_empty() {
                        opts = opts.with_caption(caption.clone());
                    }
                    document_message(upload, opts)
                };
                let msg_id = client.generate_message_id().into_string();
                let id_obj =
                    whatsapp_rust::MessageId::new(&msg_id).map_err(|e| e.to_string())?;
                client
                    .send(
                        whatsapp_rust::SendRequest::new(&jid, wa_msg)
                            .with_options(SendOptions::default().with_message_id(id_obj)),
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(ChatMessage {
                    id: msg_id,
                    chat_jid: chat_jid.clone(),
                    sender_jid: me_jid,
                    sender_name: "Saya".into(),
                    from_me: true,
                    ts: now_unix(),
                    kind: if is_image {
                        MessageKind::Image
                    } else {
                        MessageKind::Document
                    },
                    body: caption,
                    quote: None,
                    reactions: String::new(),
                    media: Some(MediaMeta {
                        file_name: Some(file_name),
                        mime: Some(mime.into()),
                        size: Some(size),
                        local_path: Some(path),
                        thumb_path: None,
                        has_download_key: false,
                    }),
                    status: MessageStatus::Sent,
                    edited: false,
                    deleted: false,
                    view_once: false,
                    mentions_me: false,
                    starred: false,
                    forwarded: false,
                    poll: None,
                    location: None,
                    contact: None,
                })
            }
            .await;
            let _ = tx.send(InternalMsg::SentFile { chat_jid, result });
        });
    }

    async fn send_reaction(
        &mut self,
        chat_jid: String,
        msg_id: String,
        sender_jid: String,
        from_me: bool,
        emoji: String,
    ) {
        if let Some(db) = &self.archive {
            let _ = db.add_reaction(&chat_jid, &msg_id, &emoji);
        }
        self.reload_chat_tail(&chat_jid);

        if self.demo {
            return;
        }
        let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>()) else {
            return;
        };
        let mut key = wa::MessageKey::default();
        key.remote_jid = Some(chat_jid.clone());
        key.id = Some(msg_id);
        key.from_me = Some(from_me);
        if jid.is_group() && !from_me && !sender_jid.is_empty() {
            key.participant = Some(sender_jid);
        }
        let mut reaction = wa::message::ReactionMessage::default();
        reaction.key = MessageField::some(key);
        reaction.text = Some(emoji);
        reaction.sender_timestamp_ms = Some(now_unix() * 1000);
        let mut wa_msg = wa::Message::default();
        wa_msg.reaction_message = MessageField::some(reaction);

        tokio::spawn(async move {
            let _ = client
                .send(whatsapp_rust::SendRequest::new(&jid, wa_msg))
                .await;
        });
    }

    async fn edit_message(&mut self, chat_jid: String, msg_id: String, new_text: String) {
        if self.demo {
            let _ = self.internal_tx.send(InternalMsg::Edited {
                chat_jid,
                msg_id,
                new_text,
                result: Ok(()),
            });
            return;
        }
        let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>()) else {
            self.emit(UiEvent::Error(
                "Tidak dapat mengedit pesan: belum terhubung ke WhatsApp.".into(),
            ));
            return;
        };
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let res = client
                .edit_message_raw(
                    jid,
                    msg_id.clone(),
                    wa::Message::text(new_text.clone()),
                    EditOptions::default(),
                )
                .await
                .map(|_| ())
                .map_err(|e| e.to_string());
            let _ = tx.send(InternalMsg::Edited {
                chat_jid,
                msg_id,
                new_text,
                result: res,
            });
        });
    }

    async fn delete_message_for_everyone(&mut self, chat_jid: String, msg_id: String) {
        if self.demo {
            let _ = self.internal_tx.send(InternalMsg::Revoked {
                chat_jid,
                msg_id,
                result: Ok(()),
            });
            return;
        }
        let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>()) else {
            self.emit(UiEvent::Error(
                "Tidak dapat menghapus pesan: belum terhubung ke WhatsApp.".into(),
            ));
            return;
        };
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let res = client
                .revoke_message_raw(jid, msg_id.clone(), RevokeType::Sender)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string());
            let _ = tx.send(InternalMsg::Revoked {
                chat_jid,
                msg_id,
                result: res,
            });
        });
    }

    async fn delete_message_for_me(
        &mut self,
        chat_jid: String,
        msg_id: String,
        sender_jid: String,
        from_me: bool,
        ts: i64,
    ) {
        if self.demo {
            let _ = self.internal_tx.send(InternalMsg::DeletedForMe {
                chat_jid,
                msg_id,
                result: Ok(()),
            });
            return;
        }
        let (Some(client), Ok(jid)) = (self.client.clone(), chat_jid.parse::<Jid>()) else {
            self.emit(UiEvent::Error(
                "Tidak dapat menghapus pesan: belum terhubung ke WhatsApp.".into(),
            ));
            return;
        };
        let tx = self.internal_tx.clone();
        tokio::spawn(async move {
            let res = async {
                let id_obj = MessageId::new(&msg_id).map_err(|e| e.to_string())?;
                let sender_parsed = if !from_me && jid.is_group() && !sender_jid.is_empty() {
                    sender_jid.parse::<Jid>().ok()
                } else {
                    None
                };
                let target = MessageRef::new(&jid, id_obj, sender_parsed.as_ref(), from_me)
                    .map_err(|e| e.to_string())?;
                client
                    .chat_actions()
                    .delete_message_for_me(&target, false, (ts > 0).then_some(ts))
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            let _ = tx.send(InternalMsg::DeletedForMe {
                chat_jid,
                msg_id,
                result: res,
            });
        });
    }

    fn download_media(
        &mut self,
        chat_jid: String,
        msg_id: String,
        open_after: bool,
        play_after: bool,
        silent: bool,
    ) {
        if !self.active_downloads.insert((chat_jid.clone(), msg_id.clone())) {
            return;
        }
        if self.demo {
            self.active_downloads.remove(&(chat_jid, msg_id));
            if !silent {
                self.emit(UiEvent::StatusNotice(
                    "Mode demo: unduh media aktif setelah menautkan akun WhatsApp.".into(),
                ));
            }
            return;
        }
        let Some(client) = self.client.clone() else {
            self.active_downloads.remove(&(chat_jid, msg_id));
            if !silent {
                self.emit(UiEvent::Error(
                    "Hubungkan ke WhatsApp untuk mengunduh lampiran.".into(),
                ));
            }
            return;
        };
        let raw = self
            .archive
            .as_ref()
            .and_then(|db| db.get_media_proto(&chat_jid, &msg_id).ok().flatten());
        let Some(proto) = raw.and_then(|b| wa::Message::decode_from_slice(&b).ok()) else {
            self.active_downloads.remove(&(chat_jid, msg_id));
            if !silent {
                self.emit(UiEvent::Error(
                    "Kunci unduhan lampiran tidak tersedia di arsip lokal.".into(),
                ));
            }
            return;
        };
        if proto.is_view_once() {
            self.active_downloads.remove(&(chat_jid, msg_id));
            if !silent {
                self.emit(UiEvent::StatusNotice(
                    "Media sekali lihat hanya dapat dibuka di HP WhatsApp.".into(),
                ));
            }
            return;
        }
        let base = proto.get_base_message();
        let (downloadable, mime, raw_name, is_sticker): (
            Box<dyn Downloadable>,
            String,
            Option<String>,
            bool,
        ) = if let Some(img) = base.image_message.as_option() {
            (
                Box::new(img.clone()),
                img.mimetype.clone().unwrap_or_default(),
                None,
                false,
            )
        } else if let Some(doc) = base.document_message.as_option() {
            (
                Box::new(doc.clone()),
                doc.mimetype.clone().unwrap_or_default(),
                doc.file_name.clone(),
                false,
            )
        } else if let Some(aud) = base.audio_message.as_option() {
            (
                Box::new(aud.clone()),
                aud.mimetype.clone().unwrap_or_default(),
                None,
                false,
            )
        } else if let Some(vid) = base.video_message.as_option() {
            (
                Box::new(vid.clone()),
                vid.mimetype.clone().unwrap_or_default(),
                None,
                false,
            )
        } else if let Some(st) = base.sticker_message.as_option() {
            (
                Box::new(st.clone()),
                st.mimetype
                    .clone()
                    .unwrap_or_else(|| "image/webp".to_owned()),
                None,
                true,
            )
        } else {
            self.active_downloads.remove(&(chat_jid, msg_id));
            if !silent {
                self.emit(UiEvent::Error(
                    "Pesan ini tidak memiliki lampiran yang dapat diunduh.".into(),
                ));
            }
            return;
        };

        let ext = safety::ext_for_mime(&mime);
        let prefix = if is_sticker { "sticker" } else { "media" };
        let safe_name = safety::sanitize_filename(
            raw_name.as_deref().unwrap_or(""),
            &format!("{prefix}-{}", &msg_id.chars().take(12).collect::<String>()),
            ext,
        );
        let downloads_dir = self
            .data_dir
            .join(if is_sticker { "stickers" } else { "downloads" });
        let target = downloads_dir.join(safe_name);
        let byte_limit = if is_sticker {
            2 * 1024 * 1024
        } else {
            MAX_DOWNLOAD_BYTES
        };
        if silent {
            self.auto_sticker_inflight += 1;
        } else {
            self.emit(UiEvent::StatusNotice("Mengunduh lampiran...".into()));
        }
        let tx = self.internal_tx.clone();

        tokio::spawn(async move {
            let result = async {
                std::fs::create_dir_all(&downloads_dir).map_err(|e| e.to_string())?;
                if target.is_file() {
                    return Ok(target);
                }
                let temp_path = target.with_extension("part");
                let file = std::fs::OpenOptions::new()
                    .create(true)
                    .truncate(true)
                    .read(true)
                    .write(true)
                    .open(&temp_path)
                    .map_err(|e| e.to_string())?;
                let writer = BoundedWriter {
                    inner: file,
                    limit: byte_limit,
                };
                match client
                    .download_to_writer(downloadable.as_ref(), writer, Default::default())
                    .await
                {
                    Ok(w) => {
                        drop(w);
                        std::fs::rename(&temp_path, &target).map_err(|e| e.to_string())?;
                        Ok(target)
                    }
                    Err(err) => {
                        let _ = std::fs::remove_file(&temp_path);
                        Err(err.to_string())
                    }
                }
            }
            .await;
            let _ = tx.send(InternalMsg::Downloaded {
                chat_jid,
                msg_id,
                open_after,
                play_after,
                silent,
                result,
            });
        });
    }

    fn emit_chats_current(&self) {
        if let Some(db) = &self.archive
            && let Ok(chats) = db.list_chats(&self.current_query, self.current_filter, 200)
        {
            self.emit(UiEvent::ChatsLoaded(chats));
        }
    }

    fn emit_chats(&self, _query: &str) {
        self.emit_chats_current();
    }

    fn reload_chat_tail(&self, chat_jid: &str) {
        if let Some(db) = &self.archive
            && let Ok((messages, has_more)) = db.load_messages(chat_jid, None, PAGE_SIZE)
        {
            self.emit(UiEvent::MessagesLoaded {
                chat_jid: chat_jid.to_owned(),
                messages,
                prepend: false,
                has_more,
            });
        }
    }
}

struct BoundedWriter {
    inner: std::fs::File,
    limit: u64,
}

impl Write for BoundedWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let pos = self.inner.stream_position()?;
        if pos.saturating_add(buf.len() as u64) > self.limit {
            return Err(io::Error::other("Ukuran lampiran melampaui batas 100 MB"));
        }
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl Seek for BoundedWriter {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        self.inner.seek(pos)
    }
}

impl DownloadWriter for BoundedWriter {
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        if len > self.limit {
            return Err(io::Error::other("Ukuran lampiran melampaui batas 100 MB"));
        }
        self.inner.set_len(len)
    }
}

fn app_version() -> wa::device_props::AppVersion {
    let mut parts = env!("CARGO_PKG_VERSION")
        .split('.')
        .map(|part| part.parse::<u32>().ok());
    let mut proto = wa::device_props::AppVersion::default();
    proto.primary = parts.next().flatten();
    proto.secondary = parts.next().flatten();
    proto.tertiary = parts.next().flatten();
    proto
}

fn strip_device_suffix(jid: &str) -> String {
    if let Some((user_part, server)) = jid.split_once('@') {
        let user = user_part.split(':').next().unwrap_or(user_part);
        format!("{user}@{server}")
    } else {
        jid.to_owned()
    }
}

fn extract_quote(ctx: &wa::ContextInfo) -> Option<Quote> {
    let id = ctx.stanza_id.as_deref().filter(|s| !s.is_empty())?;
    let sender = ctx
        .participant
        .as_deref()
        .map(short_jid)
        .unwrap_or_else(|| "Pesan".into());
    let preview = ctx
        .quoted_message
        .as_option()
        .and_then(|q| {
            q.text_content()
                .map(str::to_owned)
                .or_else(|| q.image_message.as_option().map(|_| "[Foto]".into()))
                .or_else(|| q.document_message.as_option().map(|_| "[Dokumen]".into()))
        })
        .unwrap_or_else(|| "Pesan dikutip".into());
    Some(Quote {
        id: id.to_owned(),
        sender,
        preview: preview.chars().take(80).collect(),
    })
}

fn extract_edited_text(msg: &wa::Message) -> Option<String> {
    let base = msg.get_base_message();
    if let Some(t) = base.text_content() {
        return Some(t.to_owned());
    }
    if let Some(img) = base.image_message.as_option() {
        return Some(img.caption.clone().unwrap_or_default());
    }
    if let Some(doc) = base.document_message.as_option() {
        return Some(doc.caption.clone().unwrap_or_default());
    }
    if let Some(vid) = base.video_message.as_option() {
        return Some(vid.caption.clone().unwrap_or_default());
    }
    None
}

fn save_embedded_thumb(thumbs_dir: &Path, msg_id: &str, bytes: &[u8]) -> Option<PathBuf> {
    if bytes.is_empty() || bytes.len() > 64 * 1024 {
        return None;
    }
    let stem = safety::sanitize_filename(msg_id, "thumb", "");
    let path = thumbs_dir.join(format!("{stem}.jpg"));
    if path.is_file() {
        return Some(path);
    }
    std::fs::create_dir_all(thumbs_dir).ok()?;
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

#[derive(Clone)]
struct ExtractedPoll {
    question: String,
    selectable: u32,
    options: Vec<String>,
    secret: Option<Vec<u8>>,
}

struct ExtractedMessage {
    kind: MessageKind,
    body: String,
    quote: Option<Quote>,
    media: Option<MediaMeta>,
    raw_proto: Option<Vec<u8>>,
    edited: bool,
    view_once: bool,
    forwarded: bool,
    mentioned_jids: Vec<String>,
    mention_all: bool,
    ephemeral_secs: Option<u32>,
    poll: Option<ExtractedPoll>,
    location: Option<LocationData>,
    contact: Option<ContactCardData>,
}

fn poll_definition(msg: &wa::Message) -> Option<&wa::message::PollCreationMessage> {
    msg.poll_creation_message
        .as_option()
        .or(msg.poll_creation_message_v2.as_option())
        .or(msg.poll_creation_message_v3.as_option())
        .or(msg.poll_creation_message_v5.as_option())
        .or(msg.poll_creation_message_v6.as_option())
}

fn poll_secret(full_proto: &wa::Message, base: &wa::Message) -> Option<Vec<u8>> {
    full_proto
        .message_context_info
        .as_option()
        .or(base.message_context_info.as_option())
        .and_then(|c| c.message_secret.as_deref())
        .or_else(|| poll_definition(base)?.enc_key.as_deref())
        .filter(|s| s.len() == 32)
        .map(|s| s.to_vec())
}

fn is_forwarded_ctx(ctx: Option<&wa::ContextInfo>) -> bool {
    ctx.is_some_and(|c| c.is_forwarded == Some(true) || c.forwarding_score.unwrap_or(0) > 0)
}

fn context_mentions(ctx: Option<&wa::ContextInfo>) -> (Vec<String>, bool) {
    let Some(c) = ctx else {
        return (Vec::new(), false);
    };
    let jids = c
        .mentioned_jid
        .iter()
        .map(|j| strip_device_suffix(j))
        .collect();
    let all = c.non_jid_mentions.is_some_and(|bits| bits & 1 != 0);
    (jids, all)
}

fn mentions_target_me(db: &Archive, mentioned_jids: &[String], me_jids: &[&str]) -> bool {
    if me_jids.is_empty() || mentioned_jids.is_empty() {
        return false;
    }
    let me_tags: Vec<String> = me_jids
        .iter()
        .map(|j| jid_user_tag(j))
        .filter(|t| !t.is_empty())
        .collect();
    for raw in mentioned_jids {
        let raw_tag = jid_user_tag(raw);
        if me_tags.iter().any(|mt| mt == &raw_tag) {
            return true;
        }
        if let Some(resolved) = db.resolve_lid(raw) {
            let res_tag = jid_user_tag(&resolved);
            if me_tags.iter().any(|mt| mt == &res_tag) {
                return true;
            }
        }
    }
    false
}

fn extract_message_fields(
    base: &wa::Message,
    full_proto: &wa::Message,
    msg_id: &str,
    thumbs_dir: &Path,
) -> Option<ExtractedMessage> {
    let view_once = full_proto.is_view_once();
    let ephemeral_secs = full_proto.get_ephemeral_expiration();

    // Handle history-stored FutureProof editedMessage wrapper seamlessly.
    let (effective, edited) = if let Some(inner) = full_proto
        .edited_message
        .as_option()
        .and_then(|fp| fp.message.as_option())
    {
        if let Some(pm) = inner.protocol_message.as_option()
            && let Some(ed) = pm.edited_message.as_option()
        {
            (ed.get_base_message(), true)
        } else {
            (inner.get_base_message(), true)
        }
    } else {
        (base, false)
    };

    if let Some(text) = effective.text_content() {
        let ctx = effective
            .extended_text_message
            .as_option()
            .and_then(|ext| ext.context_info.as_option());
        let quote = ctx.and_then(extract_quote);
        let (mentioned_jids, mention_all) = context_mentions(ctx);
        return Some(ExtractedMessage {
            kind: MessageKind::Text,
            body: text.to_owned(),
            quote,
            media: None,
            raw_proto: None,
            edited,
            view_once,
            forwarded: is_forwarded_ctx(ctx),
            mentioned_jids,
            mention_all,
            ephemeral_secs,
            poll: None,
            location: None,
            contact: None,
        });
    }
    if let Some(img) = effective.image_message.as_option() {
        let ctx = img.context_info.as_option();
        let quote = ctx.and_then(extract_quote);
        let (mentioned_jids, mention_all) = context_mentions(ctx);
        let caption = if view_once {
            String::new()
        } else {
            img.caption.clone().unwrap_or_default()
        };
        let thumb_path = if view_once {
            None
        } else {
            img.jpeg_thumbnail
                .as_deref()
                .and_then(|b| save_embedded_thumb(thumbs_dir, msg_id, b))
        };
        let meta = MediaMeta {
            file_name: None,
            mime: img.mimetype.clone(),
            size: img.file_length,
            local_path: None,
            thumb_path,
            has_download_key: !view_once,
        };
        return Some(ExtractedMessage {
            kind: MessageKind::Image,
            body: caption,
            quote,
            media: Some(meta),
            raw_proto: (!view_once).then(|| full_proto.encode_to_vec()),
            edited,
            view_once,
            forwarded: is_forwarded_ctx(ctx),
            mentioned_jids,
            mention_all,
            ephemeral_secs,
            poll: None,
            location: None,
            contact: None,
        });
    }
    if let Some(st) = effective.sticker_message.as_option() {
        let ctx = st.context_info.as_option();
        let quote = ctx.and_then(extract_quote);
        let (mentioned_jids, mention_all) = context_mentions(ctx);
        let meta = MediaMeta {
            file_name: None,
            mime: st
                .mimetype
                .clone()
                .or_else(|| Some("image/webp".to_owned())),
            size: st.file_length,
            local_path: None,
            thumb_path: None,
            has_download_key: true,
        };
        return Some(ExtractedMessage {
            kind: MessageKind::Sticker,
            body: String::new(),
            quote,
            media: Some(meta),
            raw_proto: Some(full_proto.encode_to_vec()),
            edited,
            view_once: false,
            forwarded: is_forwarded_ctx(ctx),
            mentioned_jids,
            mention_all,
            ephemeral_secs,
            poll: None,
            location: None,
            contact: None,
        });
    }
    if let Some(doc) = effective.document_message.as_option() {
        let ctx = doc.context_info.as_option();
        let quote = ctx.and_then(extract_quote);
        let (mentioned_jids, mention_all) = context_mentions(ctx);
        let caption = doc.caption.clone().unwrap_or_default();
        let meta = MediaMeta {
            file_name: doc.file_name.clone().or_else(|| doc.title.clone()),
            mime: doc.mimetype.clone(),
            size: doc.file_length,
            local_path: None,
            thumb_path: None,
            has_download_key: true,
        };
        return Some(ExtractedMessage {
            kind: MessageKind::Document,
            body: caption,
            quote,
            media: Some(meta),
            raw_proto: Some(full_proto.encode_to_vec()),
            edited,
            view_once: false,
            forwarded: is_forwarded_ctx(ctx),
            mentioned_jids,
            mention_all,
            ephemeral_secs,
            poll: None,
            location: None,
            contact: None,
        });
    }
    if let Some(aud) = effective.audio_message.as_option() {
        let ctx = aud.context_info.as_option();
        let quote = ctx.and_then(extract_quote);
        let (mentioned_jids, mention_all) = context_mentions(ctx);
        let meta = MediaMeta {
            file_name: Some("pesan-suara.ogg".into()),
            mime: aud.mimetype.clone(),
            size: aud.file_length,
            local_path: None,
            thumb_path: None,
            has_download_key: !view_once,
        };
        return Some(ExtractedMessage {
            kind: MessageKind::Audio,
            body: String::new(),
            quote,
            media: Some(meta),
            raw_proto: (!view_once).then(|| full_proto.encode_to_vec()),
            edited,
            view_once,
            forwarded: is_forwarded_ctx(ctx),
            mentioned_jids,
            mention_all,
            ephemeral_secs,
            poll: None,
            location: None,
            contact: None,
        });
    }
    if let Some(vid) = effective.video_message.as_option() {
        let ctx = vid.context_info.as_option();
        let quote = ctx.and_then(extract_quote);
        let (mentioned_jids, mention_all) = context_mentions(ctx);
        let caption = if view_once {
            String::new()
        } else {
            vid.caption.clone().unwrap_or_default()
        };
        let thumb_path = if view_once {
            None
        } else {
            vid.jpeg_thumbnail
                .as_deref()
                .and_then(|b| save_embedded_thumb(thumbs_dir, msg_id, b))
        };
        let meta = MediaMeta {
            file_name: None,
            mime: vid.mimetype.clone(),
            size: vid.file_length,
            local_path: None,
            thumb_path,
            has_download_key: !view_once,
        };
        return Some(ExtractedMessage {
            kind: MessageKind::Video,
            body: caption,
            quote,
            media: Some(meta),
            raw_proto: (!view_once).then(|| full_proto.encode_to_vec()),
            edited,
            view_once,
            forwarded: is_forwarded_ctx(ctx),
            mentioned_jids,
            mention_all,
            ephemeral_secs,
            poll: None,
            location: None,
            contact: None,
        });
    }
    if let Some(poll) = poll_definition(effective) {
        let ctx = poll.context_info.as_option();
        let quote = ctx.and_then(extract_quote);
        let (mentioned_jids, mention_all) = context_mentions(ctx);
        let question = poll
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Polling")
            .to_owned();
        let options: Vec<String> = poll
            .options
            .iter()
            .filter_map(|o| o.option_name.as_deref().map(str::trim))
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if !options.is_empty() {
            let selectable = poll.selectable_options_count.unwrap_or(0);
            let secret = poll_secret(full_proto, effective);
            return Some(ExtractedMessage {
                kind: MessageKind::Poll,
                body: question.clone(),
                quote,
                media: None,
                raw_proto: None,
                edited,
                view_once: false,
                forwarded: is_forwarded_ctx(ctx),
                mentioned_jids,
                mention_all,
                ephemeral_secs,
                poll: Some(ExtractedPoll {
                    question,
                    selectable,
                    options,
                    secret,
                }),
                location: None,
                contact: None,
            });
        }
    }
    if let Some(loc) = effective.location_message.as_option() {
        let ctx = loc.context_info.as_option();
        let quote = ctx.and_then(extract_quote);
        let (mentioned_jids, mention_all) = context_mentions(ctx);
        let lat = loc.degrees_latitude.unwrap_or(0.0);
        let lon = loc.degrees_longitude.unwrap_or(0.0);
        let name = loc
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("{lat:.5}, {lon:.5}"));
        let address = loc.address.clone().unwrap_or_default();
        let caption = loc.comment.clone().unwrap_or_default();
        return Some(ExtractedMessage {
            kind: MessageKind::Location,
            body: caption,
            quote,
            media: None,
            raw_proto: None,
            edited,
            view_once: false,
            forwarded: is_forwarded_ctx(ctx),
            mentioned_jids,
            mention_all,
            ephemeral_secs,
            poll: None,
            location: Some(LocationData {
                lat,
                lon,
                name,
                address,
            }),
            contact: None,
        });
    }
    if let Some(live) = effective.live_location_message.as_option() {
        let ctx = live.context_info.as_option();
        let quote = ctx.and_then(extract_quote);
        let (mentioned_jids, mention_all) = context_mentions(ctx);
        let lat = live.degrees_latitude.unwrap_or(0.0);
        let lon = live.degrees_longitude.unwrap_or(0.0);
        let caption = live.caption.clone().unwrap_or_default();
        return Some(ExtractedMessage {
            kind: MessageKind::Location,
            body: caption,
            quote,
            media: None,
            raw_proto: None,
            edited,
            view_once: false,
            forwarded: is_forwarded_ctx(ctx),
            mentioned_jids,
            mention_all,
            ephemeral_secs,
            poll: None,
            location: Some(LocationData {
                lat,
                lon,
                name: "Lokasi Terkini".into(),
                address: format!("{lat:.5}, {lon:.5}"),
            }),
            contact: None,
        });
    }
    if let Some(contact) = effective.contact_message.as_option() {
        let ctx = contact.context_info.as_option();
        let quote = ctx.and_then(extract_quote);
        let (mentioned_jids, mention_all) = context_mentions(ctx);
        let display_name = contact
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Kontak")
            .to_owned();
        let phone = extract_vcard_phone(contact.vcard.as_deref().unwrap_or(""));
        return Some(ExtractedMessage {
            kind: MessageKind::Contact,
            body: String::new(),
            quote,
            media: None,
            raw_proto: None,
            edited,
            view_once: false,
            forwarded: is_forwarded_ctx(ctx),
            mentioned_jids,
            mention_all,
            ephemeral_secs,
            poll: None,
            location: None,
            contact: Some(ContactCardData {
                display_name,
                phone,
            }),
        });
    }
    if let Some(arr) = effective.contacts_array_message.as_option() {
        let ctx = arr.context_info.as_option();
        let quote = ctx.and_then(extract_quote);
        let (mentioned_jids, mention_all) = context_mentions(ctx);
        let first = arr.contacts.first();
        let display_name = arr
            .display_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| first.and_then(|c| c.display_name.as_deref()))
            .unwrap_or("Kontak")
            .to_owned();
        let phone = first
            .and_then(|c| c.vcard.as_deref())
            .map(extract_vcard_phone)
            .unwrap_or_default();
        return Some(ExtractedMessage {
            kind: MessageKind::Contact,
            body: String::new(),
            quote,
            media: None,
            raw_proto: None,
            edited,
            view_once: false,
            forwarded: is_forwarded_ctx(ctx),
            mentioned_jids,
            mention_all,
            ephemeral_secs,
            poll: None,
            location: None,
            contact: Some(ContactCardData {
                display_name,
                phone,
            }),
        });
    }
    None
}

fn parse_history_chunk(compressed: &[u8], thumbs_dir: &Path) -> Result<ParsedHistory, String> {
    let mut stream = HistorySyncStream::new(compressed, MAX_DECOMPRESSED);
    let mut chats = Vec::new();
    while let Some(conv) = stream.next_conversation().map_err(|e| e.to_string())? {
        let jid = strip_device_suffix(&conv.id);
        if jid == "status@broadcast" || jid.ends_with("@newsletter") {
            continue;
        }
        let lid_jid = conv
            .lid_jid
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(strip_device_suffix);
        let pn_jid = conv
            .pn_jid
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(strip_device_suffix);
        let name = conv
            .name
            .clone()
            .or_else(|| conv.display_name.clone())
            .filter(|s| !s.trim().is_empty());
        let unread = conv.unread_count.unwrap_or(0);
        let ephemeral_secs = conv.ephemeral_expiration.unwrap_or(0);
        let mut messages = Vec::new();
        for entry in &conv.messages {
            let Some(info) = entry.message.as_option() else {
                continue;
            };
            let Some(key) = info.key.as_option() else {
                continue;
            };
            let Some(id) = key.id.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(proto) = info.message.as_option() else {
                continue;
            };
            let base = proto.get_base_message();
            let Some(ext) = extract_message_fields(base, proto, id, thumbs_dir) else {
                continue;
            };
            let from_me = key.from_me.unwrap_or(false);
            let raw_sender = info
                .participant
                .as_deref()
                .filter(|s| !s.is_empty())
                .or_else(|| key.participant.as_deref().filter(|s| !s.is_empty()))
                .or_else(|| key.remote_jid.as_deref().filter(|s| !s.is_empty()))
                .unwrap_or(&jid);
            let sender_jid = strip_device_suffix(raw_sender);
            let sender_name = if from_me {
                "Saya".to_owned()
            } else if let Some(push) = info.push_name.clone().filter(|s| !s.is_empty()) {
                push
            } else if jid.ends_with("@g.us") && sender_jid == jid {
                "Anggota".to_owned()
            } else {
                short_jid(&sender_jid)
            };
            let ts = info.message_timestamp.unwrap_or(0) as i64;
            let hist_status = match info.status {
                Some(wa::web_message_info::Status::READ)
                | Some(wa::web_message_info::Status::PLAYED) => MessageStatus::Read,
                Some(wa::web_message_info::Status::DELIVERY_ACK) => MessageStatus::Delivered,
                Some(wa::web_message_info::Status::PENDING) => MessageStatus::Pending,
                _ => MessageStatus::Sent,
            };
            messages.push((
                ChatMessage {
                    id: id.to_owned(),
                    chat_jid: jid.clone(),
                    sender_jid,
                    sender_name,
                    from_me,
                    ts,
                    kind: ext.kind,
                    body: ext.body,
                    quote: ext.quote,
                    reactions: String::new(),
                    media: ext.media,
                    status: hist_status,
                    edited: ext.edited,
                    deleted: false,
                    view_once: ext.view_once,
                    mentions_me: false,
                    starred: info.starred.unwrap_or(false),
                    forwarded: ext.forwarded,
                    poll: None,
                    location: ext.location,
                    contact: ext.contact,
                },
                ext.raw_proto,
                ext.mentioned_jids,
                ext.mention_all,
                ext.poll,
            ));
        }
        chats.push(ParsedHistoryChat {
            jid,
            lid_jid,
            pn_jid,
            name,
            unread,
            ephemeral_secs,
            messages,
        });
    }
    let rem = stream.remainder().map_err(|e| e.to_string())?;
    let push_names = rem
        .pushnames
        .iter()
        .filter_map(|p| Some((strip_device_suffix(p.id.as_deref()?), p.pushname.clone()?)))
        .collect();
    let lids = rem
        .phone_number_to_lid_mappings
        .iter()
        .filter_map(|m| {
            Some((
                strip_device_suffix(m.lid_jid.as_deref()?),
                strip_device_suffix(m.pn_jid.as_deref()?),
            ))
        })
        .collect();
    Ok(ParsedHistory {
        chats,
        push_names,
        lids,
    })
}

/// Creates a tiny (160x100) demo BMP image in the demo folder so `--demo` shows inline photo thumbnails.
fn ensure_demo_sample_image(data_dir: &Path) -> Option<PathBuf> {
    let path = data_dir.join("demo-wireframe.bmp");
    if path.is_file() {
        return Some(path);
    }
    std::fs::create_dir_all(data_dir).ok()?;
    let (w, h) = (160u32, 100u32);
    let row_bytes = w * 3;
    let pixel_bytes = row_bytes * h;
    let file_size = 54 + pixel_bytes;
    let mut bmp = Vec::with_capacity(file_size as usize);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&54u32.to_le_bytes());
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&(w as i32).to_le_bytes());
    bmp.extend_from_slice(&(h as i32).to_le_bytes());
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&24u16.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&pixel_bytes.to_le_bytes());
    bmp.extend_from_slice(&2835i32.to_le_bytes());
    bmp.extend_from_slice(&2835i32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    for y in 0..h {
        let v = (h - 1 - y) as f32 / h as f32;
        for x in 0..w {
            let u = x as f32 / w as f32;
            let in_card = u > 0.10 && u < 0.90 && v > 0.14 && v < 0.86;
            let in_bar = u > 0.16 && u < 0.56 && v > 0.28 && v < 0.42;
            let in_bar2 = u > 0.16 && u < 0.78 && v > 0.52 && v < 0.66;
            let (r, g, b) = if in_bar {
                (0u8, 168u8, 132u8)
            } else if in_bar2 {
                (56u8, 72u8, 88u8)
            } else if in_card {
                (28u8, 36u8, 44u8)
            } else {
                (
                    (12.0 + 18.0 * u) as u8,
                    (78.0 + 90.0 * (1.0 - v)) as u8,
                    (66.0 + 68.0 * (1.0 - v)) as u8,
                )
            };
            bmp.push(b);
            bmp.push(g);
            bmp.push(r);
        }
    }
    std::fs::write(&path, bmp).ok()?;
    Some(path)
}

/// Creates a tiny (128x128) transparent `.webp` sticker badge for `--demo` mode,
/// exercising the exact pure-Rust WebP sticker decoder used for live WhatsApp stickers.
fn ensure_demo_sample_sticker(data_dir: &Path) -> Option<PathBuf> {
    let path = data_dir.join("demo-sticker.webp");
    if path.is_file() {
        return Some(path);
    }
    std::fs::create_dir_all(data_dir).ok()?;
    let (w, h) = (128u32, 128u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    let cx = 64.0f32;
    let cy = 62.0f32;
    for y in 0..h {
        let py = y as f32 + 0.5;
        for x in 0..w {
            let px = x as f32 + 0.5;
            let dx = px - cx;
            let dy = py - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            // Speech-bubble sticker silhouette with crisp white border + smiling mascot
            let in_tail = px > 14.0
                && px < 44.0
                && py > 84.0
                && py < 114.0
                && (py - px) > 50.0
                && (px + py) < 142.0;
            let in_outer = dist <= 56.0 || in_tail;
            let in_inner = dist <= 49.0;
            let left_eye = ((px - 46.0).powi(2) + (py - 50.0).powi(2)).sqrt() <= 6.2;
            let right_eye = ((px - 82.0).powi(2) + (py - 50.0).powi(2)).sqrt() <= 6.2;
            let smile_r = ((px - 64.0).powi(2) + (py - 58.0).powi(2)).sqrt();
            let in_smile = py > 64.0 && smile_r >= 17.5 && smile_r <= 24.5;
            let (r, g, b, a) = if left_eye || right_eye || in_smile {
                (255u8, 255u8, 255u8, 255u8)
            } else if in_inner {
                let t = (py / 128.0).clamp(0.0, 1.0);
                (
                    (12.0 * (1.0 - t)) as u8,
                    (195.0 - 42.0 * t) as u8,
                    (148.0 - 30.0 * t) as u8,
                    255u8,
                )
            } else if in_outer {
                (245u8, 248u8, 250u8, 255u8)
            } else {
                (0u8, 0u8, 0u8, 0u8)
            };
            rgba.push(r);
            rgba.push(g);
            rgba.push(b);
            rgba.push(a);
        }
    }
    let mut file = std::fs::File::create(&path).ok()?;
    let enc = image_webp::WebPEncoder::new(&mut file);
    enc.encode(&rgba, w, h, image_webp::ColorType::Rgba8).ok()?;
    Some(path)
}

/// Generates a crisp 72x72 demo avatar BMP (gradient backdrop + stylized silhouette) for `--demo`.
fn ensure_demo_avatar(
    data_dir: &Path,
    fname: &str,
    bg: (u8, u8, u8),
    fg: (u8, u8, u8),
) -> Option<PathBuf> {
    let dir = data_dir.join("avatars");
    let path = dir.join(fname);
    if path.is_file() {
        return Some(path);
    }
    std::fs::create_dir_all(&dir).ok()?;
    let (w, h) = (72u32, 72u32);
    let pixel_bytes = w * h * 3;
    let file_size = 54 + pixel_bytes;
    let mut bmp = Vec::with_capacity(file_size as usize);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&54u32.to_le_bytes());
    bmp.extend_from_slice(&40u32.to_le_bytes());
    bmp.extend_from_slice(&(w as i32).to_le_bytes());
    bmp.extend_from_slice(&(h as i32).to_le_bytes());
    bmp.extend_from_slice(&1u16.to_le_bytes());
    bmp.extend_from_slice(&24u16.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&pixel_bytes.to_le_bytes());
    bmp.extend_from_slice(&2835i32.to_le_bytes());
    bmp.extend_from_slice(&2835i32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    for y in 0..h {
        let py = (h - 1 - y) as f32 + 0.5;
        for x in 0..w {
            let px = x as f32 + 0.5;
            let head = ((px - 36.0).powi(2) + (py - 26.0).powi(2)).sqrt() <= 11.5;
            let body = ((px - 36.0) / 20.0).powi(2) + ((py - 60.0) / 17.0).powi(2) <= 1.0;
            let t = py / 72.0;
            let (r, g, b) = if head || body {
                fg
            } else {
                (
                    (bg.0 as f32 * (1.15 - 0.35 * t)).clamp(0.0, 255.0) as u8,
                    (bg.1 as f32 * (1.15 - 0.35 * t)).clamp(0.0, 255.0) as u8,
                    (bg.2 as f32 * (1.15 - 0.35 * t)).clamp(0.0, 255.0) as u8,
                )
            };
            bmp.push(b);
            bmp.push(g);
            bmp.push(r);
        }
    }
    std::fs::write(&path, bmp).ok()?;
    Some(path)
}

/// Scans WhatsLite's local data directory for disk footprint breakdown without holding file handles.
pub fn scan_storage_stats(data_dir: &Path) -> StorageStats {
    let mut stats = StorageStats::default();
    for sub in ["downloads", "thumbs", "pasted"] {
        let (b, c) = dir_size_and_count(&data_dir.join(sub));
        stats.media_bytes = stats.media_bytes.saturating_add(b);
        stats.media_files = stats.media_files.saturating_add(c);
    }
    let (ab, ac) = dir_size_and_count(&data_dir.join("avatars"));
    stats.avatar_bytes = ab;
    stats.avatar_files = ac;

    let (sb, sc) = dir_size_and_count(&data_dir.join("stickers"));
    stats.sticker_cache_bytes = sb;
    stats.sticker_cache_files = sc;

    let (fb, fc) = dir_size_and_count(&data_dir.join("fav_stickers"));
    stats.fav_sticker_bytes = fb;
    stats.fav_sticker_files = fc;

    for db_name in [
        "archive.db",
        "archive.db-wal",
        "archive.db-shm",
        "demo_archive.db",
        "demo_archive.db-wal",
        "demo_archive.db-shm",
        "session.db",
        "session.db-wal",
        "session.db-shm",
    ] {
        if let Ok(meta) = std::fs::metadata(data_dir.join(db_name)) {
            stats.db_bytes = stats.db_bytes.saturating_add(meta.len());
        }
    }
    stats.total_bytes = stats
        .media_bytes
        .saturating_add(stats.avatar_bytes)
        .saturating_add(stats.sticker_cache_bytes)
        .saturating_add(stats.fav_sticker_bytes)
        .saturating_add(stats.db_bytes);
    stats
}

fn dir_size_and_count(dir: &Path) -> (u64, u32) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut bytes = 0u64;
    let mut count = 0u32;
    for entry in rd.flatten() {
        let p = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                bytes = bytes.saturating_add(meta.len());
                count = count.saturating_add(1);
            } else if meta.is_dir() {
                let (sb, sc) = dir_size_and_count(&p);
                bytes = bytes.saturating_add(sb);
                count = count.saturating_add(sc);
            }
        }
    }
    (bytes, count)
}

fn clear_dir_files(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut freed = 0u64;
    for entry in rd.flatten() {
        let p = entry.path();
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                let len = meta.len();
                if std::fs::remove_file(&p).is_ok() {
                    freed = freed.saturating_add(len);
                }
            } else if meta.is_dir() {
                freed = freed.saturating_add(clear_dir_files(&p));
                let _ = std::fs::remove_dir(&p);
            }
        }
    }
    freed
}

/// Safely removes cached files for `scope` while strictly preserving SQLite databases and `fav_stickers/`.
pub fn clear_cache_dirs(data_dir: &Path, scope: CacheClearScope) -> u64 {
    let mut freed = 0u64;
    match scope {
        CacheClearScope::Media => {
            for sub in ["downloads", "thumbs", "pasted"] {
                freed = freed.saturating_add(clear_dir_files(&data_dir.join(sub)));
            }
        }
        CacheClearScope::Avatars => {
            freed = freed.saturating_add(clear_dir_files(&data_dir.join("avatars")));
        }
        CacheClearScope::AllCache => {
            for sub in ["downloads", "thumbs", "pasted", "avatars", "stickers"] {
                freed = freed.saturating_add(clear_dir_files(&data_dir.join(sub)));
            }
        }
    }
    freed
}

/// Resolves the per-user data directory (`%LOCALAPPDATA%\WhatsLite` on Windows).
/// Automatically migrates an existing `ZapLite` data folder so previously linked sessions & chats stay intact.
pub fn default_data_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.is_empty()
    {
        let root = Path::new(&local);
        let target = root.join("WhatsLite");
        let legacy = root.join("ZapLite");
        if !target.exists() && legacy.exists() {
            let _ = std::fs::rename(&legacy, &target);
        }
        return target;
    }
    PathBuf::from(".whatslite-data")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_backend_boots_and_persists_messages() {
        let dir = tempfile::tempdir().unwrap();
        let woke = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let woke_clone = Arc::clone(&woke);
        let mut handle = BackendHandle::spawn(
            dir.path().to_path_buf(),
            true,
            Arc::new(move || {
                woke_clone.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }),
        );

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut initial = Vec::new();
        while std::time::Instant::now() < deadline {
            initial.extend(handle.drain_events());
            if initial
                .iter()
                .any(|e| matches!(e, UiEvent::ChatsLoaded(chats) if chats.len() >= 4))
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            initial
                .iter()
                .any(|e| matches!(e, UiEvent::ChatsLoaded(chats) if chats.len() >= 4))
        );

        // Verify v0.6.0 backend commands: starred, fav stickers, poll vote, info, timer, forward.
        handle.send(BackendCmd::LoadStarredMessages);
        handle.send(BackendCmd::LoadFavStickers);
        handle.send(BackendCmd::LoadChatInfo {
            chat_jid: "120363000099@g.us".into(),
        });
        handle.send(BackendCmd::VotePoll {
            chat_jid: "120363000099@g.us".into(),
            msg_id: "demo-poll".into(),
            option_index: 1,
        });
        handle.send(BackendCmd::SetDisappearingTimer {
            chat_jid: "62811100001@s.whatsapp.net".into(),
            secs: 86_400,
        });
        std::thread::sleep(Duration::from_millis(200));
        let v06 = handle.drain_events();
        assert!(v06.iter().any(|e| matches!(e, UiEvent::StarredMessagesLoaded(v) if !v.is_empty())));
        assert!(v06.iter().any(|e| matches!(e, UiEvent::FavStickersLoaded(v) if !v.is_empty())));
        assert!(v06.iter().any(|e| matches!(e, UiEvent::ChatInfoLoaded(i) if i.chat_jid == "120363000099@g.us" && !i.members.is_empty())));
        assert!(v06.iter().any(|e| matches!(e, UiEvent::PollUpdated { msg_id, .. } if msg_id == "demo-poll")));

        // Verify v1.0.0 backend commands: storage inspect/clear, deep-link open, older history, HD document send.
        handle.send(BackendCmd::InspectStorage);
        handle.send(BackendCmd::OpenDeepLink {
            phone: "0812-3456-7890".into(),
            prefill_text: Some("Halo dari link".into()),
        });
        handle.send(BackendCmd::RequestOlderHistory {
            chat_jid: "62811100001@s.whatsapp.net".into(),
        });
        let sample_png = dir.path().join("hd-photo.png");
        std::fs::write(&sample_png, b"\x89PNG\r\n\x1a\n1234").unwrap();
        handle.send(BackendCmd::SendFile {
            chat_jid: "62811100001@s.whatsapp.net".into(),
            path: sample_png,
            caption: "Foto asli HD".into(),
            as_document: true,
        });
        std::thread::sleep(Duration::from_millis(250));
        let v10 = handle.drain_events();
        assert!(v10.iter().any(|e| matches!(e, UiEvent::StorageStatsLoaded(s) if s.total_bytes > 0)));
        assert!(v10.iter().any(|e| matches!(
            e,
            UiEvent::OpenChatWithDraft { chat_jid, prefill_text }
                if chat_jid == "6281234567890@s.whatsapp.net"
                && prefill_text.as_deref() == Some("Halo dari link")
        )));
        assert!(v10.iter().any(|e| matches!(
            e,
            UiEvent::HistorySynced { chat_jid: Some(c), added_messages }
                if c == "62811100001@s.whatsapp.net" && *added_messages == 6
        )));
        assert!(v10.iter().any(|e| matches!(
            e,
            UiEvent::MessageIncoming { message, .. }
                if message.kind == MessageKind::Document && message.body == "Foto asli HD"
        )));

        handle.send(BackendCmd::ClearCache(CacheClearScope::AllCache));
        std::thread::sleep(Duration::from_millis(200));
        let cleared = handle.drain_events();
        assert!(cleared.iter().any(|e| matches!(e, UiEvent::StorageStatsLoaded(_))));

        handle.send(BackendCmd::SendText {
            chat_jid: "62811100001@s.whatsapp.net".into(),
            text: "Tes kirim pesan ringan".into(),
            reply_to: None,
            mentions: Vec::new(),
        });
        std::thread::sleep(Duration::from_millis(200));
        let after = handle.drain_events();
        assert!(after.iter().any(|e| matches!(
            e,
            UiEvent::MessageIncoming { message, .. } if message.body == "Tes kirim pesan ringan"
        )));

        // Verify edit, revoke, and delete-for-me flow cleanly in demo mode.
        handle.send(BackendCmd::EditMessage {
            chat_jid: "62811100001@s.whatsapp.net".into(),
            msg_id: "demo-2".into(),
            new_text: "Pesan demo sudah diedit".into(),
        });
        handle.send(BackendCmd::DeleteMessageForEveryone {
            chat_jid: "62811100001@s.whatsapp.net".into(),
            msg_id: "demo-1".into(),
        });
        handle.send(BackendCmd::DeleteMessageForMe {
            chat_jid: "62811100001@s.whatsapp.net".into(),
            msg_id: "demo-3".into(),
            sender_jid: "62811100001@s.whatsapp.net".into(),
            from_me: false,
            ts: 0,
        });
        std::thread::sleep(Duration::from_millis(250));
        let ops = handle.drain_events();
        assert!(ops.iter().any(|e| matches!(
            e,
            UiEvent::MessageEdited { msg_id, new_body, .. }
                if msg_id == "demo-2" && new_body == "Pesan demo sudah diedit"
        )));
        assert!(ops.iter().any(|e| matches!(
            e,
            UiEvent::MessageRevoked { msg_id, .. } if msg_id == "demo-1"
        )));
        assert!(ops.iter().any(|e| matches!(
            e,
            UiEvent::MessageDeletedLocal { msg_id, .. } if msg_id == "demo-3"
        )));
        handle.shutdown();
    }

    #[test]
    #[ignore = "live network check for QR generation and Muat Ulang QR"]
    fn live_qr_generates_and_regenerates_on_relink() {
        let dir = tempfile::tempdir().unwrap();
        let mut handle = BackendHandle::spawn(dir.path().to_path_buf(), false, Arc::new(|| {}));

        let wait_for_qr = |h: &BackendHandle| -> Option<usize> {
            let deadline = std::time::Instant::now() + Duration::from_secs(15);
            while std::time::Instant::now() < deadline {
                for ev in h.drain_events() {
                    if let UiEvent::LinkChanged(LinkState::QrCode(payload)) = ev {
                        return Some(payload.len());
                    }
                    if let UiEvent::Error(err) = ev {
                        panic!("unexpected backend error during QR check: {err}");
                    }
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            None
        };

        let first_len = wait_for_qr(&handle).expect("initial QR code should arrive");
        assert!(first_len > 20);

        handle.send(BackendCmd::Relink {
            reset_session: true,
        });
        let second_len = wait_for_qr(&handle).expect("QR code after Muat Ulang QR should arrive");
        assert!(second_len > 20);
        handle.shutdown();
    }
}
