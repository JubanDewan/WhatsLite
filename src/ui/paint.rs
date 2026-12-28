//! Direct2D + DirectWrite double-buffered UI renderer:
//! - Full-color native Windows Segoe UI Emoji (0 MB bundled font assets)
//! - Strict axis-aligned clipping (`push_clip` / `pop_clip`) so scrolled content never overlaps headers
//! - Virtualized chat list & message bubbles with accurate DirectWrite text measurement

use std::collections::HashMap;
use std::path::Path;

use qrcode::{Color as QrColor, QrCode};
use windows_sys::Win32::Foundation::{COLORREF, RECT};
use windows_sys::Win32::Graphics::Gdi::HDC;

use crate::model::{
    AppearanceConfig, CacheClearScope, CensorKind, CensorRect, ChatFilter, ChatInfoDetails,
    ChatMessage, ChatSummary, EditTarget, FavSticker, GalleryItem, GalleryTab, GroupMember,
    LinkState, MessageKind, MessageStatus, PendingFile, PickerTab, Quote, StorageStats,
    VoicePlaybackState, format_bytes, format_date_divider, format_duration_ms,
    format_ephemeral_duration, format_short_time, local_day_key, name_initials, short_jid,
};
use crate::richtext::{RichText, parse_whatsapp_text};
use crate::ui::d2d::{D2dRenderer, FrameCanvas, HAlign, TextStyle, VAlign};
use crate::ui::theme::{Palette, rgb};

/// Curated full-color emoji grid rendered via native Windows Segoe UI Emoji (0 KB bundled assets).
pub const PICKER_EMOJIS: &[&str] = &[
    "😀", "😃", "😄", "😁", "😂", "🤣", "😊", "😇",
    "🥰", "😍", "😘", "😋", "😎", "🤩", "🤔", "🤨",
    "😐", "🙄", "😏", "😮", "😢", "😭", "😤", "😡",
    "😱", "🤯", "😴", "🤒", "🥳", "🤗", "🤭", "🤫",
    "👍", "👎", "👌", "✌️", "🤞", "👏", "🙌", "🙏",
    "🤝", "💪", "❤️", "🧡", "💛", "💚", "💙", "💜",
    "🔥", "✨", "⭐", "🎉", "🎊", "💯", "✅", "❌",
    "⚠️", "📌", "📎", "☕", "🍕", "🚀", "💻", "🎵",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    SelectChat(usize),
    SelectFilter(ChatFilter),
    SelectSearchHit(usize),
    SelectStarredHit(usize),
    ClearSearchHits,
    LoadOlder,
    ClickSend,
    ClickAttach,
    ClickTray,
    ClickLogout,
    ClickRelink,
    ClickPairPhone,
    ClickDismissNotice,
    ClickCancelReply,
    ClickCancelEdit,
    ClickRemovePending(usize),
    ClickClearPending,
    ClickShowOfflineChats,
    ClickAttachment(usize),
    ClickQuote(usize),
    ClickJumpToBottom,
    ClickSettingsMenu,
    ClickToggleGallery,
    ClickCloseGallery,
    SelectGalleryTab(GalleryTab),
    ActivateGalleryItem(usize),
    JumpToGalleryMsg(usize),
    PickMention(usize),
    ClickToggleSidebar,
    ClickToggleInChatSearch,
    ClickInChatPrev,
    ClickInChatNext,
    ClickCloseInChatSearch,
    ClickToggleNewChat,
    ClickSubmitNewChat,
    ClickOpenSelfChat,
    // v0.6.0 actions
    ClickVoicePlay(usize),
    ClickVoiceSpeed,
    ClickPollOption(usize, usize),
    ClickLocation(usize),
    ClickContactStartChat(usize),
    ClickToggleEmojiPicker,
    SelectPickerTab(PickerTab),
    PickEmoji(usize),
    PickFavSticker(usize),
    ClickClosePicker,
    ClickOpenChatInfo,
    ClickCloseChatInfo,
    SetChatTimer(u32),
    ClickCopyInviteLink,
    ClickInfoPin,
    ClickInfoMute,
    ClickInfoArchive,
    ClickInfoOpenGallery,
    ClickForwardTarget(usize),
    ClickCloseForwardModal,
    ClickLightboxZoomIn,
    ClickLightboxZoomOut,
    ClickLightboxZoomReset,
    ClickLightboxCopy,
    ClickLightboxSave,
    ClickLightboxOpenExternal,
    ClickCloseLightbox,
    // v0.7.0 screenshot censor actions
    ClickCensorPending(usize),
    SetCensorKind(CensorKind),
    ClickCensorUndo,
    ClickCensorClear,
    ClickCensorApply,
    ClickCensorCancel,
    // v1.0.0 actions
    RequestOlderFromPhone,
    ClickCopyPairCode,
    ClickBackToQr,
    ClickTogglePendingHd,
    ClickCloseStorage,
    ClickClearCache(CacheClearScope),
    ClickRefreshStorage,
    ClickOpenDataFolder,
    ClickInfoMarkUnread,
}

#[derive(Clone, Copy)]
pub struct HitRegion {
    pub rect: RECT,
    pub action: UiAction,
}

#[derive(Clone)]
pub struct LinkHit {
    pub rect: RECT,
    pub url: String,
}

#[derive(Clone, Copy)]
pub struct BubbleHit {
    pub rect: RECT,
    pub msg_index: usize,
}

#[derive(Clone, Copy)]
pub struct ChatRowHit {
    pub rect: RECT,
    pub chat_index: usize,
}

#[derive(Clone, Copy)]
pub struct FavStickerHit {
    pub rect: RECT,
    pub idx: usize,
}

#[derive(Default)]
pub struct FrameLayout {
    pub hits: Vec<HitRegion>,
    pub links: Vec<LinkHit>,
    pub bubbles: Vec<BubbleHit>,
    pub chat_rows: Vec<ChatRowHit>,
    pub fav_sticker_hits: Vec<FavStickerHit>,
    /// Scroll offset (`msg_scroll` value from bottom) that centers each message in viewport.
    pub msg_scroll_targets: Vec<i32>,
    pub sidebar_rect: RECT,
    pub chat_list_rect: RECT,
    pub msg_view_rect: RECT,
    pub gallery_rect: RECT,
    pub info_rect: RECT,
    pub picker_rect: RECT,
    pub forward_rect: RECT,
    pub lightbox_viewport: RECT,
    pub censor_img_rect: RECT,
    pub max_chat_scroll: i32,
    pub max_msg_scroll: i32,
    pub max_gallery_scroll: i32,
    pub max_info_scroll: i32,
    pub max_forward_scroll: i32,
}

pub struct PaintState<'a> {
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
    pub palette: &'a Palette,
    pub appearance: &'a AppearanceConfig,
    pub link: &'a LinkState,
    pub show_pairing: bool,
    pub sidebar_hidden: bool,
    pub always_on_top: bool,
    pub chat_filter: ChatFilter,
    pub new_chat_open: bool,
    pub inchat_search_open: bool,
    pub inchat_match_label: &'a str,
    pub highlight_msg_id: Option<&'a str>,
    pub unread_below: u32,
    pub gallery_open: bool,
    pub gallery_tab: GalleryTab,
    pub gallery_items: &'a [GalleryItem],
    pub gallery_scroll: i32,
    pub info_open: bool,
    pub chat_info: Option<&'a ChatInfoDetails>,
    pub info_scroll: i32,
    pub mention_candidates: &'a [GroupMember],
    pub mention_selected: usize,
    pub chats: &'a [ChatSummary],
    pub active_chat: Option<&'a str>,
    pub messages: &'a [ChatMessage],
    pub has_more_messages: bool,
    pub search_hits: Option<&'a [ChatMessage]>,
    pub starred_hits: Option<&'a [ChatMessage]>,
    pub drafts: &'a HashMap<String, String>,
    pub reply_to: Option<&'a Quote>,
    pub edit_target: Option<&'a EditTarget>,
    pub pending_files: &'a [PendingFile],
    pub typing_map: &'a HashMap<String, String>,
    pub notice: Option<&'a (String, bool)>,
    pub chat_scroll: i32,
    pub msg_scroll: i32,
    pub hover_chat: Option<usize>,
    // v0.6.0 state
    pub voice_state: Option<&'a VoicePlaybackState>,
    pub voice_speed_x10: u8,
    pub picker_open: bool,
    pub picker_tab: PickerTab,
    pub picker_for_reaction: bool,
    pub fav_stickers: &'a [FavSticker],
    pub forward_open: bool,
    pub forward_preview: &'a str,
    pub forward_scroll: i32,
    pub lightbox_path: Option<&'a Path>,
    pub lightbox_zoom: u16,
    pub lightbox_pan: (i32, i32),
    // v0.7.0 screenshot censor state
    pub censor_path: Option<&'a Path>,
    pub censor_kind: CensorKind,
    pub censor_rects: &'a [CensorRect],
    pub censor_draft: Option<CensorRect>,
    // v1.0.0 state
    pub loading_older_from_phone: bool,
    pub pending_hd_mode: bool,
    pub storage_open: bool,
    pub storage_stats: Option<&'a StorageStats>,
    pub storage_loading: bool,
}

#[inline]
pub fn scale(px: i32, dpi: u32) -> i32 {
    (px * dpi as i32 + 48) / 96
}

fn pairing_card_rect(width: i32, height: i32, dpi: u32) -> RECT {
    let s = |v: i32| scale(v, dpi);
    let card_w = s(440).min((width - s(32)).max(s(260)));
    let card_h = s(468).min((height - s(24)).max(s(380)));
    let card_x = (width - card_w) / 2;
    let card_y = ((height - card_h) / 2).max(s(12));
    RECT {
        left: card_x,
        top: card_y,
        right: card_x + card_w,
        bottom: card_y + card_h,
    }
}

/// Computes layout rectangles for native child EDIT controls matching painted frames 1:1.
pub struct ChildRects {
    pub search_edit: Option<RECT>,
    pub composer_edit: Option<RECT>,
    pub phone_edit: Option<RECT>,
    pub inchat_edit: Option<RECT>,
    pub newchat_edit: Option<RECT>,
}

fn gallery_panel_width(pane_w: i32, dpi: u32, open: bool) -> i32 {
    if !open || pane_w < scale(380, dpi) {
        return 0;
    }
    scale(272, dpi).min((pane_w * 42) / 100).max(scale(210, dpi))
}

#[allow(clippy::too_many_arguments)]
pub fn compute_child_rects(
    width: i32,
    height: i32,
    dpi: u32,
    show_pairing: bool,
    has_active_chat: bool,
    sidebar_hidden: bool,
    inchat_search_open: bool,
    new_chat_open: bool,
    right_panel_open: bool,
    modal_overlay_open: bool,
) -> ChildRects {
    if modal_overlay_open {
        return ChildRects {
            search_edit: None,
            composer_edit: None,
            phone_edit: None,
            inchat_edit: None,
            newchat_edit: None,
        };
    }
    let s = |v: i32| scale(v, dpi);
    if show_pairing {
        let card = pairing_card_rect(width, height, dpi);
        let phone_y = card.bottom - s(112);
        let btn_w = s(126);
        let edit_w = ((card.right - card.left) - s(48) - btn_w - s(8)).max(s(120));
        return ChildRects {
            search_edit: None,
            composer_edit: None,
            phone_edit: Some(RECT {
                left: card.left + s(26),
                top: phone_y + s(4),
                right: card.left + s(24) + edit_w - s(2),
                bottom: phone_y + s(27),
            }),
            inchat_edit: None,
            newchat_edit: None,
        };
    }

    let sidebar_w = if sidebar_hidden {
        0
    } else {
        s(276).min((width * 2) / 5).max(s(190))
    };
    let header_h = s(48);
    let newchat_h = if !sidebar_hidden && new_chat_open {
        s(38)
    } else {
        0
    };

    let newchat_edit = if !sidebar_hidden && new_chat_open {
        Some(RECT {
            left: s(12),
            top: header_h + s(9),
            right: (sidebar_w - s(64)).max(s(80)),
            bottom: header_h + s(30),
        })
    } else {
        None
    };

    let search_top = header_h + newchat_h;
    let search_edit = if !sidebar_hidden {
        Some(RECT {
            left: s(12),
            top: search_top + s(11),
            right: sidebar_w - s(12),
            bottom: search_top + s(32),
        })
    } else {
        None
    };

    let pane_x = if sidebar_hidden { 0 } else { sidebar_w + 1 };
    let pane_w = (width - pane_x).max(0);
    let drawer_w = if has_active_chat {
        gallery_panel_width(pane_w, dpi, right_panel_open)
    } else {
        0
    };
    let chat_right = if drawer_w > 0 {
        width - drawer_w - 1
    } else {
        width
    };
    let inchat_edit = if has_active_chat && inchat_search_open {
        Some(RECT {
            left: pane_x + s(14),
            top: header_h + s(8),
            right: (chat_right - s(166)).max(pane_x + s(100)),
            bottom: header_h + s(29),
        })
    } else {
        None
    };

    let composer_h = s(56);
    let send_w = s(76);
    let composer_edit = if has_active_chat {
        Some(RECT {
            left: pane_x + s(48),
            top: height - composer_h + s(12),
            right: (chat_right - send_w - s(24)).max(pane_x + s(100)),
            bottom: height - s(11),
        })
    } else {
        None
    };

    ChildRects {
        search_edit,
        composer_edit,
        phone_edit: None,
        inchat_edit,
        newchat_edit,
    }
}

/// Renders the entire window via Direct2D + DirectWrite into a 32-bit DIB and blits once to `hdc`.
pub fn paint_window(
    hdc: HDC,
    renderer: &mut D2dRenderer,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
) {
    layout.hits.clear();
    layout.links.clear();
    layout.bubbles.clear();
    layout.chat_rows.clear();
    layout.fav_sticker_hits.clear();
    layout.msg_scroll_targets.clear();
    layout.info_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    layout.picker_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    layout.forward_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    layout.lightbox_viewport = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    layout.censor_img_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    layout.max_info_scroll = 0;
    layout.max_forward_scroll = 0;
    if st.width <= 0 || st.height <= 0 {
        return;
    }

    renderer.render_frame(hdc, st.width, st.height, |cv| {
        cv.clear(st.palette.bg);
        if st.show_pairing {
            paint_pairing(cv, st, layout);
        } else {
            paint_main_view(cv, st, layout);
            if st.forward_open {
                paint_forward_modal(cv, st, layout);
            }
            if let Some(lb_path) = st.lightbox_path {
                paint_lightbox_overlay(cv, st, layout, lb_path);
            }
            if let Some(c_path) = st.censor_path {
                paint_censor_overlay(cv, st, layout, c_path);
            }
        }
    });
}

