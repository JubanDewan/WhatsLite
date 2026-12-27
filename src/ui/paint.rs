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
    ChatMessage, ChatSummary, EditTarget, LinkState, MessageKind, MessageStatus, PendingFile,
    Quote, format_bytes, format_short_time, short_jid,
};
use crate::richtext::{RichText, parse_whatsapp_text};
use crate::ui::d2d::{D2dRenderer, FrameCanvas, HAlign, TextStyle, VAlign};
use crate::ui::theme::{Palette, rgb};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    SelectChat(usize),
    SelectSearchHit(usize),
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

#[derive(Default)]
pub struct FrameLayout {
    pub hits: Vec<HitRegion>,
    pub links: Vec<LinkHit>,
    pub bubbles: Vec<BubbleHit>,
    pub sidebar_rect: RECT,
    pub chat_list_rect: RECT,
    pub msg_view_rect: RECT,
    pub max_chat_scroll: i32,
    pub max_msg_scroll: i32,
}

pub struct PaintState<'a> {
    pub width: i32,
    pub height: i32,
    pub dpi: u32,
    pub palette: &'a Palette,
    pub link: &'a LinkState,
    pub show_pairing: bool,
    pub chats: &'a [ChatSummary],
    pub active_chat: Option<&'a str>,
    pub messages: &'a [ChatMessage],
    pub has_more_messages: bool,
    pub search_hits: Option<&'a [ChatMessage]>,
    pub reply_to: Option<&'a Quote>,
    pub edit_target: Option<&'a EditTarget>,
    pub pending_files: &'a [PendingFile],
    pub typing_map: &'a HashMap<String, String>,
    pub notice: Option<&'a (String, bool)>,
    pub chat_scroll: i32,
    pub msg_scroll: i32,
    pub hover_chat: Option<usize>,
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
}

pub fn compute_child_rects(
    width: i32,
    height: i32,
    dpi: u32,
    show_pairing: bool,
    has_active_chat: bool,
) -> ChildRects {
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
        };
    }

    let sidebar_w = s(276).min((width * 2) / 5).max(s(190));
    let header_h = s(48);
    let search_edit = Some(RECT {
        left: s(12),
        top: header_h + s(11),
        right: sidebar_w - s(12),
        bottom: header_h + s(32),
    });

    let composer_h = s(56);
    let send_w = s(76);
    let composer_edit = if has_active_chat {
        Some(RECT {
            left: sidebar_w + s(14),
            top: height - composer_h + s(12),
            right: (width - send_w - s(24)).max(sidebar_w + s(80)),
            bottom: height - s(11),
        })
    } else {
        None
    };

    ChildRects {
        search_edit,
        composer_edit,
        phone_edit: None,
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
    if st.width <= 0 || st.height <= 0 {
        return;
    }

    renderer.render_frame(hdc, st.width, st.height, |cv| {
        cv.clear(st.palette.bg);
        if st.show_pairing {
            paint_pairing(cv, st, layout);
        } else {
            paint_main_view(cv, st, layout);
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
            cv.rounded_card(qr_area, p.bg, p.border, s(8) as f32);
            cv.draw_text(
                "Masukkan kode ini di WhatsApp HP Anda\n(Perangkat Tertaut → Tautkan dengan nomor telepon):",
                RECT {
                    left: qr_area.left + s(16),
                    top: qr_area.top + s(20),
                    right: qr_area.right - s(16),
                    bottom: qr_area.top + s(74),
                },
                TextStyle::Regular,
                p.text_muted,
                HAlign::Left,
                VAlign::Top,
                true,
                false,
            );
            let formatted = if code.len() == 8 {
                format!("{}-{}", &code[..4], &code[4..])
            } else {
                code.clone()
            };
            cv.draw_text(
                &formatted,
                RECT {
                    left: qr_area.left + s(16),
                    top: qr_area.top + s(92),
                    right: qr_area.right - s(16),
                    bottom: qr_area.top + s(156),
                },
                TextStyle::Code,
                p.accent,
                HAlign::Center,
                VAlign::Center,
                false,
                false,
            );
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
        "Atau tautkan dengan nomor HP (mis. 6281234567890):",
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
        "Minta Kode HP",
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
    let sidebar_w = s(276).min((st.width * 2) / 5).max(s(190));
    let header_h = s(48);
    let search_band_h = s(42);

    layout.sidebar_rect = RECT {
        left: 0,
        top: 0,
        right: sidebar_w,
        bottom: st.height,
    };
    cv.fill_rect(layout.sidebar_rect, p.sidebar_bg);

    // Sidebar header: status indicator + account label
    let (dot_color, status_label) = match st.link {
        LinkState::Connected { me_name, .. } => (p.accent, format!("WhatsLite · {me_name}")),
        LinkState::Connecting => (p.warning, "WhatsLite · Menghubungkan...".into()),
        LinkState::Disconnected(_) => (p.warning, "WhatsLite · Offline".into()),
        LinkState::QrCode(_) | LinkState::PairingCode(_) => {
            (p.warning, "WhatsLite · Belum Tertaut".into())
        }
        LinkState::LoggedOut => (p.danger, "WhatsLite · Terputus".into()),
    };
    let dot_r = RECT {
        left: s(14),
        top: (header_h - s(10)) / 2,
        right: s(24),
        bottom: (header_h + s(10)) / 2,
    };
    cv.rounded_card(dot_r, dot_color, dot_color, s(5) as f32);
    cv.draw_text(
        &status_label,
        RECT {
            left: s(32),
            top: 0,
            right: sidebar_w - s(10),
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

    // Search box outline
    let search_frame = RECT {
        left: s(8),
        top: header_h + s(6),
        right: sidebar_w - s(8),
        bottom: header_h + s(36),
    };
    cv.rounded_card(search_frame, p.input_bg, p.border, s(6) as f32);

    // Chat list / search hits strictly clipped to `chat_list_rect`
    let list_top = header_h + search_band_h;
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
    } else {
        paint_chat_list(cv, st, layout, list_top, sidebar_w);
    }
    cv.pop_clip();

    // Vertical divider
    cv.vline(sidebar_w, 0, st.height, p.border);

    // Right conversation pane
    let pane_x = sidebar_w + 1;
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

    // Header action buttons
    let btn_h = s(28);
    let btn_y = (header_h - btn_h) / 2;
    let mut rx = st.width - s(10);

    let (auth_label, auth_action, auth_color) = match st.link {
        LinkState::Connected { .. } => ("Putus", UiAction::ClickLogout, p.text_muted),
        _ => ("Tautkan QR", UiAction::ClickRelink, p.accent),
    };
    let auth_w = s(if auth_label.len() > 6 { 84 } else { 54 });
    let auth_rect = RECT {
        left: rx - auth_w,
        top: btn_y,
        right: rx,
        bottom: btn_y + btn_h,
    };
    draw_button(
        cv,
        auth_rect,
        auth_label,
        p.input_bg,
        auth_color,
        TextStyle::Small,
        s(6) as f32,
    );
    layout.hits.push(HitRegion {
        rect: auth_rect,
        action: auth_action,
    });
    rx = auth_rect.left - s(6);

    let tray_w = s(46);
    let tray_rect = RECT {
        left: rx - tray_w,
        top: btn_y,
        right: rx,
        bottom: btn_y + btn_h,
    };
    draw_button(
        cv,
        tray_rect,
        "Tray",
        p.input_bg,
        p.text_muted,
        TextStyle::Small,
        s(6) as f32,
    );
    layout.hits.push(HitRegion {
        rect: tray_rect,
        action: UiAction::ClickTray,
    });
    rx = tray_rect.left - s(6);

    if st.active_chat.is_some() {
        let attach_w = s(58);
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
        rx = attach_rect.left - s(8);
    }

    if let Some(active_jid) = st.active_chat {
        let active_summary = st.chats.iter().find(|c| c.jid == active_jid);
        let title = active_summary
            .map(|c| c.name.as_str())
            .unwrap_or(active_jid);
        let typing_label = st.typing_map.get(active_jid);
        let subtitle = if let Some(typing) = typing_label {
            typing.clone()
        } else if active_summary.is_some_and(|c| c.is_group) {
            "Grup · Klik kanan pesan untuk balas/edit/hapus".to_owned()
        } else {
            format!(
                "{} · Klik kanan pesan untuk balas/edit/hapus",
                short_jid(active_jid)
            )
        };
        cv.draw_text(
            title,
            RECT {
                left: pane_x + s(14),
                top: s(5),
                right: rx,
                bottom: s(26),
            },
            TextStyle::Bold,
            p.text,
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
        cv.draw_text(
            &subtitle,
            RECT {
                left: pane_x + s(14),
                top: s(26),
                right: rx,
                bottom: header_h - s(4),
            },
            if typing_label.is_some() {
                TextStyle::Semibold
            } else {
                TextStyle::Small
            },
            if typing_label.is_some() {
                p.accent
            } else {
                p.text_muted
            },
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );
    } else {
        cv.draw_text(
            "Pilih percakapan di sebelah kiri (Ctrl+K untuk cari)",
            RECT {
                left: pane_x + s(14),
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

    // Optional notice banner
    let mut msg_top = header_h + 1;
    if let Some((text, is_err)) = st.notice {
        let notice_h = s(28);
        let notice_rect = RECT {
            left: pane_x,
            top: msg_top,
            right: st.width,
            bottom: msg_top + notice_h,
        };
        cv.fill_rect(notice_rect, p.quote_bg);
        cv.hline(pane_x, st.width, notice_rect.bottom, p.border);
        cv.draw_text(
            text,
            RECT {
                left: pane_x + s(12),
                top: notice_rect.top,
                right: st.width - s(32),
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
                left: st.width - s(28),
                top: notice_rect.top,
                right: st.width - s(6),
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
        right: st.width,
        bottom: msg_bottom,
    };

    if st.active_chat.is_some() {
        // Strict clip: bubbles and text can NEVER bleed onto header, banners, or composer.
        cv.push_clip(layout.msg_view_rect);
        paint_messages(cv, st, layout, pane_x, pane_w, msg_top, msg_bottom);
        cv.pop_clip();

        let mut bar_y = msg_bottom;

        // Edit or Reply banner
        if let Some(ed) = st.edit_target {
            let edit_rect = RECT {
                left: pane_x,
                top: bar_y,
                right: st.width,
                bottom: bar_y + banner_h,
            };
            cv.fill_rect(edit_rect, p.quote_bg);
            cv.hline(pane_x, st.width, edit_rect.top, p.border);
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
                    right: st.width - s(76),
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
                left: st.width - s(74),
                top: edit_rect.top,
                right: st.width - s(10),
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
                right: st.width,
                bottom: bar_y + banner_h,
            };
            cv.fill_rect(reply_rect, p.quote_bg);
            cv.hline(pane_x, st.width, reply_rect.top, p.border);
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
                    right: st.width - s(76),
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
                left: st.width - s(74),
                top: reply_rect.top,
                right: st.width - s(10),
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
                right: st.width,
                bottom: bar_y + pending_h,
            };
            cv.fill_rect(stage_rect, p.quote_bg);
            cv.hline(pane_x, st.width, stage_rect.top, p.border);

            let mut left_x = pane_x + s(10);
            if let Some(first_img) = st.pending_files.iter().find(|f| f.is_image) {
                let thumb_r = RECT {
                    left: left_x,
                    top: stage_rect.top + s(7),
                    right: left_x + s(42),
                    bottom: stage_rect.bottom - s(7),
                };
                cv.rounded_card(thumb_r, p.input_bg, p.border, s(4) as f32);
                let inner_thumb = RECT {
                    left: thumb_r.left + 1,
                    top: thumb_r.top + 1,
                    right: thumb_r.right - 1,
                    bottom: thumb_r.bottom - 1,
                };
                let _ = cv.draw_thumbnail(&first_img.path, inner_thumb, s(64) as u32, s(64) as u32);
                left_x = thumb_r.right + s(10);
            }

            let cancel_w = s(78);
            let cancel_rect = RECT {
                left: st.width - cancel_w - s(10),
                top: stage_rect.top + s(6),
                right: st.width - s(10),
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

            let total_size: u64 = st.pending_files.iter().map(|f| f.size).sum();
            let header_txt = format!(
                "{} file siap dikirim ({}) — ketik caption lalu tekan Enter / Kirim",
                st.pending_files.len(),
                format_bytes(total_size)
            );
            cv.draw_text(
                &header_txt,
                RECT {
                    left: left_x,
                    top: stage_rect.top + s(5),
                    right: cancel_rect.left - s(6),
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
            let max_chip_right = st.width - s(12);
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
                right: st.width,
                bottom: st.height,
            },
            p.composer_bg,
        );
        cv.hline(pane_x, st.width, comp_top, p.border);

        let send_w = s(76);
        let input_frame = RECT {
            left: pane_x + s(10),
            top: comp_top + s(8),
            right: (st.width - send_w - s(20)).max(pane_x + s(80)),
            bottom: st.height - s(8),
        };
        cv.rounded_card(input_frame, p.input_bg, p.border, s(6) as f32);

        let send_rect = RECT {
            left: st.width - send_w - s(10),
            top: comp_top + s(10),
            right: st.width - s(10),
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
            "WhatsLite siap digunakan.\n\n• Ctrl+V — Paste screenshot atau file dari Explorer (dengan caption)\n• Drag & drop — Seret satu/banyak foto & dokumen ke bar pratinjau\n• Ctrl+K  — Cari chat & pesan lokal (offline-first)\n• Ctrl+O  — Pilih foto atau dokumen\n• Ctrl+M  — Sembunyikan ke System Tray\n• Klik kanan pesan — Balas, Edit, Hapus, Salin, Reaksi, atau Unduh lampiran",
            RECT {
                left: pane_x + s(32),
                top: msg_top + s(48),
                right: st.width - s(32),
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

        let time_str = format_short_time(chat.last_ts);
        let time_w = s(52);
        let title_prefix = if chat.is_group { "[G] " } else { "" };
        let title = format!("{title_prefix}{}", chat.name);
        cv.draw_text(
            &title,
            RECT {
                left: s(12),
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
        let preview_right = if badge_w > 0 {
            sidebar_w - badge_w - s(16)
        } else {
            sidebar_w - s(10)
        };
        let typing_row = st.typing_map.get(&chat.jid);
        let preview = if let Some(t) = typing_row {
            t.as_str()
        } else if chat.last_preview.is_empty() {
            "Belum ada pesan"
        } else {
            chat.last_preview.as_str()
        };
        cv.draw_text(
            preview,
            RECT {
                left: s(12),
                top: y + s(31),
                right: preview_right,
                bottom: y + row_h - s(6),
            },
            TextStyle::Small,
            if typing_row.is_some() {
                p.accent
            } else {
                p.text_muted
            },
            HAlign::Left,
            VAlign::Center,
            false,
            true,
        );

        if chat.unread > 0 {
            let badge_txt = if chat.unread > 99 {
                "99+".to_owned()
            } else {
                chat.unread.to_string()
            };
            let badge_h = s(18);
            let badge_rect = RECT {
                left: sidebar_w - badge_w - s(10),
                top: y + s(32),
                right: sidebar_w - s(10),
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
        }

        cv.hline(s(12), sidebar_w - s(8), y + row_h - 1, p.border);
        let hit = clamp_rect_y(row_rect, list_top, st.height);
        if hit.bottom > hit.top {
            layout.hits.push(HitRegion {
                rect: hit,
                action: UiAction::SelectChat(idx),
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

struct MeasuredBubble {
    total_h: i32,
    bubble_w: i32,
    sender_h: i32,
    quote_h: i32,
    media_h: i32,
    is_photo_preview: bool,
    body_h: i32,
    react_h: i32,
    rich: RichText,
}

fn previewable_image_path(msg: &ChatMessage) -> Option<(&Path, bool)> {
    if msg.deleted || msg.kind != MessageKind::Image {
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
    let older_btn_h = if st.has_more_messages { s(36) } else { 0 };
    let is_group = st.active_chat.is_some_and(|j| j.ends_with("@g.us"));

    let mut measured = Vec::with_capacity(st.messages.len());
    let mut content_h = s(12) + older_btn_h;

    for (idx, msg) in st.messages.iter().enumerate() {
        let same_prev_sender = idx > 0
            && !msg.from_me
            && !st.messages[idx - 1].from_me
            && st.messages[idx - 1].sender_jid == msg.sender_jid;
        let show_sender = is_group && !msg.from_me && !same_prev_sender;
        let m = measure_bubble(cv, msg, show_sender, max_bubble_w, inner_pad, st.dpi);
        content_h += m.total_h + gap;
        measured.push(m);
    }
    content_h += s(10);

    layout.max_msg_scroll = (content_h - view_h).max(0);
    let scroll_from_bottom = st.msg_scroll.clamp(0, layout.max_msg_scroll);
    let scroll_top = (layout.max_msg_scroll - scroll_from_bottom).max(0);

    let mut cursor_y = top + s(10) - scroll_top;

    if st.has_more_messages {
        let btn_w = s(176);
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
                "Muat pesan lebih lama",
                p.sidebar_bg,
                p.accent,
                TextStyle::Small,
                s(8) as f32,
            );
            let hit = clamp_rect_y(btn_rect, top, bottom);
            if hit.bottom > hit.top {
                layout.hits.push(HitRegion {
                    rect: hit,
                    action: UiAction::LoadOlder,
                });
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
        let fill = if msg.from_me { p.bubble_out } else { p.bubble_in };
        cv.rounded_card(bubble_rect, fill, p.bubble_border, s(8) as f32);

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
            if let Some(media) = &msg.media
                && m.media_h > 0
            {
                let m_rect = RECT {
                    left: text_left,
                    top: cy,
                    right: text_right,
                    bottom: cy + m.media_h - s(4),
                };
                if m.is_photo_preview
                    && let Some((img_path, is_full)) = previewable_image_path(msg)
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
                } else {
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
                let hit = clamp_rect_y(m_rect, top, bottom);
                if hit.bottom > hit.top {
                    layout.hits.push(HitRegion {
                        rect: hit,
                        action: UiAction::ClickAttachment(idx),
                    });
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
        let meta_prefix = if msg.edited && !msg.deleted {
            format!("diedit · {time_str}")
        } else {
            time_str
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
            quote_h: 0,
            media_h: 0,
            is_photo_preview: false,
            body_h,
            react_h: 0,
            rich: RichText::default(),
        };
    }

    let quote_h = if msg.quote.is_some() { s(40) } else { 0 };
    let is_photo_preview = previewable_image_path(msg).is_some();
    let media_h = if is_photo_preview {
        s(176)
    } else if msg.media.is_some() || msg.kind != MessageKind::Text {
        s(46)
    } else {
        0
    };

    let rich = parse_whatsapp_text(&msg.body);
    let (body_w, body_h) = if rich.plain.is_empty() {
        (0, 0)
    } else {
        let (w, h) = cv.measure_rich_text(&rich, max_text_w);
        (w, h.max(s(19)))
    };

    let min_w = if is_photo_preview {
        s(248)
    } else if media_h > 0 || quote_h > 0 {
        s(230)
    } else if msg.edited {
        s(132)
    } else {
        s(102)
    };
    let content_w = body_w.max(sender_w);
    let bubble_w = (content_w + inner_pad * 2 + s(4))
        .max(min_w)
        .min(max_bubble_w);
    let react_h = if msg.reactions.is_empty() { 0 } else { s(21) };
    let ts_h = s(21);
    let total_h = s(10) + sender_h + quote_h + media_h + body_h + ts_h + react_h;

    MeasuredBubble {
        total_h,
        bubble_w,
        sender_h,
        quote_h,
        media_h,
        is_photo_preview,
        body_h,
        react_h,
        rich,
    }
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

        let main = compute_child_rects(980, 660, 96, false, true);
        let search = main.search_edit.unwrap();
        let composer = main.composer_edit.unwrap();
        assert!(main.phone_edit.is_none());
        assert!(search.right > search.left && search.bottom > search.top);
        assert!(composer.left > search.right);
        assert!(composer.right < 980 && composer.bottom < 660);

        let pair = compute_child_rects(980, 660, 96, true, false);
        assert!(pair.search_edit.is_none());
        assert!(pair.composer_edit.is_none());
        let phone = pair.phone_edit.unwrap();
        assert!(phone.right > phone.left && phone.bottom > phone.top);
    }
}