fn paint_pairing(cv: &mut FrameCanvas<'_>, st: &PaintState<'_>, layout: &mut FrameLayout) {
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    let card = pairing_card_rect(st.width, st.height, st.dpi);

    cv.rounded_card(card, p.sidebar_bg, p.border, s(10) as f32);

    cv.draw_text(
        "WhatsLite",
        RECT {
            left: card.left + s(24),
            top: card.top + s(16),
            right: card.right - s(24),
            bottom: card.top + s(44),
        },
        TextStyle::Title,
        p.accent,
        HAlign::Left,
        VAlign::Top,
        false,
        false,
    );
    cv.draw_text(
        "Klien WhatsApp native ultra-ringan — scan QR atau tautkan nomor HP",
        RECT {
            left: card.left + s(24),
            top: card.top + s(44),
            right: card.right - s(24),
            bottom: card.top + s(64),
        },
        TextStyle::Small,
        p.text_muted,
        HAlign::Left,
        VAlign::Top,
        false,
        true,
    );

    let phone_y = card.bottom - s(112);
    let qr_area = RECT {
        left: card.left + s(24),
        top: card.top + s(72),
        right: card.right - s(24),
        bottom: (phone_y - s(34)).max(card.top + s(160)),
    };

    match st.link {
        LinkState::QrCode(payload) => {
            let max_dim = (qr_area.right - qr_area.left)
                .min(qr_area.bottom - qr_area.top)
                .min(s(224));
            draw_qr(cv, payload, qr_area, max_dim);
        }
        LinkState::PairingCode(code) => {
            cv.rounded_card(qr_area, p.bg, p.accent, s(8) as f32);
            cv.draw_text(
                "Buka WhatsApp di HP → Perangkat Tertaut → Tautkan dengan nomor telepon, lalu masukkan kode 8 digit ini:",
                RECT {
                    left: qr_area.left + s(16),
                    top: qr_area.top + s(14),
                    right: qr_area.right - s(16),
                    bottom: qr_area.top + s(62),
                },
                TextStyle::Small,
                p.text_muted,
                HAlign::Center,
                VAlign::Top,
                true,
                false,
            );
            let formatted = if code.len() == 8 {
                format!("{} - {}", &code[..4], &code[4..])
            } else {
                code.clone()
            };
            let code_box = RECT {
                left: qr_area.left + s(24),
                top: qr_area.top + s(70),
                right: qr_area.right - s(24),
                bottom: qr_area.top + s(126),
            };
            cv.rounded_card(code_box, p.input_bg, p.border, s(8) as f32);
            cv.draw_text(
                &formatted,
                code_box,
                TextStyle::Code,
                p.accent,
                HAlign::Center,
                VAlign::Center,
                false,
                false,
            );
            let btn_y = (code_box.bottom + s(12)).min(qr_area.bottom - s(36));
            let copy_w = s(126);
            let back_w = s(126);
            let total_w = copy_w + s(10) + back_w;
            let start_x = qr_area.left + ((qr_area.right - qr_area.left - total_w) / 2).max(s(8));
            let copy_r = RECT {
                left: start_x,
                top: btn_y,
                right: start_x + copy_w,
                bottom: btn_y + s(28),
            };
            let back_r = RECT {
                left: copy_r.right + s(10),
                top: btn_y,
                right: copy_r.right + s(10) + back_w,
                bottom: btn_y + s(28),
            };
            draw_button(
                cv,
                copy_r,
                "Salin Kode",
                p.accent,
                p.accent_text,
                TextStyle::Semibold,
                s(6) as f32,
            );
            draw_button(
                cv,
                back_r,
                "Kembali ke QR",
                p.input_bg,
                p.text,
                TextStyle::Small,
                s(6) as f32,
            );
            layout.hits.push(HitRegion {
                rect: copy_r,
                action: UiAction::ClickCopyPairCode,
            });
            layout.hits.push(HitRegion {
                rect: back_r,
                action: UiAction::ClickBackToQr,
            });
        }
        LinkState::Connecting => {
            cv.rounded_card(qr_area, p.bg, p.border, s(8) as f32);
            cv.draw_text(
                "Menghubungkan ke server WhatsApp dan meminta kode QR...",
                RECT {
                    left: qr_area.left + s(20),
                    top: qr_area.top + s(20),
                    right: qr_area.right - s(20),
                    bottom: qr_area.bottom - s(20),
                },
                TextStyle::Regular,
                p.text_muted,
                HAlign::Center,
                VAlign::Center,
                true,
                false,
            );
        }
        LinkState::Disconnected(reason) => {
            cv.rounded_card(qr_area, p.bg, p.border, s(8) as f32);
            let msg = format!("Terputus: {reason}\n\nKlik Muat Ulang QR untuk mencoba lagi.");
            cv.draw_text(
                &msg,
                RECT {
                    left: qr_area.left + s(20),
                    top: qr_area.top + s(20),
                    right: qr_area.right - s(20),
                    bottom: qr_area.bottom - s(20),
                },
                TextStyle::Regular,
                p.warning,
                HAlign::Center,
                VAlign::Center,
                true,
                false,
            );
        }
        LinkState::LoggedOut => {
            cv.rounded_card(qr_area, p.bg, p.border, s(8) as f32);
            cv.draw_text(
                "Sesi WhatsApp telah diputuskan.\nKlik Muat Ulang QR untuk menautkan perangkat baru.",
                RECT {
                    left: qr_area.left + s(20),
                    top: qr_area.top + s(20),
                    right: qr_area.right - s(20),
                    bottom: qr_area.bottom - s(20),
                },
                TextStyle::Regular,
                p.text_muted,
                HAlign::Center,
                VAlign::Center,
                true,
                false,
            );
        }
        LinkState::Connected { .. } => {}
    }

    cv.draw_text(
        "Atau tautkan dengan Kode 8 Digit (contoh: 0812... atau 62812...):",
        RECT {
            left: card.left + s(24),
            top: phone_y - s(22),
            right: card.right - s(24),
            bottom: phone_y - s(2),
        },
        TextStyle::Small,
        p.text_muted,
        HAlign::Left,
        VAlign::Top,
        false,
        false,
    );

    let btn_w = s(126);
    let edit_w = ((card.right - card.left) - s(48) - btn_w - s(8)).max(s(120));
    let phone_frame = RECT {
        left: card.left + s(24),
        top: phone_y,
        right: card.left + s(24) + edit_w,
        bottom: phone_y + s(30),
    };
    cv.rounded_card(phone_frame, p.input_bg, p.border, s(6) as f32);

    let pair_btn = RECT {
        left: card.right - s(24) - btn_w,
        top: phone_y,
        right: card.right - s(24),
        bottom: phone_y + s(30),
    };
    draw_button(
        cv,
        pair_btn,
        "Kode 8 Digit",
        p.accent,
        p.accent_text,
        TextStyle::Semibold,
        s(6) as f32,
    );
    layout.hits.push(HitRegion {
        rect: pair_btn,
        action: UiAction::ClickPairPhone,
    });

    let bot_y = phone_y + s(40);
    let relink_btn = RECT {
        left: card.left + s(24),
        top: bot_y,
        right: card.left + s(156),
        bottom: bot_y + s(30),
    };
    draw_button(
        cv,
        relink_btn,
        "Muat Ulang QR",
        p.input_bg,
        p.text,
        TextStyle::Regular,
        s(6) as f32,
    );
    layout.hits.push(HitRegion {
        rect: relink_btn,
        action: UiAction::ClickRelink,
    });

    if !st.chats.is_empty() {
        let offline_btn = RECT {
            left: relink_btn.right + s(10),
            top: bot_y,
            right: relink_btn.right + s(166),
            bottom: bot_y + s(30),
        };
        draw_button(
            cv,
            offline_btn,
            "Buka Arsip Offline",
            p.input_bg,
            p.accent,
            TextStyle::Semibold,
            s(6) as f32,
        );
        layout.hits.push(HitRegion {
            rect: offline_btn,
            action: UiAction::ClickShowOfflineChats,
        });
    }

    if let Some((text, is_err)) = st.notice {
        let notice_rect = RECT {
            left: card.left + s(24),
            top: card.bottom - s(28),
            right: card.right - s(24),
            bottom: card.bottom - s(6),
        };
        cv.draw_text(
            text,
            notice_rect,
            TextStyle::Small,
            if *is_err { p.danger } else { p.accent },
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
    }
}

fn draw_qr(cv: &mut FrameCanvas<'_>, payload: &str, area: RECT, target_size: i32) {
    let Ok(code) = QrCode::with_error_correction_level(payload.as_bytes(), qrcode::EcLevel::L)
    else {
        cv.draw_text(
            "Gagal membuat matriks QR.",
            area,
            TextStyle::Regular,
            rgb(220, 80, 80),
            HAlign::Center,
            VAlign::Center,
            true,
            false,
        );
        return;
    };
    let modules = code.width() as i32;
    if modules <= 0 {
        return;
    }
    let quiet = 3;
    let total_cells = modules + quiet * 2;
    let cell = (target_size / total_cells).max(2);
    let qr_px = cell * total_cells;
    let ox = area.left + (area.right - area.left - qr_px) / 2;
    let oy = area.top + (area.bottom - area.top - qr_px) / 2;

    cv.fill_rect(
        RECT {
            left: ox,
            top: oy,
            right: ox + qr_px,
            bottom: oy + qr_px,
        },
        rgb(255, 255, 255),
    );

    let dark = rgb(15, 18, 22);
    for y in 0..modules {
        for x in 0..modules {
            if code[(x as usize, y as usize)] == QrColor::Dark {
                cv.fill_rect(
                    RECT {
                        left: ox + (x + quiet) * cell,
                        top: oy + (y + quiet) * cell,
                        right: ox + (x + quiet + 1) * cell,
                        bottom: oy + (y + quiet + 1) * cell,
                    },
                    dark,
                );
            }
        }
    }
}

fn paint_main_view(cv: &mut FrameCanvas<'_>, st: &PaintState<'_>, layout: &mut FrameLayout) {
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    let sidebar_w = if st.sidebar_hidden {
        0
    } else {
        s(276).min((st.width * 2) / 5).max(s(190))
    };
    let header_h = s(48);
    let search_band_h = s(42);
    let filter_band_h = s(30);

    if !st.sidebar_hidden {
        layout.sidebar_rect = RECT {
            left: 0,
            top: 0,
            right: sidebar_w,
            bottom: st.height,
        };
        cv.fill_rect(layout.sidebar_rect, p.sidebar_bg);

        // Sidebar header: status indicator + account label + New Chat (+) & Message Yourself (Saya)
        let (dot_color, status_label) = match st.link {
            LinkState::Connected { me_name, .. } => (p.accent, format!("WhatsLite · {me_name}")),
            LinkState::Connecting => (p.warning, "WhatsLite · Menghubungkan...".into()),
            LinkState::Disconnected(_) => (p.warning, "WhatsLite · Offline".into()),
            LinkState::QrCode(_) | LinkState::PairingCode(_) => {
                (p.warning, "WhatsLite · Belum Tertaut".into())
            }
            LinkState::LoggedOut => (p.danger, "WhatsLite · Terputus".into()),
        };
        let sb_btn_h = s(24);
        let sb_btn_y = (header_h - sb_btn_h) / 2;
        let self_w = s(38);
        let self_rect = RECT {
            left: sidebar_w - self_w - s(8),
            top: sb_btn_y,
            right: sidebar_w - s(8),
            bottom: sb_btn_y + sb_btn_h,
        };
        draw_button(
            cv,
            self_rect,
            "Saya",
            p.input_bg,
            p.text_muted,
            TextStyle::Small,
            s(5) as f32,
        );
        layout.hits.push(HitRegion {
            rect: self_rect,
            action: UiAction::ClickOpenSelfChat,
        });

        let new_w = s(24);
        let new_rect = RECT {
            left: self_rect.left - new_w - s(4),
            top: sb_btn_y,
            right: self_rect.left - s(4),
            bottom: sb_btn_y + sb_btn_h,
        };
        draw_button(
            cv,
            new_rect,
            "+",
            if st.new_chat_open { p.accent } else { p.input_bg },
            if st.new_chat_open { p.accent_text } else { p.text },
            TextStyle::Semibold,
            s(5) as f32,
        );
        layout.hits.push(HitRegion {
            rect: new_rect,
            action: UiAction::ClickToggleNewChat,
        });

        let dot_r = RECT {
            left: s(12),
            top: (header_h - s(10)) / 2,
            right: s(22),
            bottom: (header_h + s(10)) / 2,
        };
        cv.rounded_card(dot_r, dot_color, dot_color, s(5) as f32);
        cv.draw_text(
            &status_label,
            RECT {
                left: s(28),
                top: 0,
                right: new_rect.left - s(6),
                bottom: header_h,
            },
            TextStyle::Semibold,
            p.text,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.hline(0, sidebar_w, header_h, p.border);

        // Optional New Chat by Phone bar (Ctrl+N)
        let mut sb_y = header_h;
        if st.new_chat_open {
            let bar_h = s(38);
            let frame = RECT {
                left: s(8),
                top: sb_y + s(5),
                right: (sidebar_w - s(60)).max(s(84)),
                bottom: sb_y + s(33),
            };
            cv.rounded_card(frame, p.input_bg, p.accent, s(6) as f32);
            let go_rect = RECT {
                left: frame.right + s(4),
                top: sb_y + s(5),
                right: sidebar_w - s(8),
                bottom: sb_y + s(33),
            };
            draw_button(
                cv,
                go_rect,
                "Buka",
                p.accent,
                p.accent_text,
                TextStyle::Small,
                s(6) as f32,
            );
            layout.hits.push(HitRegion {
                rect: go_rect,
                action: UiAction::ClickSubmitNewChat,
            });
            sb_y += bar_h;
        }

        // Search box outline
        let search_frame = RECT {
            left: s(8),
            top: sb_y + s(6),
            right: sidebar_w - s(8),
            bottom: sb_y + s(36),
        };
        cv.rounded_card(search_frame, p.input_bg, p.border, s(6) as f32);
        sb_y += search_band_h;

        // Quick chat filter chips: Semua / Belum / Grup / ⭐ / Arsip
        let chips = [
            ("Semua", ChatFilter::All, false),
            ("Belum", ChatFilter::Unread, false),
            ("Grup", ChatFilter::Groups, false),
            ("⭐", ChatFilter::Starred, true),
            ("Arsip", ChatFilter::Archived, false),
        ];
        let pad = s(8);
        let chip_gap = s(3);
        let star_w = s(28);
        let avail_w = (sidebar_w - pad * 2 - chip_gap * 4 - star_w).max(s(100));
        let text_w = avail_w / 4;
        let mut cx = pad;
        for (i, (label, flt, is_star)) in chips.iter().enumerate() {
            let w = if *is_star { star_w } else { text_w };
            let r = RECT {
                left: cx,
                top: sb_y + s(3),
                right: if i == chips.len() - 1 {
                    sidebar_w - pad
                } else {
                    cx + w
                },
                bottom: sb_y + filter_band_h - s(4),
            };
            cx = r.right + chip_gap;
            let active = st.chat_filter == *flt;
            draw_button(
                cv,
                r,
                label,
                if active { p.accent } else { p.input_bg },
                if active { p.accent_text } else { p.text_muted },
                TextStyle::Small,
                s(10) as f32,
            );
            layout.hits.push(HitRegion {
                rect: r,
                action: UiAction::SelectFilter(*flt),
            });
        }
        sb_y += filter_band_h;

        // Chat list / search hits / starred messages strictly clipped to `chat_list_rect`
        let list_top = sb_y;
        layout.chat_list_rect = RECT {
            left: 0,
            top: list_top,
            right: sidebar_w,
            bottom: st.height,
        };
        cv.hline(0, sidebar_w, list_top, p.border);

        cv.push_clip(layout.chat_list_rect);
        if let Some(hits) = st.search_hits {
            paint_search_hits(cv, st, layout, hits, list_top, sidebar_w);
        } else if st.chat_filter == ChatFilter::Starred {
            let starred = st.starred_hits.unwrap_or(&[]);
            paint_starred_hits(cv, st, layout, starred, list_top, sidebar_w);
        } else {
            paint_chat_list(cv, st, layout, list_top, sidebar_w);
        }
        cv.pop_clip();

        // Vertical divider
        cv.vline(sidebar_w, 0, st.height, p.border);
    } else {
        layout.sidebar_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        layout.chat_list_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    }

    // Right conversation pane
    let pane_x = if st.sidebar_hidden { 0 } else { sidebar_w + 1 };
    let pane_w = st.width - pane_x;

    // Header bar
    cv.fill_rect(
        RECT {
            left: pane_x,
            top: 0,
            right: st.width,
            bottom: header_h,
        },
        p.header_bg,
    );
    cv.hline(pane_x, st.width, header_h, p.border);

    // Header action buttons (right-to-left): Setting at top-right (holds Top, Tema, Tray, Putus/Tautkan QR)
    let btn_h = s(28);
    let btn_y = (header_h - btn_h) / 2;
    let mut rx = st.width - s(10);

    let setting_w = s(64);
    let setting_rect = RECT {
        left: rx - setting_w,
        top: btn_y,
        right: rx,
        bottom: btn_y + btn_h,
    };
    let setting_fg = if st.always_on_top || !matches!(st.link, LinkState::Connected { .. }) {
        p.accent
    } else {
        p.text
    };
    draw_button(
        cv,
        setting_rect,
        "Setting",
        p.input_bg,
        setting_fg,
        TextStyle::Small,
        s(6) as f32,
    );
    layout.hits.push(HitRegion {
        rect: setting_rect,
        action: UiAction::ClickSettingsMenu,
    });
    rx = setting_rect.left - s(5);

    if st.active_chat.is_some() {
        let attach_w = s(50);
        let attach_rect = RECT {
            left: rx - attach_w,
            top: btn_y,
            right: rx,
            bottom: btn_y + btn_h,
        };
        draw_button(
            cv,
            attach_rect,
            "+ File",
            p.input_bg,
            p.text,
            TextStyle::Small,
            s(6) as f32,
        );
        layout.hits.push(HitRegion {
            rect: attach_rect,
            action: UiAction::ClickAttach,
        });
        rx = attach_rect.left - s(5);

        let gal_w = s(50);
        let gal_rect = RECT {
            left: rx - gal_w,
            top: btn_y,
            right: rx,
            bottom: btn_y + btn_h,
        };
        draw_button(
            cv,
            gal_rect,
            "Galeri",
            if st.gallery_open { p.accent } else { p.input_bg },
            if st.gallery_open { p.accent_text } else { p.text_muted },
            TextStyle::Small,
            s(6) as f32,
        );
        layout.hits.push(HitRegion {
            rect: gal_rect,
            action: UiAction::ClickToggleGallery,
        });
        rx = gal_rect.left - s(5);

        let find_w = s(38);
        let find_rect = RECT {
            left: rx - find_w,
            top: btn_y,
            right: rx,
            bottom: btn_y + btn_h,
        };
        draw_button(
            cv,
            find_rect,
            "Cari",
            if st.inchat_search_open { p.accent } else { p.input_bg },
            if st.inchat_search_open { p.accent_text } else { p.text_muted },
            TextStyle::Small,
            s(6) as f32,
        );
        layout.hits.push(HitRegion {
            rect: find_rect,
            action: UiAction::ClickToggleInChatSearch,
        });
        rx = find_rect.left - s(8);
    }

    // Left of conversation header: Focus Mode toggle button (« / »)
    let menu_btn_w = s(28);
    let menu_btn = RECT {
        left: pane_x + s(8),
        top: btn_y,
        right: pane_x + s(8) + menu_btn_w,
        bottom: btn_y + btn_h,
    };
    draw_button(
        cv,
        menu_btn,
        if st.sidebar_hidden { "»" } else { "«" },
        p.input_bg,
        p.text_muted,
        TextStyle::Semibold,
        s(6) as f32,
    );
    layout.hits.push(HitRegion {
        rect: menu_btn,
        action: UiAction::ClickToggleSidebar,
    });
    let title_left = menu_btn.right + s(10);

    if let Some(active_jid) = st.active_chat {
        let active_summary = st.chats.iter().find(|c| c.jid == active_jid);
        let title = active_summary
            .map(|c| c.name.as_str())
            .unwrap_or(active_jid);
        let av_sz = s(30);
        let av_r = RECT {
            left: title_left,
            top: (header_h - av_sz) / 2,
            right: title_left + av_sz,
            bottom: (header_h + av_sz) / 2,
        };
        draw_contact_avatar(
            cv,
            active_summary.and_then(|c| c.avatar_path.as_deref()),
            title,
            active_jid,
            av_r,
            st.info_open.then_some(p.accent),
        );
        let text_start = av_r.right + s(8);
        let typing_label = st.typing_map.get(active_jid);
        let eph_secs = active_summary.map(|c| c.ephemeral_secs).unwrap_or(0);
        let eph_prefix = if eph_secs > 0 {
            format!("⏱ Pesan sementara {} · ", format_ephemeral_duration(eph_secs))
        } else {
            String::new()
        };
        let subtitle = if let Some(typing) = typing_label {
            typing.clone()
        } else if active_summary.is_some_and(|c| c.is_group) {
            format!("{eph_prefix}Grup · Klik untuk Info & Timer · @ tag anggota")
        } else {
            format!(
                "{eph_prefix}{} · Klik untuk Info & Timer",
                short_jid(active_jid)
            )
        };
        cv.draw_text(
            title,
            RECT {
                left: text_start,
                top: s(5),
                right: rx,
                bottom: s(26),
            },
            TextStyle::Bold,
            if st.info_open { p.accent } else { p.text },
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.draw_text(
            &subtitle,
            RECT {
                left: text_start,
                top: s(26),
                right: rx,
                bottom: header_h - s(4),
            },
            if typing_label.is_some() {
                TextStyle::Semibold
            } else {
                TextStyle::Small
            },
            if typing_label.is_some() || eph_secs > 0 {
                p.accent
            } else {
                p.text_muted
            },
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        if rx > title_left {
            layout.hits.push(HitRegion {
                rect: RECT {
                    left: title_left,
                    top: 0,
                    right: rx,
                    bottom: header_h,
                },
                action: UiAction::ClickOpenChatInfo,
            });
        }
    } else {
        cv.draw_text(
            "Pilih percakapan di sebelah kiri (Ctrl+K cari · Ctrl+N chat baru)",
            RECT {
                left: title_left,
                top: 0,
                right: rx,
                bottom: header_h,
            },
            TextStyle::Regular,
            p.text_muted,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
    }

    // Split conversation pane when Gallery, Info Chat/Grup, or Storage & Cache drawer is open
    let right_drawer_open = st.gallery_open || st.info_open || st.storage_open;
    let gallery_w = if st.storage_open || st.active_chat.is_some() {
        gallery_panel_width(pane_w, st.dpi, right_drawer_open)
    } else {
        0
    };
    let chat_right = if gallery_w > 0 {
        st.width - gallery_w - 1
    } else {
        st.width
    };
    let chat_pane_w = (chat_right - pane_x).max(0);

    // Optional In-Chat Search bar (Ctrl+F)
    let mut msg_top = header_h + 1;
    if st.active_chat.is_some() && st.inchat_search_open {
        let bar_h = s(36);
        let bar_rect = RECT {
            left: pane_x,
            top: msg_top,
            right: chat_right,
            bottom: msg_top + bar_h,
        };
        cv.fill_rect(bar_rect, p.header_bg);
        cv.hline(pane_x, chat_right, bar_rect.bottom, p.border);
        let input_r = RECT {
            left: pane_x + s(10),
            top: msg_top + s(4),
            right: (chat_right - s(162)).max(pane_x + s(104)),
            bottom: msg_top + bar_h - s(4),
        };
        cv.rounded_card(input_r, p.input_bg, p.accent, s(6) as f32);

        cv.draw_text(
            st.inchat_match_label,
            RECT {
                left: input_r.right + s(6),
                top: msg_top,
                right: chat_right - s(94),
                bottom: msg_top + bar_h,
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Right,
            VAlign::Center,
            false,
            true,
        );

        let nav_w = s(24);
        let nav_y = msg_top + s(6);
        let nav_b = msg_top + bar_h - s(6);
        let prev_r = RECT {
            left: chat_right - s(88),
            top: nav_y,
            right: chat_right - s(88) + nav_w,
            bottom: nav_b,
        };
        let next_r = RECT {
            left: prev_r.right + s(4),
            top: nav_y,
            right: prev_r.right + s(4) + nav_w,
            bottom: nav_b,
        };
        let close_r = RECT {
            left: next_r.right + s(4),
            top: nav_y,
            right: next_r.right + s(4) + nav_w,
            bottom: nav_b,
        };
        draw_button(cv, prev_r, "↑", p.input_bg, p.text, TextStyle::Small, s(5) as f32);
        draw_button(cv, next_r, "↓", p.input_bg, p.text, TextStyle::Small, s(5) as f32);
        draw_button(cv, close_r, "×", p.input_bg, p.text_muted, TextStyle::Semibold, s(5) as f32);
        layout.hits.push(HitRegion { rect: prev_r, action: UiAction::ClickInChatPrev });
        layout.hits.push(HitRegion { rect: next_r, action: UiAction::ClickInChatNext });
        layout.hits.push(HitRegion { rect: close_r, action: UiAction::ClickCloseInChatSearch });
        msg_top += bar_h + 1;
    }

    // Optional notice banner
    if let Some((text, is_err)) = st.notice {
        let notice_h = s(28);
        let notice_rect = RECT {
            left: pane_x,
            top: msg_top,
            right: chat_right,
            bottom: msg_top + notice_h,
        };
        cv.fill_rect(notice_rect, p.quote_bg);
        cv.hline(pane_x, chat_right, notice_rect.bottom, p.border);
        cv.draw_text(
            text,
            RECT {
                left: pane_x + s(12),
                top: notice_rect.top,
                right: chat_right - s(32),
                bottom: notice_rect.bottom,
            },
            TextStyle::Small,
            if *is_err { p.danger } else { p.accent },
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.draw_text(
            "×",
            RECT {
                left: chat_right - s(28),
                top: notice_rect.top,
                right: chat_right - s(6),
                bottom: notice_rect.bottom,
            },
            TextStyle::Semibold,
            p.text_muted,
            HAlign::Right,
            VAlign::Center,
            false,
            false,
        );
        layout.hits.push(HitRegion {
            rect: notice_rect,
            action: UiAction::ClickDismissNotice,
        });
        msg_top += notice_h + 1;
    }

    let composer_h = if st.active_chat.is_some() { s(56) } else { 0 };
    let pending_h = if st.active_chat.is_some() && !st.pending_files.is_empty() {
        s(56)
    } else {
        0
    };
    let banner_h = if st.active_chat.is_some()
        && (st.edit_target.is_some() || st.reply_to.is_some())
    {
        s(30)
    } else {
        0
    };
    let msg_bottom = (st.height - composer_h - pending_h - banner_h).max(msg_top);

    layout.msg_view_rect = RECT {
        left: pane_x,
        top: msg_top,
        right: chat_right,
        bottom: msg_bottom,
    };

    if st.active_chat.is_some() {
        // Strict clip: wallpaper, bubbles, and floating jump button stay inside msg_view_rect.
        cv.push_clip(layout.msg_view_rect);
        cv.draw_chat_wallpaper(
            layout.msg_view_rect,
            st.appearance.wallpaper_kind,
            st.appearance.wallpaper_path.as_deref(),
            st.appearance.wallpaper_dim,
            p,
        );
        paint_messages(cv, st, layout, pane_x, chat_pane_w, msg_top, msg_bottom);
        cv.pop_clip();

        // Floating @mention candidate popup in groups (drawn directly above composer/banners)
        if !st.mention_candidates.is_empty() {
            paint_mention_popup(cv, st, layout, pane_x, chat_pane_w, msg_bottom);
        } else if st.picker_open {
            paint_emoji_sticker_picker(cv, st, layout, pane_x, chat_pane_w, msg_bottom);
        }

        let mut bar_y = msg_bottom;

        // Edit or Reply banner
        if let Some(ed) = st.edit_target {
            let edit_rect = RECT {
                left: pane_x,
                top: bar_y,
                right: chat_right,
                bottom: bar_y + banner_h,
            };
            cv.fill_rect(edit_rect, p.quote_bg);
            cv.hline(pane_x, chat_right, edit_rect.top, p.border);
            cv.fill_rect(
                RECT {
                    left: pane_x + s(10),
                    top: edit_rect.top + s(4),
                    right: pane_x + s(13),
                    bottom: edit_rect.bottom - s(4),
                },
                p.warning,
            );
            let preview: String = ed.original_body.chars().take(64).collect();
            let label = format!("Mengedit pesan: {preview}");
            cv.draw_text(
                &label,
                RECT {
                    left: pane_x + s(20),
                    top: edit_rect.top,
                    right: chat_right - s(76),
                    bottom: edit_rect.bottom,
                },
                TextStyle::Small,
                p.text,
                HAlign::Left,
                VAlign::Center,
                false,
                true,
            );
            let cancel_rect = RECT {
                left: chat_right - s(74),
                top: edit_rect.top,
                right: chat_right - s(10),
                bottom: edit_rect.bottom,
            };
            cv.draw_text(
                "Batal [Esc]",
                cancel_rect,
                TextStyle::Small,
                p.text_muted,
                HAlign::Right,
                VAlign::Center,
                false,
                false,
            );
            layout.hits.push(HitRegion {
                rect: cancel_rect,
                action: UiAction::ClickCancelEdit,
            });
            bar_y += banner_h;
        } else if let Some(q) = st.reply_to {
            let reply_rect = RECT {
                left: pane_x,
                top: bar_y,
                right: chat_right,
                bottom: bar_y + banner_h,
            };
            cv.fill_rect(reply_rect, p.quote_bg);
            cv.hline(pane_x, chat_right, reply_rect.top, p.border);
            cv.fill_rect(
                RECT {
                    left: pane_x + s(10),
                    top: reply_rect.top + s(4),
                    right: pane_x + s(13),
                    bottom: reply_rect.bottom - s(4),
                },
                p.accent,
            );
            let label = format!("Membalas {}: {}", q.sender, q.preview);
            cv.draw_text(
                &label,
                RECT {
                    left: pane_x + s(20),
                    top: reply_rect.top,
                    right: chat_right - s(76),
                    bottom: reply_rect.bottom,
                },
                TextStyle::Small,
                p.text,
                HAlign::Left,
                VAlign::Center,
                false,
                true,
            );
            let cancel_rect = RECT {
                left: chat_right - s(74),
                top: reply_rect.top,
                right: chat_right - s(10),
                bottom: reply_rect.bottom,
            };
            cv.draw_text(
                "Batal [Esc]",
                cancel_rect,
                TextStyle::Small,
                p.text_muted,
                HAlign::Right,
                VAlign::Center,
                false,
                false,
            );
            layout.hits.push(HitRegion {
                rect: cancel_rect,
                action: UiAction::ClickCancelReply,
            });
            bar_y += banner_h;
        }

        // Multi-file staging preview bar (Drag-and-Drop / Ctrl+V / + File)
        if !st.pending_files.is_empty() && pending_h > 0 {
            let stage_rect = RECT {
                left: pane_x,
                top: bar_y,
                right: chat_right,
                bottom: bar_y + pending_h,
            };
            cv.fill_rect(stage_rect, p.quote_bg);
            cv.hline(pane_x, chat_right, stage_rect.top, p.border);

            let mut left_x = pane_x + s(10);
            let first_img_idx = st.pending_files.iter().position(|f| f.is_image);
            if let Some(img_idx) = first_img_idx {
                let first_img = &st.pending_files[img_idx];
                let thumb_r = RECT {
                    left: left_x,
                    top: stage_rect.top + s(7),
                    right: left_x + s(42),
                    bottom: stage_rect.bottom - s(7),
                };
                cv.rounded_card(thumb_r, p.input_bg, p.accent, s(4) as f32);
                let inner_thumb = RECT {
                    left: thumb_r.left + 1,
                    top: thumb_r.top + 1,
                    right: thumb_r.right - 1,
                    bottom: thumb_r.bottom - 1,
                };
                let _ = cv.draw_thumbnail(&first_img.path, inner_thumb, s(64) as u32, s(64) as u32);
                layout.hits.push(HitRegion {
                    rect: thumb_r,
                    action: UiAction::ClickCensorPending(img_idx),
                });
                left_x = thumb_r.right + s(10);
            }

            let cancel_w = s(78);
            let cancel_rect = RECT {
                left: chat_right - cancel_w - s(10),
                top: stage_rect.top + s(6),
                right: chat_right - s(10),
                bottom: stage_rect.top + s(24),
            };
            cv.draw_text(
                "Batal [Esc]",
                cancel_rect,
                TextStyle::Small,
                p.danger,
                HAlign::Right,
                VAlign::Center,
                false,
                false,
            );
            layout.hits.push(HitRegion {
                rect: cancel_rect,
                action: UiAction::ClickClearPending,
            });

            let mut header_right = cancel_rect.left - s(6);
            if let Some(img_idx) = first_img_idx {
                let censor_w = s(92);
                let censor_r = RECT {
                    left: (cancel_rect.left - censor_w - s(8)).max(left_x + s(60)),
                    top: stage_rect.top + s(4),
                    right: cancel_rect.left - s(8),
                    bottom: stage_rect.top + s(24),
                };
                if censor_r.right - censor_r.left >= s(64) {
                    draw_button(
                        cv,
                        censor_r,
                        "✏ Sensor Foto",
                        p.accent,
                        p.accent_text,
                        TextStyle::Small,
                        s(5) as f32,
                    );
                    layout.hits.push(HitRegion {
                        rect: censor_r,
                        action: UiAction::ClickCensorPending(img_idx),
                    });
                    header_right = censor_r.left - s(6);
                }

                // HD / Original Quality (lossless Document) toggle pill beside Sensor Foto
                let hd_w = s(92);
                let hd_r = RECT {
                    left: header_right - hd_w,
                    top: stage_rect.top + s(4),
                    right: header_right,
                    bottom: stage_rect.top + s(24),
                };
                if hd_r.left > left_x + s(80) {
                    let (hd_bg, hd_fg, hd_lbl) = if st.pending_hd_mode {
                        (p.accent, p.accent_text, "📄 HD (Asli)")
                    } else {
                        (p.input_bg, p.text_muted, "🖼 Standar")
                    };
                    cv.rounded_card(
                        hd_r,
                        hd_bg,
                        if st.pending_hd_mode { p.accent } else { p.border },
                        s(5) as f32,
                    );
                    cv.draw_text(
                        hd_lbl,
                        hd_r,
                        TextStyle::Small,
                        hd_fg,
                        HAlign::Center,
                        VAlign::Center,
                        false,
                        false,
                    );
                    layout.hits.push(HitRegion {
                        rect: hd_r,
                        action: UiAction::ClickTogglePendingHd,
                    });
                    header_right = hd_r.left - s(8);
                }
            }

            let total_size: u64 = st.pending_files.iter().map(|f| f.size).sum();
            let hd_tag = if first_img_idx.is_some() && st.pending_hd_mode {
                " · HD Tanpa Kompresi (Dokumen)"
            } else {
                ""
            };
            let header_txt = format!(
                "{} file siap dikirim ({}){hd_tag} — ketik caption lalu Enter",
                st.pending_files.len(),
                format_bytes(total_size)
            );
            cv.draw_text(
                &header_txt,
                RECT {
                    left: left_x,
                    top: stage_rect.top + s(5),
                    right: header_right,
                    bottom: stage_rect.top + s(23),
                },
                TextStyle::Small,
                p.accent,
                HAlign::Left,
                VAlign::Center,
                false,
                true,
            );

            // Clickable removable chips for each staged file
            let mut chip_x = left_x;
            let chip_top = stage_rect.top + s(26);
            let chip_bot = stage_rect.bottom - s(6);
            let max_chip_right = chat_right - s(12);
            for (idx, pf) in st.pending_files.iter().enumerate() {
                let short_name: String = pf.name.chars().take(20).collect();
                let chip_label = format!("{short_name} ×");
                let (tw, _) = cv.measure_text(&chip_label, TextStyle::Small, s(170), false);
                let chip_w = (tw + s(14)).min(max_chip_right - chip_x);
                if chip_w < s(44) {
                    let more = format!("+{} lagi", st.pending_files.len() - idx);
                    cv.draw_text(
                        &more,
                        RECT {
                            left: chip_x,
                            top: chip_top,
                            right: max_chip_right,
                            bottom: chip_bot,
                        },
                        TextStyle::Small,
                        p.text_muted,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        false,
                    );
                    break;
                }
                let chip_r = RECT {
                    left: chip_x,
                    top: chip_top,
                    right: chip_x + chip_w,
                    bottom: chip_bot,
                };
                cv.rounded_card(chip_r, p.input_bg, p.border, s(5) as f32);
                cv.draw_text(
                    &chip_label,
                    RECT {
                        left: chip_r.left + s(6),
                        top: chip_r.top,
                        right: chip_r.right - s(6),
                        bottom: chip_r.bottom,
                    },
                    TextStyle::Small,
                    p.text,
                    HAlign::Center,
                    VAlign::Center,
                    false,
                    true,
                );
                layout.hits.push(HitRegion {
                    rect: chip_r,
                    action: UiAction::ClickRemovePending(idx),
                });
                chip_x = chip_r.right + s(6);
            }
        }

        // Composer bar
        let comp_top = st.height - composer_h;
        cv.fill_rect(
            RECT {
                left: pane_x,
                top: comp_top,
                right: chat_right,
                bottom: st.height,
            },
            p.composer_bg,
        );
        cv.hline(pane_x, chat_right, comp_top, p.border);

        let emoji_btn = RECT {
            left: pane_x + s(10),
            top: comp_top + s(10),
            right: pane_x + s(40),
            bottom: st.height - s(10),
        };
        draw_button(
            cv,
            emoji_btn,
            "☺",
            if st.picker_open { p.accent } else { p.input_bg },
            if st.picker_open { p.accent_text } else { p.text_muted },
            TextStyle::Bold,
            s(6) as f32,
        );
        layout.hits.push(HitRegion {
            rect: emoji_btn,
            action: UiAction::ClickToggleEmojiPicker,
        });

        let send_w = s(76);
        let input_frame = RECT {
            left: pane_x + s(45),
            top: comp_top + s(8),
            right: (chat_right - send_w - s(20)).max(pane_x + s(100)),
            bottom: st.height - s(8),
        };
        cv.rounded_card(input_frame, p.input_bg, p.border, s(6) as f32);

        let send_rect = RECT {
            left: chat_right - send_w - s(10),
            top: comp_top + s(10),
            right: chat_right - s(10),
            bottom: st.height - s(10),
        };
        let send_label = if st.edit_target.is_some() {
            "Simpan"
        } else {
            "Kirim"
        };
        draw_button(
            cv,
            send_rect,
            send_label,
            p.accent,
            p.accent_text,
            TextStyle::Semibold,
            s(6) as f32,
        );
        layout.hits.push(HitRegion {
            rect: send_rect,
            action: UiAction::ClickSend,
        });
    } else {
        cv.draw_text(
            "WhatsLite v1.0.0 siap digunakan.\n\n• Setting (pojok kanan atas) — Latar Belakang (Tray), Autostart, Penyimpanan & Cache, Tema, Wallpaper, & Suara Notifikasi\n• Ctrl+V / Drag & Drop — Paste screenshot atau seret foto/dokumen (bisa Sensor Foto & kirim HD Kualitas Asli)\n• Klik kutipan balasan — Lompat langsung ke pesan asli bahkan lintas halaman arsip\n• Klik kanan chat — Pin, Bisukan, Arsipkan, atau Tandai Belum Dibaca\n• Tautan wa.me / whatsapp:// — Langsung membuka percakapan di WhatsLite",
            RECT {
                left: pane_x + s(32),
                top: msg_top + s(48),
                right: chat_right - s(32),
                bottom: msg_bottom - s(24),
            },
            TextStyle::Regular,
            p.text_muted,
            HAlign::Left,
            VAlign::Top,
            true,
            false,
        );
    }

    // Right side drawer: Storage & Cache Manager, Info Chat/Grup, or Per-chat Gallery
    if gallery_w > 0 {
        cv.vline(chat_right, header_h + 1, st.height, p.border);
        let drawer_rect = RECT {
            left: chat_right + 1,
            top: header_h + 1,
            right: st.width,
            bottom: st.height,
        };
        if st.storage_open {
            layout.gallery_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            layout.max_gallery_scroll = 0;
            layout.info_rect = drawer_rect;
            layout.max_info_scroll = 0;
            paint_storage_panel(cv, st, layout, drawer_rect);
        } else if st.info_open && st.active_chat.is_some() {
            layout.gallery_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            layout.max_gallery_scroll = 0;
            layout.info_rect = drawer_rect;
            paint_info_panel(cv, st, layout, drawer_rect);
        } else if st.active_chat.is_some() {
            layout.gallery_rect = drawer_rect;
            paint_gallery_panel(cv, st, layout, drawer_rect);
        } else {
            layout.gallery_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            layout.max_gallery_scroll = 0;
        }
    } else {
        layout.gallery_rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        layout.max_gallery_scroll = 0;
    }
}

fn paint_chat_list(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
    list_top: i32,
    sidebar_w: i32,
) {
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    let row_h = s(58);
    let total_h = (st.chats.len() as i32) * row_h;
    let view_h = (st.height - list_top).max(1);
    layout.max_chat_scroll = (total_h - view_h).max(0);
    let scroll = st.chat_scroll.clamp(0, layout.max_chat_scroll);

    if st.chats.is_empty() {
        cv.draw_text(
            "Belum ada percakapan tersimpan.",
            RECT {
                left: s(14),
                top: list_top + s(18),
                right: sidebar_w - s(14),
                bottom: list_top + s(48),
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Left,
            VAlign::Top,
            true,
            false,
        );
        return;
    }

    let first_idx = (scroll / row_h).max(0) as usize;
    let last_idx = (((scroll + view_h) / row_h) + 1)
        .min(st.chats.len() as i32)
        .max(0) as usize;

    for (idx, chat) in st.chats.iter().enumerate().take(last_idx).skip(first_idx) {
        let y = list_top + (idx as i32) * row_h - scroll;
        let row_rect = RECT {
            left: 0,
            top: y,
            right: sidebar_w,
            bottom: y + row_h,
        };
        if row_rect.bottom <= list_top || row_rect.top >= st.height {
            continue;
        }
        let is_active = st.active_chat == Some(chat.jid.as_str());
        let bg = if is_active {
            p.sidebar_active
        } else if st.hover_chat == Some(idx) {
            p.sidebar_hover
        } else {
            p.sidebar_bg
        };
        cv.fill_rect(row_rect, bg);
        if is_active {
            cv.fill_rect(
                RECT {
                    left: 0,
                    top: y + s(6),
                    right: s(3),
                    bottom: y + row_h - s(6),
                },
                p.accent,
            );
        }

        let av_sz = s(36);
        let av_rect = RECT {
            left: s(10),
            top: y + (row_h - av_sz) / 2,
            right: s(10) + av_sz,
            bottom: y + (row_h + av_sz) / 2,
        };
        draw_contact_avatar(
            cv,
            chat.avatar_path.as_deref(),
            &chat.name,
            &chat.jid,
            av_rect,
            None,
        );
        let text_x = av_rect.right + s(10);

        let time_str = if chat.muted {
            format!("🔇 {}", format_short_time(chat.last_ts))
        } else {
            format_short_time(chat.last_ts)
        };
        let time_w = s(if chat.muted { 68 } else { 52 });
        let pin_prefix = if chat.pinned { "📌 " } else { "" };
        let group_prefix = if chat.is_group { "[G] " } else { "" };
        let title = format!("{pin_prefix}{group_prefix}{}", chat.name);
        cv.draw_text(
            &title,
            RECT {
                left: text_x,
                top: y + s(8),
                right: sidebar_w - time_w - s(10),
                bottom: y + s(29),
            },
            TextStyle::Semibold,
            p.text,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.draw_text(
            &time_str,
            RECT {
                left: sidebar_w - time_w - s(10),
                top: y + s(9),
                right: sidebar_w - s(10),
                bottom: y + s(28),
            },
            TextStyle::Small,
            if chat.unread > 0 { p.accent } else { p.text_muted },
            HAlign::Right,
            VAlign::Center,
            false,
            false,
        );

        let badge_w = if chat.unread > 99 {
            s(30)
        } else if chat.unread > 0 {
            s(22)
        } else {
            0
        };
        let mention_w = if chat.unread_mentions > 0 { s(20) } else { 0 };
        let right_badges = badge_w
            + mention_w
            + if badge_w > 0 && mention_w > 0 { s(4) } else { 0 };
        let preview_right = if right_badges > 0 {
            sidebar_w - right_badges - s(16)
        } else {
            sidebar_w - s(10)
        };
        let typing_row = st.typing_map.get(&chat.jid);
        let draft_row = st
            .drafts
            .get(&chat.jid)
            .filter(|d| !d.trim().is_empty())
            .map(|d| format!("[Draft] {}", d.trim()));
        let (preview_str, preview_color): (&str, COLORREF) = if let Some(t) = typing_row {
            (t.as_str(), p.accent)
        } else if let Some(ref d) = draft_row {
            (d.as_str(), p.warning)
        } else if chat.last_preview.is_empty() {
            ("Belum ada pesan", p.text_muted)
        } else {
            (chat.last_preview.as_str(), p.text_muted)
        };
        cv.draw_text(
            preview_str,
            RECT {
                left: text_x,
                top: y + s(31),
                right: preview_right,
                bottom: y + row_h - s(6),
            },
            TextStyle::Small,
            preview_color,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );

        let badge_h = s(18);
        let mut badge_right = sidebar_w - s(10);
        if chat.unread > 0 {
            let badge_txt = if chat.unread > 99 {
                "99+".to_owned()
            } else {
                chat.unread.to_string()
            };
            let badge_rect = RECT {
                left: badge_right - badge_w,
                top: y + s(32),
                right: badge_right,
                bottom: y + s(32) + badge_h,
            };
            cv.rounded_card(badge_rect, p.badge_bg, p.badge_bg, (badge_h / 2) as f32);
            cv.draw_text(
                &badge_txt,
                badge_rect,
                TextStyle::Small,
                p.badge_text,
                HAlign::Center,
                VAlign::Center,
                false,
                false,
            );
            badge_right = badge_rect.left - s(4);
        }
        if chat.unread_mentions > 0 {
            let at_rect = RECT {
                left: badge_right - mention_w,
                top: y + s(32),
                right: badge_right,
                bottom: y + s(32) + badge_h,
            };
            cv.rounded_card(at_rect, p.accent, p.accent, (badge_h / 2) as f32);
            cv.draw_text(
                "@",
                at_rect,
                TextStyle::Semibold,
                p.accent_text,
                HAlign::Center,
                VAlign::Center,
                false,
                false,
            );
        }

        cv.hline(text_x, sidebar_w - s(8), y + row_h - 1, p.border);
        let hit = clamp_rect_y(row_rect, list_top, st.height);
        if hit.bottom > hit.top {
            layout.hits.push(HitRegion {
                rect: hit,
                action: UiAction::SelectChat(idx),
            });
            layout.chat_rows.push(ChatRowHit {
                rect: hit,
                chat_index: idx,
            });
        }
    }
}

fn paint_search_hits(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
    hits: &[ChatMessage],
    list_top: i32,
    sidebar_w: i32,
) {
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    let bar_h = s(28);
    let bar = RECT {
        left: 0,
        top: list_top,
        right: sidebar_w,
        bottom: list_top + bar_h,
    };
    cv.fill_rect(bar, p.quote_bg);
    cv.draw_text(
        &format!("Hasil pesan ({}) · × Tutup", hits.len()),
        RECT {
            left: s(10),
            top: bar.top,
            right: sidebar_w - s(10),
            bottom: bar.bottom,
        },
        TextStyle::Small,
        p.accent,
        HAlign::Left,
        VAlign::Center,
        false,
        false,
    );
    layout.hits.push(HitRegion {
        rect: bar,
        action: UiAction::ClearSearchHits,
    });

    let row_h = s(54);
    let y0 = list_top + bar_h;
    for (idx, m) in hits.iter().enumerate() {
        let y = y0 + (idx as i32) * row_h;
        if y >= st.height {
            break;
        }
        let r = RECT {
            left: 0,
            top: y,
            right: sidebar_w,
            bottom: y + row_h,
        };
        cv.draw_text(
            &format!("{} · {}", m.sender_name, format_short_time(m.ts)),
            RECT {
                left: s(10),
                top: y + s(6),
                right: sidebar_w - s(10),
                bottom: y + s(24),
            },
            TextStyle::Semibold,
            p.text,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.draw_text(
            &m.body,
            RECT {
                left: s(10),
                top: y + s(26),
                right: sidebar_w - s(10),
                bottom: y + row_h - s(6),
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.hline(s(10), sidebar_w - s(8), y + row_h - 1, p.border);
        let hit = clamp_rect_y(r, y0, st.height);
        if hit.bottom > hit.top {
            layout.hits.push(HitRegion {
                rect: hit,
                action: UiAction::SelectSearchHit(idx),
            });
        }
    }
}

fn paint_starred_hits(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
    hits: &[ChatMessage],
    list_top: i32,
    sidebar_w: i32,
) {
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    let bar_h = s(28);
    let bar = RECT {
        left: 0,
        top: list_top,
        right: sidebar_w,
        bottom: list_top + bar_h,
    };
    cv.fill_rect(bar, p.quote_bg);
    cv.draw_text(
        &format!("⭐ Pesan Berbintang ({})", hits.len()),
        RECT {
            left: s(10),
            top: bar.top,
            right: sidebar_w - s(10),
            bottom: bar.bottom,
        },
        TextStyle::Small,
        p.accent,
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );

    let y0 = list_top + bar_h;
    if hits.is_empty() {
        layout.max_chat_scroll = 0;
        cv.draw_text(
            "Belum ada pesan berbintang.\nKlik kanan pesan → Bintangi pesan ⭐",
            RECT {
                left: s(12),
                top: y0 + s(16),
                right: sidebar_w - s(12),
                bottom: y0 + s(64),
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Left,
            VAlign::Top,
            true,
            false,
        );
        return;
    }

    let row_h = s(56);
    let total_h = (hits.len() as i32) * row_h;
    let view_h = (st.height - y0).max(1);
    layout.max_chat_scroll = (total_h - view_h).max(0);
    let scroll = st.chat_scroll.clamp(0, layout.max_chat_scroll);

    for (idx, m) in hits.iter().enumerate() {
        let y = y0 + (idx as i32) * row_h - scroll;
        if y + row_h <= y0 || y >= st.height {
            continue;
        }
        let r = RECT {
            left: 0,
            top: y,
            right: sidebar_w,
            bottom: y + row_h,
        };
        let chat_title = st
            .chats
            .iter()
            .find(|c| c.jid == m.chat_jid)
            .map(|c| c.name.as_str())
            .unwrap_or(&m.sender_name);
        cv.draw_text(
            &format!("★ {chat_title} · {}", format_short_time(m.ts)),
            RECT {
                left: s(10),
                top: y + s(7),
                right: sidebar_w - s(10),
                bottom: y + s(25),
            },
            TextStyle::Semibold,
            p.text,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        let preview = if !m.body.is_empty() {
            m.body.as_str()
        } else {
            m.kind.label()
        };
        cv.draw_text(
            preview,
            RECT {
                left: s(10),
                top: y + s(27),
                right: sidebar_w - s(10),
                bottom: y + row_h - s(6),
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.hline(s(10), sidebar_w - s(8), y + row_h - 1, p.border);
        let hit = clamp_rect_y(r, y0, st.height);
        if hit.bottom > hit.top {
            layout.hits.push(HitRegion {
                rect: hit,
                action: UiAction::SelectStarredHit(idx),
            });
        }
    }
}

struct MeasuredBubble {
    total_h: i32,
    bubble_w: i32,
    sender_h: i32,
    fwd_h: i32,
    quote_h: i32,
    media_h: i32,
    is_photo_preview: bool,
    is_sticker_preview: bool,
    is_voice_player: bool,
    is_poll_card: bool,
    is_location_card: bool,
    is_contact_card: bool,
    body_h: i32,
    react_h: i32,
    rich: RichText,
}

fn previewable_image_path(msg: &ChatMessage) -> Option<(&Path, bool)> {
    if msg.deleted || msg.view_once || msg.kind != MessageKind::Image {
        return None;
    }
    let media = msg.media.as_ref()?;
    if let Some(p) = media.local_path.as_deref()
        && p.is_file()
    {
        return Some((p, true));
    }
    if let Some(p) = media.thumb_path.as_deref()
        && p.is_file()
    {
        return Some((p, false));
    }
    None
}

fn previewable_sticker_path(msg: &ChatMessage) -> Option<&Path> {
    if msg.deleted || msg.kind != MessageKind::Sticker {
        return None;
    }
    let media = msg.media.as_ref()?;
    media.local_path.as_deref().filter(|p| p.is_file())
}

fn paint_messages(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
    pane_x: i32,
    pane_w: i32,
    top: i32,
    bottom: i32,
) {
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    let view_h = (bottom - top).max(1);
    let pad_x = s(16);
    let max_bubble_w = ((pane_w - pad_x * 2) * 72 / 100).clamp(s(160), s(560));
    let inner_pad = s(10);
    let gap = s(6);
    let can_request_phone_history =
        !st.has_more_messages && !st.messages.is_empty() && matches!(st.link, LinkState::Connected { .. });
    let older_btn_h = if st.has_more_messages || can_request_phone_history {
        s(36)
    } else {
        0
    };
    let is_group = st.active_chat.is_some_and(|j| j.ends_with("@g.us"));

    let date_div_h = s(30);
    let mut measured = Vec::with_capacity(st.messages.len());
    let mut date_labels: Vec<Option<String>> = Vec::with_capacity(st.messages.len());
    let mut msg_doc_ys: Vec<i32> = Vec::with_capacity(st.messages.len());
    let mut content_h = s(12) + older_btn_h;

    for (idx, msg) in st.messages.iter().enumerate() {
        let day = local_day_key(msg.ts);
        let prev_day = if idx > 0 {
            local_day_key(st.messages[idx - 1].ts)
        } else {
            i64::MIN
        };
        let label = if day != 0 && (idx == 0 || day != prev_day) {
            content_h += date_div_h;
            Some(format_date_divider(msg.ts))
        } else {
            None
        };
        date_labels.push(label);

        let same_prev_sender = idx > 0
            && date_labels[idx].is_none()
            && !msg.from_me
            && !st.messages[idx - 1].from_me
            && st.messages[idx - 1].sender_jid == msg.sender_jid;
        let show_sender = is_group && !msg.from_me && !same_prev_sender;
        let m = measure_bubble(cv, msg, show_sender, max_bubble_w, inner_pad, st.dpi);
        msg_doc_ys.push(content_h + m.total_h / 2);
        content_h += m.total_h + gap;
        measured.push(m);
    }
    content_h += s(10);

    layout.max_msg_scroll = (content_h - view_h).max(0);
    // Record exact scroll-from-bottom targets so quote clicks and Ctrl+F center any message cleanly.
    layout.msg_scroll_targets.clear();
    for doc_center_y in &msg_doc_ys {
        let desired_scroll_top = (doc_center_y - view_h / 2).clamp(0, layout.max_msg_scroll);
        let target_from_bottom = (layout.max_msg_scroll - desired_scroll_top).clamp(0, layout.max_msg_scroll);
        layout.msg_scroll_targets.push(target_from_bottom);
    }
    let scroll_from_bottom = st.msg_scroll.clamp(0, layout.max_msg_scroll);
    let scroll_top = (layout.max_msg_scroll - scroll_from_bottom).max(0);

    let mut cursor_y = top + s(10) - scroll_top;

    if st.has_more_messages || can_request_phone_history {
        let (btn_label, btn_action, btn_w) = if st.has_more_messages {
            ("↑ Muat pesan lebih lama", Some(UiAction::LoadOlder), s(188))
        } else if st.loading_older_from_phone {
            ("⏳ Meminta riwayat dari HP...", None, s(212))
        } else {
            (
                "☁ Tarik riwayat lebih lama dari HP",
                Some(UiAction::RequestOlderFromPhone),
                s(228),
            )
        };
        let btn_rect = RECT {
            left: pane_x + (pane_w - btn_w) / 2,
            top: cursor_y,
            right: pane_x + (pane_w + btn_w) / 2,
            bottom: cursor_y + s(28),
        };
        if btn_rect.bottom > top && btn_rect.top < bottom {
            draw_button(
                cv,
                btn_rect,
                btn_label,
                p.sidebar_bg,
                if btn_action.is_some() { p.accent } else { p.text_muted },
                TextStyle::Small,
                s(8) as f32,
            );
            if let Some(action) = btn_action {
                let hit = clamp_rect_y(btn_rect, top, bottom);
                if hit.bottom > hit.top {
                    layout.hits.push(HitRegion { rect: hit, action });
                }
            }
        }
        cursor_y += older_btn_h;
    }

    if st.messages.is_empty() {
        cv.draw_text(
            "Belum ada pesan di percakapan ini.",
            RECT {
                left: pane_x + s(24),
                top: top + s(32),
                right: pane_x + pane_w - s(24),
                bottom: top + s(64),
            },
            TextStyle::Regular,
            p.text_muted,
            HAlign::Left,
            VAlign::Top,
            false,
            false,
        );
        return;
    }

    for (idx, (msg, m)) in st.messages.iter().zip(measured.iter()).enumerate() {
        if let Some(date_txt) = &date_labels[idx] {
            let dy = cursor_y;
            cursor_y += date_div_h;
            if dy + date_div_h > top && dy < bottom {
                let (dw, _) = cv.measure_text(date_txt, TextStyle::Small, s(180), false);
                let pill_w = (dw + s(22)).clamp(s(76), s(190));
                let pill_h = s(22);
                let pill = RECT {
                    left: pane_x + (pane_w - pill_w) / 2,
                    top: dy + (date_div_h - pill_h) / 2,
                    right: pane_x + (pane_w + pill_w) / 2,
                    bottom: dy + (date_div_h + pill_h) / 2,
                };
                cv.rounded_card(pill, p.sidebar_bg, p.border, (pill_h / 2) as f32);
                cv.draw_text(
                    date_txt,
                    pill,
                    TextStyle::Small,
                    p.text_muted,
                    HAlign::Center,
                    VAlign::Center,
                    false,
                    false,
                );
            }
        }

        let y = cursor_y;
        cursor_y += m.total_h + gap;

        if y + m.total_h <= top || y >= bottom {
            continue;
        }

        let bx = if msg.from_me {
            pane_x + pane_w - pad_x - m.bubble_w
        } else {
            pane_x + pad_x
        };
        let bubble_h = m.total_h - m.react_h;
        let bubble_rect = RECT {
            left: bx,
            top: y,
            right: bx + m.bubble_w,
            bottom: y + bubble_h,
        };
        let is_highlighted = st.highlight_msg_id == Some(msg.id.as_str());
        if m.is_sticker_preview && !is_highlighted {
            // Transparent-friendly subtle backdrop so alpha stickers float cleanly over any wallpaper.
            cv.fill_rect_alpha(bubble_rect, p.bg, 0.25);
        } else {
            let fill = if msg.from_me { p.bubble_out } else { p.bubble_in };
            let border = if is_highlighted { p.accent } else { p.bubble_border };
            cv.rounded_card(bubble_rect, fill, border, s(8) as f32);
            if is_highlighted {
                cv.fill_rect_alpha(
                    RECT {
                        left: bubble_rect.left + 2,
                        top: bubble_rect.top + 2,
                        right: bubble_rect.right - 2,
                        bottom: bubble_rect.bottom - 2,
                    },
                    p.accent,
                    0.14,
                );
            }
        }

        let mut cy = y + s(7);
        let text_left = bx + inner_pad;
        let text_right = bx + m.bubble_w - inner_pad;

        if m.sender_h > 0 {
            cv.draw_text(
                &msg.sender_name,
                RECT {
                    left: text_left,
                    top: cy,
                    right: text_right,
                    bottom: cy + m.sender_h,
                },
                TextStyle::Semibold,
                p.accent,
                HAlign::Left,
                VAlign::Center,
                false,
                true,
            );
            cy += m.sender_h;
        }

        if m.fwd_h > 0 {
            cv.draw_text(
                "↪ Diteruskan",
                RECT {
                    left: text_left,
                    top: cy,
                    right: text_right,
                    bottom: cy + m.fwd_h,
                },
                TextStyle::Italic,
                p.text_muted,
                HAlign::Left,
                VAlign::Center,
                false,
                true,
            );
            cy += m.fwd_h;
        }

        if let Some(q) = &msg.quote
            && m.quote_h > 0
        {
            let q_rect = RECT {
                left: text_left,
                top: cy,
                right: text_right,
                bottom: cy + m.quote_h - s(4),
            };
            cv.rounded_card(q_rect, p.quote_bg, p.quote_bg, s(4) as f32);
            cv.fill_rect(
                RECT {
                    left: q_rect.left,
                    top: q_rect.top,
                    right: q_rect.left + s(3),
                    bottom: q_rect.bottom,
                },
                p.accent,
            );
            cv.draw_text(
                &q.sender,
                RECT {
                    left: q_rect.left + s(8),
                    top: q_rect.top + s(2),
                    right: q_rect.right - s(6),
                    bottom: q_rect.top + s(18),
                },
                TextStyle::Small,
                p.accent,
                HAlign::Left,
                VAlign::Center,
                false,
                true,
            );
            cv.draw_text(
                &q.preview,
                RECT {
                    left: q_rect.left + s(8),
                    top: q_rect.top + s(17),
                    right: q_rect.right - s(6),
                    bottom: q_rect.bottom - s(2),
                },
                TextStyle::Small,
                p.text_muted,
                HAlign::Left,
                VAlign::Center,
                false,
                true,
            );
            let q_hit = clamp_rect_y(q_rect, top, bottom);
            if q_hit.bottom > q_hit.top {
                layout.hits.push(HitRegion {
                    rect: q_hit,
                    action: UiAction::ClickQuote(idx),
                });
            }
            cy += m.quote_h;
        }

        if msg.deleted {
            cv.draw_text(
                "🚫 Pesan ini telah dihapus",
                RECT {
                    left: text_left,
                    top: cy,
                    right: text_right,
                    bottom: cy + m.body_h + s(2),
                },
                TextStyle::Italic,
                p.text_muted,
                HAlign::Left,
                VAlign::Top,
                true,
                false,
            );
        } else {
            if m.media_h > 0
                && (msg.media.is_some()
                    || msg.view_once
                    || m.is_poll_card
                    || m.is_location_card
                    || m.is_contact_card
                    || msg.kind != MessageKind::Text)
            {
                let m_rect = RECT {
                    left: text_left,
                    top: cy,
                    right: text_right,
                    bottom: cy + m.media_h - s(4),
                };
                let mut push_default_attachment_hit = true;
                if msg.view_once {
                    cv.rounded_card(m_rect, p.quote_bg, p.accent, s(8) as f32);
                    let title = format!("① {} sekali lihat", msg.kind.label());
                    cv.draw_text(
                        &title,
                        RECT {
                            left: m_rect.left + s(10),
                            top: m_rect.top + s(3),
                            right: m_rect.right - s(10),
                            bottom: m_rect.top + s(22),
                        },
                        TextStyle::Semibold,
                        p.accent,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );
                    cv.draw_text(
                        "Hanya dapat dibuka di HP WhatsApp",
                        RECT {
                            left: m_rect.left + s(10),
                            top: m_rect.top + s(22),
                            right: m_rect.right - s(10),
                            bottom: m_rect.bottom - s(3),
                        },
                        TextStyle::Small,
                        p.text_muted,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );
                } else if m.is_voice_player {
                    push_default_attachment_hit = false;
                    let is_this = st
                        .voice_state
                        .is_some_and(|v| v.chat_jid == msg.chat_jid && v.msg_id == msg.id);
                    let is_playing = is_this && st.voice_state.is_some_and(|v| v.playing);
                    cv.rounded_card(
                        m_rect,
                        p.quote_bg,
                        if is_playing { p.accent } else { p.border },
                        s(8) as f32,
                    );
                    let play_sz = s(32);
                    let play_r = RECT {
                        left: m_rect.left + s(8),
                        top: m_rect.top + (m_rect.bottom - m_rect.top - play_sz) / 2,
                        right: m_rect.left + s(8) + play_sz,
                        bottom: m_rect.top + (m_rect.bottom - m_rect.top + play_sz) / 2,
                    };
                    cv.draw_circle(play_r, p.accent, p.accent);
                    cv.draw_text(
                        if is_playing { "⏸" } else { "▶" },
                        play_r,
                        TextStyle::Semibold,
                        p.accent_text,
                        HAlign::Center,
                        VAlign::Center,
                        false,
                        false,
                    );

                    let spd_w = s(34);
                    let spd_h = s(22);
                    let spd_r = RECT {
                        left: m_rect.right - spd_w - s(8),
                        top: m_rect.top + (m_rect.bottom - m_rect.top - spd_h) / 2,
                        right: m_rect.right - s(8),
                        bottom: m_rect.top + (m_rect.bottom - m_rect.top + spd_h) / 2,
                    };
                    let spd_lbl = match st.voice_speed_x10 {
                        15 => "1.5x",
                        20 => "2x",
                        _ => "1x",
                    };
                    draw_button(
                        cv,
                        spd_r,
                        spd_lbl,
                        if is_playing { p.accent } else { p.input_bg },
                        if is_playing { p.accent_text } else { p.text },
                        TextStyle::Small,
                        (spd_h / 2) as f32,
                    );

                    let track_left = play_r.right + s(10);
                    let track_right = spd_r.left - s(8);
                    let track_w = (track_right - track_left).max(s(40));
                    let track_y = m_rect.top + s(15);
                    let track_r = RECT {
                        left: track_left,
                        top: track_y,
                        right: track_right,
                        bottom: track_y + s(5),
                    };
                    cv.rounded_card(track_r, p.border, p.border, s(2) as f32);
                    let frac = if let Some(vs) = st.voice_state.filter(|_| is_this) {
                        if vs.total_ms > 0 {
                            (vs.pos_ms as f32 / vs.total_ms as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        }
                    } else {
                        0.0
                    };
                    let fill_w = ((track_w as f32) * frac).round() as i32;
                    if fill_w > 0 {
                        cv.rounded_card(
                            RECT {
                                left: track_left,
                                top: track_y,
                                right: (track_left + fill_w).min(track_right),
                                bottom: track_y + s(5),
                            },
                            p.accent,
                            p.accent,
                            s(2) as f32,
                        );
                    }
                    let voice_sub = if let Some(vs) = st.voice_state.filter(|_| is_this) {
                        format!(
                            "{} / {}",
                            format_duration_ms(vs.pos_ms),
                            format_duration_ms(vs.total_ms)
                        )
                    } else if msg
                        .media
                        .as_ref()
                        .and_then(|mm| mm.local_path.as_ref())
                        .is_some_and(|lp| lp.is_file())
                    {
                        let sz = msg
                            .media
                            .as_ref()
                            .and_then(|mm| mm.size)
                            .map(|b| format!(" · {}", format_bytes(b)))
                            .unwrap_or_default();
                        format!("Pesan suara{sz} · Klik ▶")
                    } else {
                        "Pesan suara · Klik ▶ unduh & putar".into()
                    };
                    cv.draw_text(
                        &voice_sub,
                        RECT {
                            left: track_left,
                            top: m_rect.top + s(23),
                            right: track_right,
                            bottom: m_rect.bottom - s(4),
                        },
                        TextStyle::Small,
                        if is_playing { p.accent } else { p.text_muted },
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );

                    let play_hit = clamp_rect_y(
                        RECT {
                            left: m_rect.left,
                            top: m_rect.top,
                            right: spd_r.left - s(2),
                            bottom: m_rect.bottom,
                        },
                        top,
                        bottom,
                    );
                    if play_hit.bottom > play_hit.top {
                        layout.hits.push(HitRegion {
                            rect: play_hit,
                            action: UiAction::ClickVoicePlay(idx),
                        });
                    }
                    let spd_hit = clamp_rect_y(spd_r, top, bottom);
                    if spd_hit.bottom > spd_hit.top {
                        layout.hits.push(HitRegion {
                            rect: spd_hit,
                            action: UiAction::ClickVoiceSpeed,
                        });
                    }
                } else if m.is_poll_card
                    && let Some(poll) = &msg.poll
                {
                    push_default_attachment_hit = false;
                    let total_votes: u32 = poll.options.iter().map(|o| o.votes).sum();
                    cv.draw_text(
                        &format!("📊 {}", poll.question),
                        RECT {
                            left: m_rect.left,
                            top: m_rect.top,
                            right: m_rect.right,
                            bottom: m_rect.top + s(22),
                        },
                        TextStyle::Semibold,
                        p.text,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );
                    let mode_lbl = if poll.selectable_count == 1 {
                        "Pilih satu"
                    } else {
                        "Pilih beberapa"
                    };
                    cv.draw_text(
                        &format!("Polling · {mode_lbl} · {total_votes} suara"),
                        RECT {
                            left: m_rect.left,
                            top: m_rect.top + s(21),
                            right: m_rect.right,
                            bottom: m_rect.top + s(37),
                        },
                        TextStyle::Small,
                        p.text_muted,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );
                    let mut oy = m_rect.top + s(40);
                    for (oi, opt) in poll.options.iter().take(12).enumerate() {
                        let opt_r = RECT {
                            left: m_rect.left,
                            top: oy,
                            right: m_rect.right,
                            bottom: oy + s(28),
                        };
                        cv.rounded_card(
                            opt_r,
                            p.quote_bg,
                            if opt.voted_by_me { p.accent } else { p.border },
                            s(6) as f32,
                        );
                        if total_votes > 0 && opt.votes > 0 {
                            let pct = (opt.votes as f32 / total_votes as f32).clamp(0.0, 1.0);
                            let bw = (((opt_r.right - opt_r.left - 4) as f32) * pct).round() as i32;
                            if bw > 2 {
                                cv.fill_rect_alpha(
                                    RECT {
                                        left: opt_r.left + 2,
                                        top: opt_r.top + 2,
                                        right: (opt_r.left + 2 + bw).min(opt_r.right - 2),
                                        bottom: opt_r.bottom - 2,
                                    },
                                    p.accent,
                                    if opt.voted_by_me { 0.24 } else { 0.13 },
                                );
                            }
                        }
                        let opt_lbl = if opt.voted_by_me {
                            format!("✓ {}", opt.name)
                        } else {
                            format!("○ {}", opt.name)
                        };
                        let cnt_w = s(34);
                        cv.draw_text(
                            &opt_lbl,
                            RECT {
                                left: opt_r.left + s(8),
                                top: opt_r.top,
                                right: opt_r.right - cnt_w - s(6),
                                bottom: opt_r.bottom,
                            },
                            if opt.voted_by_me {
                                TextStyle::Semibold
                            } else {
                                TextStyle::Small
                            },
                            if opt.voted_by_me { p.accent } else { p.text },
                            HAlign::Left,
                            VAlign::Center,
                            false,
                            true,
                        );
                        cv.draw_text(
                            &opt.votes.to_string(),
                            RECT {
                                left: opt_r.right - cnt_w,
                                top: opt_r.top,
                                right: opt_r.right - s(8),
                                bottom: opt_r.bottom,
                            },
                            TextStyle::Small,
                            p.text_muted,
                            HAlign::Right,
                            VAlign::Center,
                            false,
                            false,
                        );
                        let opt_hit = clamp_rect_y(opt_r, top, bottom);
                        if opt_hit.bottom > opt_hit.top {
                            layout.hits.push(HitRegion {
                                rect: opt_hit,
                                action: UiAction::ClickPollOption(idx, oi),
                            });
                        }
                        oy += s(32);
                    }
                } else if m.is_location_card
                    && let Some(loc) = &msg.location
                {
                    push_default_attachment_hit = false;
                    cv.rounded_card(m_rect, p.quote_bg, p.border, s(8) as f32);
                    cv.fill_rect(
                        RECT {
                            left: m_rect.left,
                            top: m_rect.top + s(4),
                            right: m_rect.left + s(3),
                            bottom: m_rect.bottom - s(4),
                        },
                        p.accent,
                    );
                    let title = if !loc.name.is_empty() {
                        loc.name.as_str()
                    } else {
                        "Lokasi Dibagikan"
                    };
                    cv.draw_text(
                        &format!("📍 {title}"),
                        RECT {
                            left: m_rect.left + s(10),
                            top: m_rect.top + s(4),
                            right: m_rect.right - s(8),
                            bottom: m_rect.top + s(23),
                        },
                        TextStyle::Semibold,
                        p.text,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );
                    let sub = if !loc.address.is_empty() {
                        loc.address.clone()
                    } else {
                        format!("{:.5}, {:.5}", loc.lat, loc.lon)
                    };
                    cv.draw_text(
                        &sub,
                        RECT {
                            left: m_rect.left + s(10),
                            top: m_rect.top + s(22),
                            right: m_rect.right - s(8),
                            bottom: m_rect.top + s(40),
                        },
                        TextStyle::Small,
                        p.text_muted,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );
                    cv.draw_text(
                        "Buka di Google Maps ↗",
                        RECT {
                            left: m_rect.left + s(10),
                            top: m_rect.top + s(40),
                            right: m_rect.right - s(8),
                            bottom: m_rect.bottom - s(3),
                        },
                        TextStyle::Small,
                        p.accent,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );
                    let hit = clamp_rect_y(m_rect, top, bottom);
                    if hit.bottom > hit.top {
                        layout.hits.push(HitRegion {
                            rect: hit,
                            action: UiAction::ClickLocation(idx),
                        });
                    }
                } else if m.is_contact_card
                    && let Some(c) = &msg.contact
                {
                    push_default_attachment_hit = false;
                    cv.rounded_card(m_rect, p.quote_bg, p.border, s(8) as f32);
                    let av_sz = s(36);
                    let av_r = RECT {
                        left: m_rect.left + s(8),
                        top: m_rect.top + (m_rect.bottom - m_rect.top - av_sz) / 2,
                        right: m_rect.left + s(8) + av_sz,
                        bottom: m_rect.top + (m_rect.bottom - m_rect.top + av_sz) / 2,
                    };
                    draw_contact_avatar(cv, None, &c.display_name, &c.display_name, av_r, None);
                    let btn_w = s(68);
                    let btn_h = s(24);
                    let btn_r = RECT {
                        left: m_rect.right - btn_w - s(8),
                        top: m_rect.top + (m_rect.bottom - m_rect.top - btn_h) / 2,
                        right: m_rect.right - s(8),
                        bottom: m_rect.top + (m_rect.bottom - m_rect.top + btn_h) / 2,
                    };
                    let has_phone = !c.phone.is_empty();
                    if has_phone {
                        draw_button(
                            cv,
                            btn_r,
                            "Chat",
                            p.accent,
                            p.accent_text,
                            TextStyle::Small,
                            s(6) as f32,
                        );
                    }
                    let txt_r_right = if has_phone {
                        btn_r.left - s(6)
                    } else {
                        m_rect.right - s(8)
                    };
                    cv.draw_text(
                        &c.display_name,
                        RECT {
                            left: av_r.right + s(8),
                            top: m_rect.top + s(9),
                            right: txt_r_right,
                            bottom: m_rect.top + s(29),
                        },
                        TextStyle::Semibold,
                        p.text,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );
                    let ph_lbl = if has_phone {
                        c.phone.as_str()
                    } else {
                        "Kartu kontak vCard"
                    };
                    cv.draw_text(
                        ph_lbl,
                        RECT {
                            left: av_r.right + s(8),
                            top: m_rect.top + s(30),
                            right: txt_r_right,
                            bottom: m_rect.bottom - s(8),
                        },
                        TextStyle::Small,
                        p.text_muted,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );
                    if has_phone {
                        let hit = clamp_rect_y(m_rect, top, bottom);
                        if hit.bottom > hit.top {
                            layout.hits.push(HitRegion {
                                rect: hit,
                                action: UiAction::ClickContactStartChat(idx),
                            });
                        }
                    }
                } else if m.is_sticker_preview
                    && let Some(sticker_path) = previewable_sticker_path(msg)
                {
                    let drew = cv.draw_thumbnail(
                        sticker_path,
                        m_rect,
                        s(148) as u32,
                        s(148) as u32,
                    );
                    if !drew {
                        cv.rounded_card(m_rect, p.quote_bg, p.border, s(8) as f32);
                        cv.draw_text(
                            "[Stiker]",
                            m_rect,
                            TextStyle::Small,
                            p.text_muted,
                            HAlign::Center,
                            VAlign::Center,
                            false,
                            false,
                        );
                    }
                } else if m.is_photo_preview
                    && let Some((img_path, is_full)) = previewable_image_path(msg)
                    && let Some(media) = &msg.media
                {
                    cv.rounded_card(m_rect, p.quote_bg, p.border, s(6) as f32);
                    let img_inner = RECT {
                        left: m_rect.left + 2,
                        top: m_rect.top + 2,
                        right: m_rect.right - 2,
                        bottom: m_rect.bottom - 2,
                    };
                    let drew = cv.draw_thumbnail(
                        img_path,
                        img_inner,
                        s(260) as u32,
                        s(190) as u32,
                    );
                    if !drew {
                        cv.draw_text(
                            "[Foto] Klik untuk membuka",
                            img_inner,
                            TextStyle::Small,
                            p.text_muted,
                            HAlign::Center,
                            VAlign::Center,
                            false,
                            true,
                        );
                    }
                    if !is_full {
                        let badge_h = s(22);
                        let overlay = RECT {
                            left: img_inner.left,
                            top: img_inner.bottom - badge_h,
                            right: img_inner.right,
                            bottom: img_inner.bottom,
                        };
                        cv.fill_rect_alpha(overlay, rgb(12, 16, 20), 0.72);
                        let sz = media
                            .size
                            .map(|b| format!(" · {}", format_bytes(b)))
                            .unwrap_or_default();
                        cv.draw_text(
                            &format!("⬇ Klik untuk unduh HD{sz}"),
                            overlay,
                            TextStyle::Small,
                            rgb(245, 248, 252),
                            HAlign::Center,
                            VAlign::Center,
                            false,
                            true,
                        );
                    }
                } else if let Some(media) = &msg.media {
                    cv.rounded_card(m_rect, p.quote_bg, p.border, s(6) as f32);
                    let name = media
                        .file_name
                        .as_deref()
                        .unwrap_or_else(|| msg.kind.label());
                    let size_txt = media
                        .size
                        .map(|b| format!(" · {}", format_bytes(b)))
                        .unwrap_or_default();
                    let status_txt = if media.local_path.is_some() {
                        "Tersimpan · Klik untuk buka"
                    } else if msg.kind == MessageKind::Sticker && media.has_download_key {
                        "Memuat stiker · Klik untuk unduh"
                    } else if media.has_download_key {
                        "Klik untuk unduh"
                    } else {
                        "Lampiran"
                    };
                    cv.draw_text(
                        &format!("[{}] {name}{size_txt}", msg.kind.label()),
                        RECT {
                            left: m_rect.left + s(8),
                            top: m_rect.top + s(3),
                            right: m_rect.right - s(8),
                            bottom: m_rect.top + s(22),
                        },
                        TextStyle::Semibold,
                        p.text,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );
                    cv.draw_text(
                        status_txt,
                        RECT {
                            left: m_rect.left + s(8),
                            top: m_rect.top + s(22),
                            right: m_rect.right - s(8),
                            bottom: m_rect.bottom - s(3),
                        },
                        TextStyle::Small,
                        p.accent,
                        HAlign::Left,
                        VAlign::Center,
                        false,
                        true,
                    );
                }
                if push_default_attachment_hit {
                    let hit = clamp_rect_y(m_rect, top, bottom);
                    if hit.bottom > hit.top {
                        layout.hits.push(HitRegion {
                            rect: hit,
                            action: UiAction::ClickAttachment(idx),
                        });
                    }
                }
                cy += m.media_h;
            }

            if !m.rich.plain.is_empty() && m.body_h > 0 {
                let body_r = RECT {
                    left: text_left,
                    top: cy,
                    right: text_right,
                    bottom: cy + m.body_h + s(2),
                };
                let link_rects = cv.draw_rich_text(&m.rich, body_r, p.text, p.link);
                for (lr, url) in link_rects {
                    let hit = clamp_rect_y(lr, top, bottom);
                    if hit.bottom > hit.top && hit.right > hit.left {
                        layout.links.push(LinkHit { rect: hit, url });
                    }
                }
            }
        }

        let time_str = format_short_time(msg.ts);
        let star_prefix = if msg.starred && !msg.deleted {
            "★ "
        } else {
            ""
        };
        let meta_prefix = if msg.edited && !msg.deleted {
            format!("{star_prefix}diedit · {time_str}")
        } else {
            format!("{star_prefix}{time_str}")
        };
        let ts_top = bubble_rect.bottom - s(19);
        let ts_bot = bubble_rect.bottom - s(4);
        if msg.from_me && !msg.deleted {
            let (tick_str, tick_color) = match msg.status {
                MessageStatus::Pending => ("◷", p.text_muted),
                MessageStatus::Sent => ("✓", p.text_muted),
                MessageStatus::Delivered => ("✓✓", p.text_muted),
                MessageStatus::Read => ("✓✓", p.tick_read),
            };
            let tick_w = s(18);
            cv.draw_text(
                &meta_prefix,
                RECT {
                    left: text_left,
                    top: ts_top,
                    right: text_right - tick_w,
                    bottom: ts_bot,
                },
                TextStyle::Small,
                p.text_muted,
                HAlign::Right,
                VAlign::Center,
                false,
                false,
            );
            cv.draw_text(
                tick_str,
                RECT {
                    left: text_right - tick_w,
                    top: ts_top,
                    right: text_right,
                    bottom: ts_bot,
                },
                TextStyle::Small,
                tick_color,
                HAlign::Right,
                VAlign::Center,
                false,
                false,
            );
        } else {
            cv.draw_text(
                &meta_prefix,
                RECT {
                    left: text_left,
                    top: ts_top,
                    right: text_right,
                    bottom: ts_bot,
                },
                TextStyle::Small,
                p.text_muted,
                HAlign::Right,
                VAlign::Center,
                false,
                false,
            );
        }

        if !msg.reactions.is_empty() && m.react_h > 0 {
            let (rw, _) = cv.measure_text(&msg.reactions, TextStyle::Small, s(140), false);
            let pill_w = (rw + s(14)).clamp(s(32), m.bubble_w);
            let rx_rect = RECT {
                left: bx + s(8),
                top: bubble_rect.bottom - s(3),
                right: bx + s(8) + pill_w,
                bottom: bubble_rect.bottom + m.react_h - s(1),
            };
            cv.rounded_card(rx_rect, p.sidebar_bg, p.border, s(10) as f32);
            cv.draw_text(
                &msg.reactions,
                rx_rect,
                TextStyle::Small,
                p.text,
                HAlign::Center,
                VAlign::Center,
                false,
                false,
            );
        }

        let clamped_bubble = clamp_rect_y(bubble_rect, top, bottom);
        if clamped_bubble.bottom > clamped_bubble.top {
            layout.bubbles.push(BubbleHit {
                rect: clamped_bubble,
                msg_index: idx,
            });
        }
    }

    // Floating Jump-to-Bottom button (↓) when scrolled up past 120 logical px
    if scroll_from_bottom > s(120) {
        let label = if st.unread_below > 0 {
            format!("↓ {}", st.unread_below)
        } else {
            "↓".to_owned()
        };
        let btn_h = s(32);
        let btn_w = if st.unread_below > 0 { s(54) } else { s(34) };
        let jump_rect = RECT {
            left: pane_x + pane_w - btn_w - s(16),
            top: bottom - btn_h - s(12),
            right: pane_x + pane_w - s(16),
            bottom: bottom - s(12),
        };
        cv.rounded_card(jump_rect, p.sidebar_bg, p.accent, (btn_h / 2) as f32);
        cv.draw_text(
            &label,
            jump_rect,
            TextStyle::Semibold,
            p.accent,
            HAlign::Center,
            VAlign::Center,
            false,
            false,
        );
        layout.hits.push(HitRegion {
            rect: jump_rect,
            action: UiAction::ClickJumpToBottom,
        });
    }
}

fn measure_bubble(
    cv: &FrameCanvas<'_>,
    msg: &ChatMessage,
    show_sender: bool,
    max_bubble_w: i32,
    inner_pad: i32,
    dpi: u32,
) -> MeasuredBubble {
    let s = |v: i32| scale(v, dpi);
    let max_text_w = (max_bubble_w - inner_pad * 2).max(s(80));
    let (sender_w, sender_h) = if show_sender {
        let (w, _) = cv.measure_text(&msg.sender_name, TextStyle::Semibold, max_text_w, false);
        (w, s(20))
    } else {
        (0, 0)
    };
    if msg.deleted {
        let (w, h) = cv.measure_text("🚫 Pesan ini telah dihapus", TextStyle::Italic, max_text_w, true);
        let body_h = h.max(s(19));
        let bubble_w = (w.max(sender_w) + inner_pad * 2 + s(4))
            .max(s(164))
            .min(max_bubble_w);
        let ts_h = s(21);
        let total_h = s(10) + sender_h + body_h + ts_h;
        return MeasuredBubble {
            total_h,
            bubble_w,
            sender_h,
            fwd_h: 0,
            quote_h: 0,
            media_h: 0,
            is_photo_preview: false,
            is_sticker_preview: false,
            is_voice_player: false,
            is_poll_card: false,
            is_location_card: false,
            is_contact_card: false,
            body_h,
            react_h: 0,
            rich: RichText::default(),
        };
    }

    let fwd_h = if msg.forwarded { s(17) } else { 0 };
    let quote_h = if msg.quote.is_some() { s(40) } else { 0 };
    let is_sticker_preview = previewable_sticker_path(msg).is_some();
    let is_photo_preview = previewable_image_path(msg).is_some();
    let is_voice_player = !msg.view_once && msg.kind == MessageKind::Audio;
    let is_poll_card = !msg.view_once && msg.kind == MessageKind::Poll && msg.poll.is_some();
    let is_location_card =
        !msg.view_once && msg.kind == MessageKind::Location && msg.location.is_some();
    let is_contact_card =
        !msg.view_once && msg.kind == MessageKind::Contact && msg.contact.is_some();
    let media_h = if msg.view_once {
        s(48)
    } else if is_voice_player {
        s(52)
    } else if is_poll_card {
        let opt_cnt = msg.poll.as_ref().map(|p| p.options.len().min(12)).unwrap_or(0) as i32;
        s(42) + opt_cnt * s(32) + s(4)
    } else if is_location_card || is_contact_card {
        s(64)
    } else if is_sticker_preview {
        s(138)
    } else if is_photo_preview {
        s(176)
    } else if msg.media.is_some() || msg.kind != MessageKind::Text {
        s(46)
    } else {
        0
    };

    let rich = if msg.view_once || is_poll_card || is_location_card || is_contact_card {
        RichText::default()
    } else {
        parse_whatsapp_text(&msg.body)
    };
    let (body_w, body_h) = if rich.plain.is_empty() {
        (0, 0)
    } else {
        let (w, h) = cv.measure_rich_text(&rich, max_text_w);
        (w, h.max(s(19)))
    };

    let min_w = if is_poll_card {
        s(272)
    } else if is_voice_player {
        s(264)
    } else if is_location_card || is_contact_card {
        s(256)
    } else if is_sticker_preview {
        s(156)
    } else if is_photo_preview {
        s(248)
    } else if msg.view_once || media_h > 0 || quote_h > 0 {
        s(236)
    } else if msg.edited || msg.starred {
        s(136)
    } else {
        s(102)
    };
    let content_w = body_w.max(sender_w);
    let bubble_w = (content_w + inner_pad * 2 + s(4))
        .max(min_w)
        .min(max_bubble_w);
    let react_h = if msg.reactions.is_empty() { 0 } else { s(21) };
    let ts_h = s(21);
    let total_h = s(10) + sender_h + fwd_h + quote_h + media_h + body_h + ts_h + react_h;

    MeasuredBubble {
        total_h,
        bubble_w,
        sender_h,
        fwd_h,
        quote_h,
        media_h,
        is_photo_preview,
        is_sticker_preview,
        is_voice_player,
        is_poll_card,
        is_location_card,
        is_contact_card,
        body_h,
        react_h,
        rich,
    }
}

fn paint_gallery_panel(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
    rect: RECT,
) {
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    cv.fill_rect(rect, p.sidebar_bg);

    let top_h = s(36);
    cv.draw_text(
        "Galeri Chat",
        RECT {
            left: rect.left + s(12),
            top: rect.top,
            right: rect.right - s(36),
            bottom: rect.top + top_h,
        },
        TextStyle::Semibold,
        p.text,
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );
    let close_r = RECT {
        left: rect.right - s(32),
        top: rect.top + s(6),
        right: rect.right - s(8),
        bottom: rect.top + top_h - s(6),
    };
    draw_button(
        cv,
        close_r,
        "×",
        p.input_bg,
        p.text_muted,
        TextStyle::Semibold,
        s(5) as f32,
    );
    layout.hits.push(HitRegion {
        rect: close_r,
        action: UiAction::ClickCloseGallery,
    });

    // 3 compact tabs: Media / Dokumen / Tautan
    let tab_y = rect.top + top_h;
    let tab_h = s(30);
    let tabs = [
        ("Media", GalleryTab::Media),
        ("Dokumen", GalleryTab::Docs),
        ("Tautan", GalleryTab::Links),
    ];
    let pad = s(8);
    let gap = s(4);
    let avail = (rect.right - rect.left - pad * 2 - gap * 2).max(s(120));
    let tab_w = avail / 3;
    for (i, (label, tab)) in tabs.iter().enumerate() {
        let x = rect.left + pad + (i as i32) * (tab_w + gap);
        let r = RECT {
            left: x,
            top: tab_y + s(2),
            right: if i == 2 { rect.right - pad } else { x + tab_w },
            bottom: tab_y + tab_h - s(4),
        };
        let active = st.gallery_tab == *tab;
        draw_button(
            cv,
            r,
            label,
            if active { p.accent } else { p.input_bg },
            if active { p.accent_text } else { p.text_muted },
            TextStyle::Small,
            s(8) as f32,
        );
        layout.hits.push(HitRegion {
            rect: r,
            action: UiAction::SelectGalleryTab(*tab),
        });
    }

    let list_top = tab_y + tab_h + s(2);
    cv.hline(rect.left, rect.right, list_top, p.border);
    let list_rect = RECT {
        left: rect.left,
        top: list_top + 1,
        right: rect.right,
        bottom: rect.bottom,
    };

    let row_h = s(56);
    let total_h = (st.gallery_items.len() as i32) * row_h;
    let view_h = (list_rect.bottom - list_rect.top).max(1);
    layout.max_gallery_scroll = (total_h - view_h).max(0);
    let scroll = st.gallery_scroll.clamp(0, layout.max_gallery_scroll);

    cv.push_clip(list_rect);
    if st.gallery_items.is_empty() {
        let empty_msg = match st.gallery_tab {
            GalleryTab::Media => "Belum ada foto atau video di chat ini.",
            GalleryTab::Docs => "Belum ada dokumen di chat ini.",
            GalleryTab::Links => "Belum ada tautan di chat ini.",
        };
        cv.draw_text(
            empty_msg,
            RECT {
                left: list_rect.left + s(12),
                top: list_rect.top + s(16),
                right: list_rect.right - s(12),
                bottom: list_rect.top + s(60),
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Left,
            VAlign::Top,
            true,
            false,
        );
        cv.pop_clip();
        return;
    }

    for (idx, item) in st.gallery_items.iter().enumerate() {
        let y = list_rect.top + (idx as i32) * row_h - scroll;
        let row_r = RECT {
            left: list_rect.left,
            top: y,
            right: list_rect.right,
            bottom: y + row_h,
        };
        if row_r.bottom <= list_rect.top || row_r.top >= list_rect.bottom {
            continue;
        }

        let icon_r = RECT {
            left: row_r.left + s(8),
            top: y + s(7),
            right: row_r.left + s(50),
            bottom: y + row_h - s(7),
        };
        cv.rounded_card(icon_r, p.input_bg, p.border, s(6) as f32);
        let mut drew_thumb = false;
        if st.gallery_tab == GalleryTab::Media {
            let pth = item
                .local_path
                .as_deref()
                .filter(|p| p.is_file())
                .or_else(|| item.thumb_path.as_deref().filter(|p| p.is_file()));
            if let Some(img_p) = pth {
                let inner = RECT {
                    left: icon_r.left + 1,
                    top: icon_r.top + 1,
                    right: icon_r.right - 1,
                    bottom: icon_r.bottom - 1,
                };
                drew_thumb = cv.draw_thumbnail(img_p, inner, s(64) as u32, s(64) as u32);
            }
        }
        if !drew_thumb {
            let glyph = match st.gallery_tab {
                GalleryTab::Media => {
                    if item.kind == MessageKind::Video {
                        "🎬"
                    } else {
                        "🖼"
                    }
                }
                GalleryTab::Docs => "📄",
                GalleryTab::Links => "🔗",
            };
            cv.draw_text(
                glyph,
                icon_r,
                TextStyle::Regular,
                p.accent,
                HAlign::Center,
                VAlign::Center,
                false,
                false,
            );
        }

        let jump_w = s(24);
        let jump_r = RECT {
            left: row_r.right - jump_w - s(8),
            top: y + (row_h - s(24)) / 2,
            right: row_r.right - s(8),
            bottom: y + (row_h + s(24)) / 2,
        };
        draw_button(
            cv,
            jump_r,
            "↗",
            p.input_bg,
            p.text_muted,
            TextStyle::Small,
            s(5) as f32,
        );

        let text_left = icon_r.right + s(8);
        let text_right = jump_r.left - s(6);
        cv.draw_text(
            &item.title,
            RECT {
                left: text_left,
                top: y + s(8),
                right: text_right,
                bottom: y + s(27),
            },
            TextStyle::Semibold,
            if st.gallery_tab == GalleryTab::Links {
                p.link
            } else {
                p.text
            },
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        let meta = format!("{} · {}", item.subtitle, format_short_time(item.ts));
        cv.draw_text(
            &meta,
            RECT {
                left: text_left,
                top: y + s(28),
                right: text_right,
                bottom: y + row_h - s(7),
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.hline(row_r.left + s(8), row_r.right - s(8), row_r.bottom - 1, p.border);

        let open_hit = clamp_rect_y(
            RECT {
                left: row_r.left,
                top: row_r.top,
                right: jump_r.left - s(2),
                bottom: row_r.bottom,
            },
            list_rect.top,
            list_rect.bottom,
        );
        if open_hit.bottom > open_hit.top {
            layout.hits.push(HitRegion {
                rect: open_hit,
                action: UiAction::ActivateGalleryItem(idx),
            });
        }
        let jump_hit = clamp_rect_y(jump_r, list_rect.top, list_rect.bottom);
        if jump_hit.bottom > jump_hit.top {
            layout.hits.push(HitRegion {
                rect: jump_hit,
                action: UiAction::JumpToGalleryMsg(idx),
            });
        }
    }
    cv.pop_clip();
}

fn paint_mention_popup(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
    pane_x: i32,
    chat_pane_w: i32,
    anchor_bottom: i32,
) {
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    let count = st.mention_candidates.len().min(6);
    if count == 0 {
        return;
    }
    let row_h = s(32);
    let header_h = s(22);
    let pop_w = s(280).min((chat_pane_w - s(20)).max(s(160)));
    let pop_h = header_h + (count as i32) * row_h + s(6);
    let left = pane_x + s(12);
    let top = (anchor_bottom - pop_h - s(6)).max(s(54));
    let pop_rect = RECT {
        left,
        top,
        right: left + pop_w,
        bottom: top + pop_h,
    };
    cv.rounded_card(pop_rect, p.sidebar_bg, p.accent, s(8) as f32);
    cv.draw_text(
        "Tag anggota grup (↑↓ pilih · Enter/Tab sisipkan)",
        RECT {
            left: pop_rect.left + s(10),
            top: pop_rect.top + s(3),
            right: pop_rect.right - s(10),
            bottom: pop_rect.top + header_h,
        },
        TextStyle::Small,
        p.text_muted,
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );
    cv.hline(pop_rect.left + 1, pop_rect.right - 1, pop_rect.top + header_h, p.border);

    let y0 = pop_rect.top + header_h + s(2);
    for (idx, member) in st.mention_candidates.iter().take(count).enumerate() {
        let ry = y0 + (idx as i32) * row_h;
        let row_r = RECT {
            left: pop_rect.left + s(4),
            top: ry,
            right: pop_rect.right - s(4),
            bottom: ry + row_h,
        };
        if idx == st.mention_selected {
            cv.rounded_card(row_r, p.sidebar_active, p.sidebar_active, s(5) as f32);
        }
        let tag_txt = format!("+{}", member.user_tag);
        let tag_w = s(96);
        cv.draw_text(
            &format!("@{}", member.display_name),
            RECT {
                left: row_r.left + s(8),
                top: row_r.top,
                right: row_r.right - tag_w - s(6),
                bottom: row_r.bottom,
            },
            TextStyle::Semibold,
            if idx == st.mention_selected { p.accent } else { p.text },
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.draw_text(
            &tag_txt,
            RECT {
                left: row_r.right - tag_w,
                top: row_r.top,
                right: row_r.right - s(8),
                bottom: row_r.bottom,
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Right,
            VAlign::Center,
            false,
            true,
        );
        layout.hits.push(HitRegion {
            rect: row_r,
            action: UiAction::PickMention(idx),
        });
    }
}

fn draw_contact_avatar(
    cv: &mut FrameCanvas<'_>,
    avatar_path: Option<&Path>,
    name: &str,
    seed: &str,
    rect: RECT,
    ring_color: Option<COLORREF>,
) {
    if let Some(p) = avatar_path
        && p.is_file()
    {
        if let Some(rc) = ring_color {
            cv.draw_circle(
                RECT {
                    left: rect.left - 2,
                    top: rect.top - 2,
                    right: rect.right + 2,
                    bottom: rect.bottom + 2,
                },
                rc,
                rc,
            );
        }
        if cv.draw_avatar(p, rect) {
            return;
        }
    }
    const AVATAR_BG: [COLORREF; 7] = [
        rgb(0, 128, 105),
        rgb(43, 108, 176),
        rgb(124, 58, 237),
        rgb(192, 86, 33),
        rgb(184, 50, 128),
        rgb(14, 116, 144),
        rgb(71, 85, 105),
    ];
    let hash = seed
        .bytes()
        .fold(0u32, |acc, b| acc.wrapping_mul(31).wrapping_add(u32::from(b)));
    let fill = AVATAR_BG[(hash as usize) % AVATAR_BG.len()];
    let border = ring_color.unwrap_or(fill);
    cv.draw_circle(rect, fill, border);
    let initials = name_initials(name);
    cv.draw_text(
        &initials,
        rect,
        TextStyle::Semibold,
        rgb(255, 255, 255),
        HAlign::Center,
        VAlign::Center,
        false,
        false,
    );
}

fn paint_emoji_sticker_picker(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
    pane_x: i32,
    chat_pane_w: i32,
    anchor_bottom: i32,
) {
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    let pop_w = s(292).min((chat_pane_w - s(20)).max(s(200)));
    let pop_h = s(292).min((anchor_bottom - s(56)).max(s(180)));
    let left = pane_x + s(10);
    let top = (anchor_bottom - pop_h - s(6)).max(s(54));
    let pop_rect = RECT {
        left,
        top,
        right: left + pop_w,
        bottom: top + pop_h,
    };
    layout.picker_rect = pop_rect;
    cv.rounded_card(pop_rect, p.sidebar_bg, p.accent, s(8) as f32);

    let bar_h = s(34);
    let close_r = RECT {
        left: pop_rect.right - s(30),
        top: pop_rect.top + s(5),
        right: pop_rect.right - s(6),
        bottom: pop_rect.top + bar_h - s(5),
    };
    draw_button(
        cv,
        close_r,
        "×",
        p.input_bg,
        p.text_muted,
        TextStyle::Semibold,
        s(5) as f32,
    );
    layout.hits.push(HitRegion {
        rect: close_r,
        action: UiAction::ClickClosePicker,
    });

    if st.picker_for_reaction {
        cv.draw_text(
            "Pilih Emoji Reaksi Bebas",
            RECT {
                left: pop_rect.left + s(10),
                top: pop_rect.top,
                right: close_r.left - s(6),
                bottom: pop_rect.top + bar_h,
            },
            TextStyle::Semibold,
            p.accent,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
    } else {
        let tabs = [("☺ Emoji", PickerTab::Emoji), ("★ Stiker", PickerTab::Stickers)];
        let tab_w = ((close_r.left - pop_rect.left - s(18)) / 2).max(s(64));
        for (i, (lbl, tab)) in tabs.iter().enumerate() {
            let x = pop_rect.left + s(8) + (i as i32) * (tab_w + s(4));
            let r = RECT {
                left: x,
                top: pop_rect.top + s(5),
                right: x + tab_w,
                bottom: pop_rect.top + bar_h - s(5),
            };
            let active = st.picker_tab == *tab;
            draw_button(
                cv,
                r,
                lbl,
                if active { p.accent } else { p.input_bg },
                if active { p.accent_text } else { p.text_muted },
                TextStyle::Small,
                s(6) as f32,
            );
            layout.hits.push(HitRegion {
                rect: r,
                action: UiAction::SelectPickerTab(*tab),
            });
        }
    }
    cv.hline(pop_rect.left + 1, pop_rect.right - 1, pop_rect.top + bar_h, p.border);

    let body = RECT {
        left: pop_rect.left + s(8),
        top: pop_rect.top + bar_h + s(6),
        right: pop_rect.right - s(8),
        bottom: pop_rect.bottom - s(8),
    };
    cv.push_clip(body);
    if st.picker_for_reaction || st.picker_tab == PickerTab::Emoji {
        let cols = 8i32;
        let rows = 8i32;
        let cell_w = ((body.right - body.left) / cols).max(s(22));
        let cell_h = ((body.bottom - body.top) / rows).max(s(24));
        for (i, emoji) in PICKER_EMOJIS.iter().enumerate() {
            let c = (i as i32) % cols;
            let r = (i as i32) / cols;
            let cell = RECT {
                left: body.left + c * cell_w,
                top: body.top + r * cell_h,
                right: body.left + (c + 1) * cell_w,
                bottom: body.top + (r + 1) * cell_h,
            };
            cv.draw_text(
                emoji,
                cell,
                TextStyle::Bold,
                p.text,
                HAlign::Center,
                VAlign::Center,
                false,
                false,
            );
            layout.hits.push(HitRegion {
                rect: cell,
                action: UiAction::PickEmoji(i),
            });
        }
    } else if st.fav_stickers.is_empty() {
        cv.draw_text(
            "Belum ada stiker favorit.\n\nKlik kanan stiker di chat →\n\"Simpan ke Stiker Favorit\" untuk mengirim ulang kapan saja.",
            RECT {
                left: body.left + s(6),
                top: body.top + s(24),
                right: body.right - s(6),
                bottom: body.bottom - s(6),
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Center,
            VAlign::Top,
            true,
            false,
        );
    } else {
        let cols = 4i32;
        let gap = s(6);
        let tile = (((body.right - body.left) - gap * (cols - 1)) / cols).max(s(44));
        for (i, stkr) in st.fav_stickers.iter().take(12).enumerate() {
            let c = (i as i32) % cols;
            let r = (i as i32) / cols;
            let tr = RECT {
                left: body.left + c * (tile + gap),
                top: body.top + r * (tile + gap),
                right: body.left + c * (tile + gap) + tile,
                bottom: body.top + r * (tile + gap) + tile,
            };
            if tr.top >= body.bottom {
                break;
            }
            cv.rounded_card(tr, p.input_bg, p.border, s(6) as f32);
            let inner = RECT {
                left: tr.left + s(3),
                top: tr.top + s(3),
                right: tr.right - s(3),
                bottom: tr.bottom - s(3),
            };
            if !cv.draw_thumbnail(&stkr.path, inner, s(96) as u32, s(96) as u32) {
                cv.draw_text(
                    "★",
                    inner,
                    TextStyle::Bold,
                    p.accent,
                    HAlign::Center,
                    VAlign::Center,
                    false,
                    false,
                );
            }
            let hit = clamp_rect_y(tr, body.top, body.bottom);
            if hit.bottom > hit.top {
                layout.hits.push(HitRegion {
                    rect: hit,
                    action: UiAction::PickFavSticker(i),
                });
                layout.fav_sticker_hits.push(FavStickerHit { rect: hit, idx: i });
            }
        }
        cv.draw_text(
            "Klik untuk kirim · Klik kanan untuk hapus",
            RECT {
                left: body.left,
                top: body.bottom - s(16),
                right: body.right,
                bottom: body.bottom,
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Center,
            VAlign::Center,
            false,
            true,
        );
    }
    cv.pop_clip();
}

fn paint_storage_panel(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
    rect: RECT,
) {
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    cv.fill_rect(rect, p.sidebar_bg);

    let hdr_h = s(40);
    cv.fill_rect(
        RECT {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.top + hdr_h,
        },
        p.header_bg,
    );
    cv.hline(rect.left, rect.right, rect.top + hdr_h, p.border);
    cv.draw_text(
        "💾 Penyimpanan & Cache",
        RECT {
            left: rect.left + s(12),
            top: rect.top,
            right: rect.right - s(40),
            bottom: rect.top + hdr_h,
        },
        TextStyle::Semibold,
        p.text,
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );
    let close_r = RECT {
        left: rect.right - s(34),
        top: rect.top + s(7),
        right: rect.right - s(8),
        bottom: rect.top + hdr_h - s(7),
    };
    draw_button(
        cv,
        close_r,
        "×",
        p.input_bg,
        p.text_muted,
        TextStyle::Bold,
        s(5) as f32,
    );
    layout.hits.push(HitRegion {
        rect: close_r,
        action: UiAction::ClickCloseStorage,
    });

    let pad = s(12);
    let mut y = rect.top + hdr_h + s(12);
    let left = rect.left + pad;
    let right = rect.right - pad;

    let Some(stats) = st.storage_stats else {
        cv.draw_text(
            if st.storage_loading {
                "Menghitung ukuran penyimpanan lokal..."
            } else {
                "Memuat data penyimpanan..."
            },
            RECT {
                left,
                top: y + s(8),
                right,
                bottom: y + s(38),
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Left,
            VAlign::Top,
            true,
            false,
        );
        return;
    };

    // Total usage summary card + segmented bar
    let total_card = RECT {
        left,
        top: y,
        right,
        bottom: y + s(72),
    };
    cv.rounded_card(total_card, p.input_bg, p.border, s(8) as f32);
    cv.draw_text(
        "Total Ruang Lokal WhatsLite",
        RECT {
            left: left + s(10),
            top: y + s(8),
            right: right - s(10),
            bottom: y + s(24),
        },
        TextStyle::Small,
        p.text_muted,
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );
    cv.draw_text(
        &format_bytes(stats.total_bytes),
        RECT {
            left: left + s(10),
            top: y + s(24),
            right: right - s(10),
            bottom: y + s(48),
        },
        TextStyle::Title,
        p.accent,
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );
    let bar_r = RECT {
        left: left + s(10),
        top: y + s(54),
        right: right - s(10),
        bottom: y + s(62),
    };
    cv.rounded_card(bar_r, p.bg, p.border, s(4) as f32);
    let total = stats.total_bytes.max(1);
    let bar_w = (bar_r.right - bar_r.left).max(1) as f64;
    let cache_bytes = stats
        .media_bytes
        .saturating_add(stats.avatar_bytes)
        .saturating_add(stats.sticker_cache_bytes);
    let cache_w = ((cache_bytes as f64 / total as f64) * bar_w).round() as i32;
    if cache_w > 2 {
        cv.rounded_card(
            RECT {
                left: bar_r.left,
                top: bar_r.top,
                right: (bar_r.left + cache_w).min(bar_r.right),
                bottom: bar_r.bottom,
            },
            p.accent,
            p.accent,
            s(4) as f32,
        );
    }
    y = total_card.bottom + s(10);

    // Breakdown rows
    let rows: [(&str, String, String, Option<CacheClearScope>); 5] = [
        (
            "Media, Foto & Thumbnail",
            format_bytes(stats.media_bytes),
            format!("{} file unduhan/cache", stats.media_files),
            Some(CacheClearScope::Media),
        ),
        (
            "Avatar Profil Kontak",
            format_bytes(stats.avatar_bytes),
            format!("{} foto profil", stats.avatar_files),
            Some(CacheClearScope::Avatars),
        ),
        (
            "Cache Stiker Chat",
            format_bytes(stats.sticker_cache_bytes),
            format!("{} stiker tersimpan", stats.sticker_cache_files),
            None,
        ),
        (
            "Stiker Favorit ★ (Dilindungi)",
            format_bytes(stats.fav_sticker_bytes),
            format!("{} stiker favorit", stats.fav_sticker_files),
            None,
        ),
        (
            "Database Chat & Sesi (Dilindungi)",
            format_bytes(stats.db_bytes),
            "Arsip teks & sesi login".into(),
            None,
        ),
    ];

    for (title, size_txt, sub_txt, clear_scope) in rows {
        let row_h = if clear_scope.is_some() { s(54) } else { s(42) };
        let card = RECT {
            left,
            top: y,
            right,
            bottom: y + row_h,
        };
        if card.bottom > rect.bottom - s(108) {
            break;
        }
        cv.rounded_card(card, p.input_bg, p.border, s(6) as f32);
        cv.draw_text(
            title,
            RECT {
                left: card.left + s(10),
                top: card.top + s(5),
                right: card.right - s(72),
                bottom: card.top + s(22),
            },
            TextStyle::Semibold,
            p.text,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.draw_text(
            &size_txt,
            RECT {
                left: card.right - s(70),
                top: card.top + s(5),
                right: card.right - s(10),
                bottom: card.top + s(22),
            },
            TextStyle::Semibold,
            if clear_scope.is_some() { p.accent } else { p.text_muted },
            HAlign::Right,
            VAlign::Center,
            false,
            true,
        );
        cv.draw_text(
            &sub_txt,
            RECT {
                left: card.left + s(10),
                top: card.top + s(21),
                right: card.right - s(104),
                bottom: card.top + s(37),
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        if let Some(scope) = clear_scope {
            let btn_r = RECT {
                left: card.right - s(92),
                top: card.bottom - s(24),
                right: card.right - s(8),
                bottom: card.bottom - s(5),
            };
            draw_button(
                cv,
                btn_r,
                "Bersihkan",
                p.bg,
                p.danger,
                TextStyle::Small,
                s(5) as f32,
            );
            layout.hits.push(HitRegion {
                rect: btn_r,
                action: UiAction::ClickClearCache(scope),
            });
        }
        y = card.bottom + s(6);
    }

    // Primary clear-all + utility action buttons
    y += s(4);
    let clear_all_r = RECT {
        left,
        top: y,
        right,
        bottom: y + s(32),
    };
    if clear_all_r.bottom < rect.bottom - s(54) {
        draw_button(
            cv,
            clear_all_r,
            &format!("Bersihkan Semua Cache ({})", format_bytes(cache_bytes)),
            p.accent,
            p.accent_text,
            TextStyle::Semibold,
            s(6) as f32,
        );
        layout.hits.push(HitRegion {
            rect: clear_all_r,
            action: UiAction::ClickClearCache(CacheClearScope::AllCache),
        });
        y = clear_all_r.bottom + s(8);
    }

    let half_w = ((right - left) - s(8)) / 2;
    let refresh_r = RECT {
        left,
        top: y,
        right: left + half_w,
        bottom: y + s(28),
    };
    let folder_r = RECT {
        left: refresh_r.right + s(8),
        top: y,
        right,
        bottom: y + s(28),
    };
    if folder_r.bottom < rect.bottom - s(24) {
        draw_button(
            cv,
            refresh_r,
            "Segarkan",
            p.input_bg,
            p.text,
            TextStyle::Small,
            s(6) as f32,
        );
        draw_button(
            cv,
            folder_r,
            "Buka Folder",
            p.input_bg,
            p.text,
            TextStyle::Small,
            s(6) as f32,
        );
        layout.hits.push(HitRegion {
            rect: refresh_r,
            action: UiAction::ClickRefreshStorage,
        });
        layout.hits.push(HitRegion {
            rect: folder_r,
            action: UiAction::ClickOpenDataFolder,
        });
        y = folder_r.bottom + s(8);
    }

    if y + s(24) <= rect.bottom {
        cv.draw_text(
            "Riwayat teks, sesi login, & stiker favorit tidak dihapus.",
            RECT {
                left,
                top: y,
                right,
                bottom: rect.bottom - s(4),
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Left,
            VAlign::Top,
            true,
            false,
        );
    }
}

fn paint_info_panel(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
    rect: RECT,
) {
    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    cv.fill_rect(rect, p.sidebar_bg);

    let top_h = s(36);
    let active_jid = st
        .chat_info
        .map(|i| i.chat_jid.as_str())
        .or(st.active_chat)
        .unwrap_or("");
    let summary = st.chats.iter().find(|c| c.jid == active_jid);
    let is_group = summary.is_some_and(|c| c.is_group) || active_jid.ends_with("@g.us");
    let chat_name = summary.map(|c| c.name.as_str()).unwrap_or(active_jid);
    let avatar_path = summary.and_then(|c| c.avatar_path.as_deref());
    let ephemeral_secs = summary.map(|c| c.ephemeral_secs).unwrap_or(0);
    let pinned = summary.is_some_and(|c| c.pinned);
    let muted = summary.is_some_and(|c| c.muted);
    let archived = summary.is_some_and(|c| c.archived);

    cv.draw_text(
        if is_group { "Info Grup" } else { "Info Kontak" },
        RECT {
            left: rect.left + s(12),
            top: rect.top,
            right: rect.right - s(36),
            bottom: rect.top + top_h,
        },
        TextStyle::Semibold,
        p.text,
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );
    let close_r = RECT {
        left: rect.right - s(32),
        top: rect.top + s(6),
        right: rect.right - s(8),
        bottom: rect.top + top_h - s(6),
    };
    draw_button(
        cv,
        close_r,
        "×",
        p.input_bg,
        p.text_muted,
        TextStyle::Semibold,
        s(5) as f32,
    );
    layout.hits.push(HitRegion {
        rect: close_r,
        action: UiAction::ClickCloseChatInfo,
    });
    cv.hline(rect.left, rect.right, rect.top + top_h, p.border);

    let body = RECT {
        left: rect.left,
        top: rect.top + top_h + 1,
        right: rect.right,
        bottom: rect.bottom,
    };
    let view_h = (body.bottom - body.top).max(1);
    let pad = s(12);
    let inner_w = (body.right - body.left - pad * 2).max(s(120));

    let Some(info) = st.chat_info else {
        layout.max_info_scroll = 0;
        cv.draw_text(
            "Memuat info percakapan...",
            RECT {
                left: body.left + pad,
                top: body.top + s(20),
                right: body.right - pad,
                bottom: body.top + s(48),
            },
            TextStyle::Small,
            p.text_muted,
            HAlign::Left,
            VAlign::Top,
            false,
            true,
        );
        return;
    };

    // Estimate scrollable content height first
    let desc_h = if info.description.is_empty() {
        0
    } else {
        let (_, h) = cv.measure_text(&info.description, TextStyle::Small, inner_w - s(16), true);
        h + s(32)
    };
    let member_section_h = if is_group {
        s(36) + s(24) + (info.members.len() as i32) * s(36) + s(12)
    } else {
        0
    };
    let total_h = s(124) + desc_h + s(74) + s(118) + member_section_h + s(16);
    layout.max_info_scroll = (total_h - view_h).max(0);
    let scroll = st.info_scroll.clamp(0, layout.max_info_scroll);

    cv.push_clip(body);
    let mut y = body.top + s(14) - scroll;

    // Centered 64x64 circular avatar + name + JID/count
    let av_sz = s(64);
    let av_r = RECT {
        left: body.left + (body.right - body.left - av_sz) / 2,
        top: y,
        right: body.left + (body.right - body.left + av_sz) / 2,
        bottom: y + av_sz,
    };
    draw_contact_avatar(cv, avatar_path, chat_name, active_jid, av_r, Some(p.accent));
    y += av_sz + s(8);
    cv.draw_text(
        chat_name,
        RECT {
            left: body.left + pad,
            top: y,
            right: body.right - pad,
            bottom: y + s(22),
        },
        TextStyle::Bold,
        p.text,
        HAlign::Center,
        VAlign::Center,
        false,
        true,
    );
    y += s(22);
    let member_count = info
        .participant_count
        .unwrap_or(info.members.len() as u32);
    let sub = if is_group {
        format!("Grup · {member_count} anggota")
    } else {
        short_jid(active_jid)
    };
    cv.draw_text(
        &sub,
        RECT {
            left: body.left + pad,
            top: y,
            right: body.right - pad,
            bottom: y + s(18),
        },
        TextStyle::Small,
        p.text_muted,
        HAlign::Center,
        VAlign::Center,
        false,
        true,
    );
    y += s(24);

    // Optional group description card
    if !info.description.is_empty() {
        let (_, dh) = cv.measure_text(&info.description, TextStyle::Small, inner_w - s(16), true);
        let card = RECT {
            left: body.left + pad,
            top: y,
            right: body.right - pad,
            bottom: y + dh + s(26),
        };
        cv.rounded_card(card, p.quote_bg, p.border, s(6) as f32);
        cv.draw_text(
            "Deskripsi",
            RECT {
                left: card.left + s(8),
                top: card.top + s(4),
                right: card.right - s(8),
                bottom: card.top + s(20),
            },
            TextStyle::Small,
            p.accent,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.draw_text(
            &info.description,
            RECT {
                left: card.left + s(8),
                top: card.top + s(20),
                right: card.right - s(8),
                bottom: card.bottom - s(4),
            },
            TextStyle::Small,
            p.text,
            HAlign::Left,
            VAlign::Top,
            true,
            false,
        );
        y = card.bottom + s(10);
    }

    // Disappearing Message Timer selector
    cv.draw_text(
        &format!(
            "⏱ Pesan Sementara: {}",
            if ephemeral_secs == 0 {
                "Mati".to_owned()
            } else {
                format_ephemeral_duration(ephemeral_secs)
            }
        ),
        RECT {
            left: body.left + pad,
            top: y,
            right: body.right - pad,
            bottom: y + s(20),
        },
        TextStyle::Semibold,
        p.text,
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );
    y += s(24);
    let timers = [
        ("Mati", 0u32),
        ("24 jam", 86_400),
        ("7 hari", 604_800),
        ("90 hari", 7_776_000),
    ];
    let t_gap = s(4);
    let t_w = (inner_w - t_gap * 3) / 4;
    let t_h = s(26);
    for (i, (lbl, secs)) in timers.iter().enumerate() {
        let tx = body.left + pad + (i as i32) * (t_w + t_gap);
        let tr = RECT {
            left: tx,
            top: y,
            right: if i == 3 { body.right - pad } else { tx + t_w },
            bottom: y + t_h,
        };
        let active = ephemeral_secs == *secs;
        draw_button(
            cv,
            tr,
            lbl,
            if active { p.accent } else { p.input_bg },
            if active { p.accent_text } else { p.text },
            TextStyle::Small,
            s(6) as f32,
        );
        let hit = clamp_rect_y(tr, body.top, body.bottom);
        if hit.bottom > hit.top {
            layout.hits.push(HitRegion {
                rect: hit,
                action: UiAction::SetChatTimer(*secs),
            });
        }
    }
    y += t_h + s(14);

    // Quick chat actions (2x2 grid)
    let act_gap = s(6);
    let act_w = (inner_w - act_gap) / 2;
    let act_h = s(28);
    let actions = [
        (
            if pinned { "Lepas Pin" } else { "📌 Sematkan" },
            UiAction::ClickInfoPin,
            pinned,
        ),
        (
            if muted { "🔊 Bunyikan" } else { "🔇 Bisukan" },
            UiAction::ClickInfoMute,
            muted,
        ),
        (
            if archived { "Batal Arsip" } else { "Arsipkan" },
            UiAction::ClickInfoArchive,
            archived,
        ),
        ("🖼 Buka Galeri", UiAction::ClickInfoOpenGallery, false),
    ];
    for (i, (lbl, act, active)) in actions.iter().enumerate() {
        let col = (i as i32) % 2;
        let row = (i as i32) / 2;
        let ax = body.left + pad + col * (act_w + act_gap);
        let ay = y + row * (act_h + act_gap);
        let ar = RECT {
            left: ax,
            top: ay,
            right: if col == 1 { body.right - pad } else { ax + act_w },
            bottom: ay + act_h,
        };
        draw_button(
            cv,
            ar,
            lbl,
            if *active { p.accent } else { p.input_bg },
            if *active { p.accent_text } else { p.text },
            TextStyle::Small,
            s(6) as f32,
        );
        let hit = clamp_rect_y(ar, body.top, body.bottom);
        if hit.bottom > hit.top {
            layout.hits.push(HitRegion {
                rect: hit,
                action: *act,
            });
        }
    }
    y += act_h * 2 + act_gap + s(6);
    let unread_r = RECT {
        left: body.left + pad,
        top: y,
        right: body.right - pad,
        bottom: y + act_h,
    };
    draw_button(
        cv,
        unread_r,
        "📩 Tandai Belum Dibaca",
        p.input_bg,
        p.text,
        TextStyle::Small,
        s(6) as f32,
    );
    let unread_hit = clamp_rect_y(unread_r, body.top, body.bottom);
    if unread_hit.bottom > unread_hit.top {
        layout.hits.push(HitRegion {
            rect: unread_hit,
            action: UiAction::ClickInfoMarkUnread,
        });
    }
    y += act_h + s(14);

    // Group Invite Link & Member list
    if is_group {
        let inv_r = RECT {
            left: body.left + pad,
            top: y,
            right: body.right - pad,
            bottom: y + s(30),
        };
        cv.rounded_card(inv_r, p.quote_bg, p.accent, s(6) as f32);
        cv.draw_text(
            "🔗 Salin Link Undangan Grup",
            inv_r,
            TextStyle::Small,
            p.accent,
            HAlign::Center,
            VAlign::Center,
            false,
            true,
        );
        let hit = clamp_rect_y(inv_r, body.top, body.bottom);
        if hit.bottom > hit.top {
            layout.hits.push(HitRegion {
                rect: hit,
                action: UiAction::ClickCopyInviteLink,
            });
        }
        y = inv_r.bottom + s(12);

        cv.draw_text(
            &format!("Anggota Grup ({})", info.members.len()),
            RECT {
                left: body.left + pad,
                top: y,
                right: body.right - pad,
                bottom: y + s(20),
            },
            TextStyle::Semibold,
            p.text,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        y += s(24);
        for m in &info.members {
            let row_h = s(36);
            if y + row_h > body.top && y < body.bottom {
                let mav = RECT {
                    left: body.left + pad,
                    top: y + s(5),
                    right: body.left + pad + s(26),
                    bottom: y + s(31),
                };
                draw_contact_avatar(cv, None, &m.display_name, &m.jid, mav, None);
                let admin_w = if m.is_admin { s(44) } else { 0 };
                if m.is_admin {
                    let ar = RECT {
                        left: body.right - pad - admin_w,
                        top: y + s(9),
                        right: body.right - pad,
                        bottom: y + s(27),
                    };
                    cv.rounded_card(ar, p.quote_bg, p.accent, s(8) as f32);
                    cv.draw_text(
                        "Admin",
                        ar,
                        TextStyle::Small,
                        p.accent,
                        HAlign::Center,
                        VAlign::Center,
                        false,
                        false,
                    );
                }
                let tr = body.right - pad - admin_w - if m.is_admin { s(6) } else { 0 };
                cv.draw_text(
                    &m.display_name,
                    RECT {
                        left: mav.right + s(8),
                        top: y + s(2),
                        right: tr,
                        bottom: y + s(19),
                    },
                    TextStyle::Semibold,
                    p.text,
                    HAlign::Left,
                    VAlign::Center,
                    false,
                    true,
                );
                cv.draw_text(
                    &format!("+{}", m.user_tag),
                    RECT {
                        left: mav.right + s(8),
                        top: y + s(18),
                        right: tr,
                        bottom: y + row_h - s(2),
                    },
                    TextStyle::Small,
                    p.text_muted,
                    HAlign::Left,
                    VAlign::Center,
                    false,
                    true,
                );
            }
            y += row_h;
        }
    }
    cv.pop_clip();
}

fn paint_forward_modal(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
) {
    // Capture all input while modal is open so background elements cannot be clicked.
    layout.hits.clear();
    layout.links.clear();
    layout.bubbles.clear();
    layout.chat_rows.clear();
    layout.fav_sticker_hits.clear();

    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    let full = RECT {
        left: 0,
        top: 0,
        right: st.width,
        bottom: st.height,
    };
    cv.fill_rect_alpha(full, rgb(8, 12, 16), 0.62);

    let mw = s(360).min((st.width - s(40)).max(s(240)));
    let mh = s(420).min((st.height - s(48)).max(s(240)));
    let mx = (st.width - mw) / 2;
    let my = (st.height - mh) / 2;
    let card = RECT {
        left: mx,
        top: my,
        right: mx + mw,
        bottom: my + mh,
    };
    layout.forward_rect = card;
    // Backdrop outside the modal card closes it cleanly without catching clicks on card padding.
    for strip in [
        RECT { left: 0, top: 0, right: st.width, bottom: card.top },
        RECT { left: 0, top: card.bottom, right: st.width, bottom: st.height },
        RECT { left: 0, top: card.top, right: card.left, bottom: card.bottom },
        RECT { left: card.right, top: card.top, right: st.width, bottom: card.bottom },
    ] {
        if strip.right > strip.left && strip.bottom > strip.top {
            layout.hits.push(HitRegion {
                rect: strip,
                action: UiAction::ClickCloseForwardModal,
            });
        }
    }
    cv.rounded_card(card, p.sidebar_bg, p.accent, s(10) as f32);

    let top_h = s(40);
    cv.draw_text(
        "↪ Teruskan Pesan ke...",
        RECT {
            left: card.left + s(14),
            top: card.top,
            right: card.right - s(40),
            bottom: card.top + top_h,
        },
        TextStyle::Bold,
        p.text,
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );
    let close_r = RECT {
        left: card.right - s(34),
        top: card.top + s(7),
        right: card.right - s(8),
        bottom: card.top + top_h - s(7),
    };
    draw_button(
        cv,
        close_r,
        "×",
        p.input_bg,
        p.text_muted,
        TextStyle::Semibold,
        s(6) as f32,
    );
    layout.hits.push(HitRegion {
        rect: close_r,
        action: UiAction::ClickCloseForwardModal,
    });

    let prev_h = s(30);
    let prev_r = RECT {
        left: card.left + s(10),
        top: card.top + top_h,
        right: card.right - s(10),
        bottom: card.top + top_h + prev_h,
    };
    cv.rounded_card(prev_r, p.quote_bg, p.border, s(6) as f32);
    cv.draw_text(
        st.forward_preview,
        RECT {
            left: prev_r.left + s(8),
            top: prev_r.top,
            right: prev_r.right - s(8),
            bottom: prev_r.bottom,
        },
        TextStyle::Small,
        p.text_muted,
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );

    let list_r = RECT {
        left: card.left + s(6),
        top: prev_r.bottom + s(8),
        right: card.right - s(6),
        bottom: card.bottom - s(8),
    };
    let row_h = s(48);
    let total_h = (st.chats.len() as i32) * row_h;
    let view_h = (list_r.bottom - list_r.top).max(1);
    layout.max_forward_scroll = (total_h - view_h).max(0);
    let scroll = st.forward_scroll.clamp(0, layout.max_forward_scroll);

    cv.push_clip(list_r);
    for (idx, chat) in st.chats.iter().enumerate() {
        let y = list_r.top + (idx as i32) * row_h - scroll;
        if y + row_h <= list_r.top || y >= list_r.bottom {
            continue;
        }
        let rr = RECT {
            left: list_r.left + s(4),
            top: y + s(2),
            right: list_r.right - s(4),
            bottom: y + row_h - s(2),
        };
        let av_sz = s(32);
        let av = RECT {
            left: rr.left + s(6),
            top: rr.top + (rr.bottom - rr.top - av_sz) / 2,
            right: rr.left + s(6) + av_sz,
            bottom: rr.top + (rr.bottom - rr.top + av_sz) / 2,
        };
        draw_contact_avatar(
            cv,
            chat.avatar_path.as_deref(),
            &chat.name,
            &chat.jid,
            av,
            None,
        );
        let lbl = if chat.is_group {
            format!("[G] {}", chat.name)
        } else {
            chat.name.clone()
        };
        cv.draw_text(
            &lbl,
            RECT {
                left: av.right + s(10),
                top: rr.top,
                right: rr.right - s(56),
                bottom: rr.bottom,
            },
            TextStyle::Semibold,
            p.text,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.draw_text(
            "Kirim →",
            RECT {
                left: rr.right - s(54),
                top: rr.top,
                right: rr.right - s(8),
                bottom: rr.bottom,
            },
            TextStyle::Small,
            p.accent,
            HAlign::Right,
            VAlign::Center,
            false,
            false,
        );
        cv.hline(av.right + s(10), rr.right - s(6), y + row_h - 1, p.border);
        let hit = clamp_rect_y(rr, list_r.top, list_r.bottom);
        if hit.bottom > hit.top {
            layout.hits.push(HitRegion {
                rect: hit,
                action: UiAction::ClickForwardTarget(idx),
            });
        }
    }
    cv.pop_clip();
}

fn paint_lightbox_overlay(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
    path: &Path,
) {
    // Capture all hits while Lightbox is open so background UI stays untouched.
    layout.hits.clear();
    layout.links.clear();
    layout.bubbles.clear();
    layout.chat_rows.clear();
    layout.fav_sticker_hits.clear();

    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    let full = RECT {
        left: 0,
        top: 0,
        right: st.width,
        bottom: st.height,
    };
    cv.fill_rect_alpha(full, rgb(8, 10, 14), 0.92);

    let bar_h = s(48);
    let bar_r = RECT {
        left: 0,
        top: 0,
        right: st.width,
        bottom: bar_h,
    };
    cv.fill_rect_alpha(bar_r, rgb(16, 22, 28), 0.95);
    cv.hline(0, st.width, bar_h, rgb(42, 54, 64));

    let viewport = RECT {
        left: s(16),
        top: bar_h + s(12),
        right: st.width - s(16),
        bottom: st.height - s(34),
    };
    layout.lightbox_viewport = viewport;
    let dims = cv.draw_lightbox_image(
        path,
        viewport,
        st.lightbox_zoom,
        st.lightbox_pan.0,
        st.lightbox_pan.1,
    );
    if dims.is_none() {
        cv.draw_text(
            "Gagal memuat pratinjau gambar.",
            viewport,
            TextStyle::Regular,
            rgb(235, 240, 245),
            HAlign::Center,
            VAlign::Center,
            false,
            false,
        );
    }

    // Toolbar buttons (right-to-left)
    let btn_h = s(28);
    let btn_y = (bar_h - btn_h) / 2;
    let btn_bg = rgb(34, 44, 54);
    let btn_fg = rgb(238, 242, 246);
    let mut rx = st.width - s(12);

    let buttons: [(&str, i32, COLORREF, COLORREF, UiAction); 7] = [
        ("×", s(30), rgb(180, 56, 56), rgb(255, 255, 255), UiAction::ClickCloseLightbox),
        ("Photos", s(58), btn_bg, btn_fg, UiAction::ClickLightboxOpenExternal),
        ("Simpan...", s(72), btn_bg, btn_fg, UiAction::ClickLightboxSave),
        ("Salin Gambar", s(94), p.accent, p.accent_text, UiAction::ClickLightboxCopy),
        ("+", s(28), btn_bg, btn_fg, UiAction::ClickLightboxZoomIn),
        ("100%", s(48), btn_bg, btn_fg, UiAction::ClickLightboxZoomReset),
        ("-", s(28), btn_bg, btn_fg, UiAction::ClickLightboxZoomOut),
    ];
    let zoom_label = format!("{}%", st.lightbox_zoom);
    for (lbl, w, bg, fg, act) in buttons {
        let r = RECT {
            left: rx - w,
            top: btn_y,
            right: rx,
            bottom: btn_y + btn_h,
        };
        let actual_lbl = if act == UiAction::ClickLightboxZoomReset {
            zoom_label.as_str()
        } else {
            lbl
        };
        draw_button(cv, r, actual_lbl, bg, fg, TextStyle::Small, s(6) as f32);
        layout.hits.push(HitRegion { rect: r, action: act });
        rx = r.left - s(6);
    }

    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("Foto");
    let title = match dims {
        Some((w, h)) => format!("🖼 {fname} · {w}×{h}"),
        None => format!("🖼 {fname}"),
    };
    cv.draw_text(
        &title,
        RECT {
            left: s(14),
            top: 0,
            right: rx - s(8),
            bottom: bar_h,
        },
        TextStyle::Semibold,
        rgb(238, 242, 246),
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );

    cv.draw_text(
        "Scroll untuk zoom · Seret untuk geser · Ctrl+C salin gambar · Esc tutup",
        RECT {
            left: s(16),
            top: st.height - s(28),
            right: st.width - s(16),
            bottom: st.height - s(6),
        },
        TextStyle::Small,
        rgb(168, 180, 192),
        HAlign::Center,
        VAlign::Center,
        false,
        true,
    );
}

fn paint_censor_overlay(
    cv: &mut FrameCanvas<'_>,
    st: &PaintState<'_>,
    layout: &mut FrameLayout,
    path: &Path,
) {
    layout.hits.clear();
    layout.links.clear();
    layout.bubbles.clear();
    layout.chat_rows.clear();
    layout.fav_sticker_hits.clear();

    let s = |v: i32| scale(v, st.dpi);
    let p = st.palette;
    let full = RECT {
        left: 0,
        top: 0,
        right: st.width,
        bottom: st.height,
    };
    cv.fill_rect_alpha(full, rgb(8, 10, 14), 0.94);

    let bar_h = s(48);
    cv.fill_rect_alpha(
        RECT {
            left: 0,
            top: 0,
            right: st.width,
            bottom: bar_h,
        },
        rgb(16, 22, 28),
        0.96,
    );
    cv.hline(0, st.width, bar_h, rgb(42, 54, 64));

    let viewport = RECT {
        left: s(20),
        top: bar_h + s(14),
        right: st.width - s(20),
        bottom: st.height - s(36),
    };
    if let Some((img_rect, _w, _h)) = cv.draw_fitted_photo(path, viewport) {
        layout.censor_img_rect = img_rect;
        // Crisp 1px frame around the editable photo bounds
        let frame = RECT {
            left: img_rect.left - 1,
            top: img_rect.top - 1,
            right: img_rect.right + 1,
            bottom: img_rect.bottom + 1,
        };
        cv.hline(frame.left, frame.right, frame.top, rgb(60, 76, 90));
        cv.hline(frame.left, frame.right, frame.bottom, rgb(60, 76, 90));
        cv.vline(frame.left, frame.top, frame.bottom, rgb(60, 76, 90));
        cv.vline(frame.right, frame.top, frame.bottom, rgb(60, 76, 90));

        let iw = (img_rect.right - img_rect.left).max(1) as f32;
        let ih = (img_rect.bottom - img_rect.top).max(1) as f32;
        cv.push_clip(img_rect);
        for r in st
            .censor_rects
            .iter()
            .copied()
            .chain(st.censor_draft.into_iter())
        {
            let x0 = img_rect.left + (r.x0.min(r.x1).clamp(0.0, 1.0) * iw).round() as i32;
            let y0 = img_rect.top + (r.y0.min(r.y1).clamp(0.0, 1.0) * ih).round() as i32;
            let x1 = img_rect.left + (r.x0.max(r.x1).clamp(0.0, 1.0) * iw).round() as i32;
            let y1 = img_rect.top + (r.y0.max(r.y1).clamp(0.0, 1.0) * ih).round() as i32;
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let box_r = RECT {
                left: x0,
                top: y0,
                right: x1,
                bottom: y1,
            };
            match r.kind {
                CensorKind::BlackBox => {
                    cv.fill_rect(box_r, rgb(10, 12, 16));
                    cv.hline(x0, x1, y0, p.accent);
                    cv.hline(x0, x1, y1 - 1, p.accent);
                    cv.vline(x0, y0, y1, p.accent);
                    cv.vline(x1 - 1, y0, y1, p.accent);
                }
                CensorKind::Pixelate => {
                    let cell = s(10).max(6);
                    let mut py = y0;
                    let mut row = 0;
                    while py < y1 {
                        let mut px = x0;
                        let mut col = 0;
                        while px < x1 {
                            let c = if (row + col) % 2 == 0 {
                                rgb(52, 62, 74)
                            } else {
                                rgb(84, 98, 114)
                            };
                            cv.fill_rect(
                                RECT {
                                    left: px,
                                    top: py,
                                    right: (px + cell).min(x1),
                                    bottom: (py + cell).min(y1),
                                },
                                c,
                            );
                            px += cell;
                            col += 1;
                        }
                        py += cell;
                        row += 1;
                    }
                    cv.hline(x0, x1, y0, p.accent);
                    cv.hline(x0, x1, y1 - 1, p.accent);
                    cv.vline(x0, y0, y1, p.accent);
                    cv.vline(x1 - 1, y0, y1, p.accent);
                }
            }
        }
        cv.pop_clip();
    } else {
        cv.draw_text(
            "Gagal memuat gambar untuk disensor.",
            viewport,
            TextStyle::Regular,
            rgb(235, 240, 245),
            HAlign::Center,
            VAlign::Center,
            false,
            false,
        );
    }

    // Top toolbar buttons (right-to-left)
    let btn_h = s(28);
    let btn_y = (bar_h - btn_h) / 2;
    let btn_bg = rgb(34, 44, 54);
    let btn_fg = rgb(238, 242, 246);
    let mut rx = st.width - s(12);

    let black_active = st.censor_kind == CensorKind::BlackBox;
    let pix_active = st.censor_kind == CensorKind::Pixelate;
    let buttons: [(&str, i32, COLORREF, COLORREF, UiAction); 6] = [
        ("×", s(30), rgb(180, 56, 56), rgb(255, 255, 255), UiAction::ClickCensorCancel),
        ("✓ Terapkan", s(86), p.accent, p.accent_text, UiAction::ClickCensorApply),
        ("Reset", s(54), btn_bg, btn_fg, UiAction::ClickCensorClear),
        ("↶ Undo", s(60), btn_bg, btn_fg, UiAction::ClickCensorUndo),
        (
            "▦ Pikselasi",
            s(82),
            if pix_active { p.accent } else { btn_bg },
            if pix_active { p.accent_text } else { btn_fg },
            UiAction::SetCensorKind(CensorKind::Pixelate),
        ),
        (
            "■ Kotak Hitam",
            s(98),
            if black_active { p.accent } else { btn_bg },
            if black_active { p.accent_text } else { btn_fg },
            UiAction::SetCensorKind(CensorKind::BlackBox),
        ),
    ];
    for (lbl, w, bg, fg, act) in buttons {
        let r = RECT {
            left: rx - w,
            top: btn_y,
            right: rx,
            bottom: btn_y + btn_h,
        };
        draw_button(cv, r, lbl, bg, fg, TextStyle::Small, s(6) as f32);
        layout.hits.push(HitRegion { rect: r, action: act });
        rx = r.left - s(6);
    }

    let title = format!("✏ Sensor Foto · {} area tertutup", st.censor_rects.len());
    cv.draw_text(
        &title,
        RECT {
            left: s(14),
            top: 0,
            right: rx - s(8),
            bottom: bar_h,
        },
        TextStyle::Semibold,
        rgb(238, 242, 246),
        HAlign::Left,
        VAlign::Center,
        false,
        true,
    );

    cv.draw_text(
        "Seret kotak di atas nomor rekening, nama, atau area sensitif · Ctrl+Z undo · Enter terapkan · Esc batal",
        RECT {
            left: s(16),
            top: st.height - s(28),
            right: st.width - s(16),
            bottom: st.height - s(6),
        },
        TextStyle::Small,
        rgb(168, 180, 192),
        HAlign::Center,
        VAlign::Center,
        false,
        true,
    );
}

fn clamp_rect_y(r: RECT, top: i32, bottom: i32) -> RECT {
    RECT {
        left: r.left,
        top: r.top.max(top),
        right: r.right,
        bottom: r.bottom.min(bottom),
    }
}

fn draw_button(
    cv: &mut FrameCanvas<'_>,
    r: RECT,
    label: &str,
    bg: COLORREF,
    fg: COLORREF,
    style: TextStyle,
    radius: f32,
) {
    cv.rounded_card(r, bg, bg, radius);
    cv.draw_text(
        label,
        r,
        style,
        fg,
        HAlign::Center,
        VAlign::Center,
        false,
        false,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpi_scaling_and_child_layout_stay_within_bounds() {
        assert_eq!(scale(100, 96), 100);
        assert_eq!(scale(100, 144), 150);

        let main = compute_child_rects(980, 660, 96, false, true, false, false, false, false, false);
        let search = main.search_edit.unwrap();
        let composer = main.composer_edit.unwrap();
        assert!(main.phone_edit.is_none());
        assert!(search.right > search.left && search.bottom > search.top);
        assert!(composer.left > search.right);
        assert!(composer.right < 980 && composer.bottom < 660);

        let with_gal = compute_child_rects(980, 660, 96, false, true, false, false, false, true, false);
        assert!(with_gal.composer_edit.unwrap().right < composer.right);

        let focus = compute_child_rects(980, 660, 96, false, true, true, true, false, false, false);
        assert!(focus.search_edit.is_none());
        assert!(focus.inchat_edit.is_some());

        let modal = compute_child_rects(980, 660, 96, false, true, false, false, false, false, true);
        assert!(modal.search_edit.is_none());
        assert!(modal.composer_edit.is_none());

        let pair = compute_child_rects(980, 660, 96, true, false, false, false, false, false, false);
        assert!(pair.search_edit.is_none());
        assert!(pair.composer_edit.is_none());
        let phone = pair.phone_edit.unwrap();
        assert!(phone.right > phone.left && phone.bottom > phone.top);
    }
}
