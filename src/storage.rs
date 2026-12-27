//! Lightweight offline-first SQLite archive with WAL mode, lazy pagination,
//! bounded page cache, and WhatsApp-faithful contact name resolution (`saved_name` > `push_name` > phone).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params};

use crate::model::{
    AppearanceConfig, ChatFilter, ChatMessage, ChatSummary, GalleryItem, GalleryTab, GroupMember,
    MediaMeta, MessageKind, MessageStatus, Quote, ThemeMode, WallpaperKind, format_bytes,
    jid_user_tag, short_jid,
};
use crate::richtext::{SpanKind, parse_whatsapp_text};

pub struct Archive {
    conn: Connection,
}

impl Archive {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("gagal membuat folder {}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("gagal membuka archive {}", path.display()))?;
        Self::init(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -2000;
             PRAGMA foreign_keys = ON;

             CREATE TABLE IF NOT EXISTS meta (
                 key   TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS contacts (
                 jid        TEXT PRIMARY KEY,
                 name       TEXT NOT NULL DEFAULT '',
                 saved_name TEXT NOT NULL DEFAULT '',
                 push_name  TEXT NOT NULL DEFAULT ''
             );

             CREATE TABLE IF NOT EXISTS lid_map (
                 lid TEXT PRIMARY KEY,
                 pn  TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS chats (
                 jid             TEXT PRIMARY KEY,
                 name            TEXT NOT NULL,
                 is_group        INTEGER NOT NULL DEFAULT 0,
                 last_ts         INTEGER NOT NULL DEFAULT 0,
                 last_preview    TEXT NOT NULL DEFAULT '',
                 unread          INTEGER NOT NULL DEFAULT 0,
                 pinned          INTEGER NOT NULL DEFAULT 0,
                 archived        INTEGER NOT NULL DEFAULT 0,
                 muted           INTEGER NOT NULL DEFAULT 0,
                 ephemeral_secs  INTEGER NOT NULL DEFAULT 0,
                 unread_mentions INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS idx_chats_order ON chats(last_ts DESC);

             CREATE TABLE IF NOT EXISTS messages (
                 id           TEXT NOT NULL,
                 chat_jid     TEXT NOT NULL,
                 sender_jid   TEXT NOT NULL,
                 sender_name  TEXT NOT NULL,
                 from_me      INTEGER NOT NULL,
                 ts           INTEGER NOT NULL,
                 kind         INTEGER NOT NULL,
                 body         TEXT NOT NULL,
                 quote_id     TEXT,
                 quote_sender TEXT,
                 quote_text   TEXT,
                 reactions    TEXT NOT NULL DEFAULT '',
                 media_name   TEXT,
                 media_mime   TEXT,
                 media_size   INTEGER,
                 media_path   TEXT,
                 thumb_path   TEXT,
                 status       INTEGER NOT NULL DEFAULT 1,
                 edited       INTEGER NOT NULL DEFAULT 0,
                 deleted      INTEGER NOT NULL DEFAULT 0,
                 view_once    INTEGER NOT NULL DEFAULT 0,
                 mentions_me  INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY (chat_jid, id)
             );
             CREATE INDEX IF NOT EXISTS idx_messages_chat_ts ON messages(chat_jid, ts DESC);

             CREATE TABLE IF NOT EXISTS group_members (
                 chat_jid   TEXT NOT NULL,
                 member_jid TEXT NOT NULL,
                 PRIMARY KEY (chat_jid, member_jid)
             );

             CREATE TABLE IF NOT EXISTS media_raw (
                 chat_jid TEXT NOT NULL,
                 msg_id   TEXT NOT NULL,
                 proto    BLOB NOT NULL,
                 PRIMARY KEY (chat_jid, msg_id)
             );",
        )?;

        // Migrate older archives that only had `contacts(jid, name)` cleanly in place.
        let mut cols = Vec::new();
        {
            let mut stmt = conn.prepare("PRAGMA table_info(contacts)")?;
            for row in stmt.query_map([], |r| r.get::<_, String>(1))? {
                cols.push(row?);
            }
        }
        if !cols.iter().any(|c| c == "saved_name") {
            conn.execute_batch(
                "ALTER TABLE contacts ADD COLUMN saved_name TEXT NOT NULL DEFAULT '';
                 ALTER TABLE contacts ADD COLUMN push_name TEXT NOT NULL DEFAULT '';
                 UPDATE contacts SET push_name = name WHERE push_name = '' AND name != '';",
            )?;
        }

        // Migrate older archives for status ticks, edit/revoke flags, and thumbnail previews.
        let mut msg_cols = Vec::new();
        {
            let mut stmt = conn.prepare("PRAGMA table_info(messages)")?;
            for row in stmt.query_map([], |r| r.get::<_, String>(1))? {
                msg_cols.push(row?);
            }
        }
        if !msg_cols.iter().any(|c| c == "thumb_path") {
            conn.execute("ALTER TABLE messages ADD COLUMN thumb_path TEXT", [])?;
        }
        if !msg_cols.iter().any(|c| c == "status") {
            conn.execute(
                "ALTER TABLE messages ADD COLUMN status INTEGER NOT NULL DEFAULT 1",
                [],
            )?;
        }
        if !msg_cols.iter().any(|c| c == "edited") {
            conn.execute(
                "ALTER TABLE messages ADD COLUMN edited INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !msg_cols.iter().any(|c| c == "deleted") {
            conn.execute(
                "ALTER TABLE messages ADD COLUMN deleted INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !msg_cols.iter().any(|c| c == "view_once") {
            conn.execute(
                "ALTER TABLE messages ADD COLUMN view_once INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !msg_cols.iter().any(|c| c == "mentions_me") {
            conn.execute(
                "ALTER TABLE messages ADD COLUMN mentions_me INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }

        // Migrate older archives for chat pin, archive, mute, ephemeral timer, and mention badge flags.
        let mut chat_cols = Vec::new();
        {
            let mut stmt = conn.prepare("PRAGMA table_info(chats)")?;
            for row in stmt.query_map([], |r| r.get::<_, String>(1))? {
                chat_cols.push(row?);
            }
        }
        if !chat_cols.iter().any(|c| c == "pinned") {
            conn.execute(
                "ALTER TABLE chats ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !chat_cols.iter().any(|c| c == "archived") {
            conn.execute(
                "ALTER TABLE chats ADD COLUMN archived INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !chat_cols.iter().any(|c| c == "muted") {
            conn.execute(
                "ALTER TABLE chats ADD COLUMN muted INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !chat_cols.iter().any(|c| c == "ephemeral_secs") {
            conn.execute(
                "ALTER TABLE chats ADD COLUMN ephemeral_secs INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        if !chat_cols.iter().any(|c| c == "unread_mentions") {
            conn.execute(
                "ALTER TABLE chats ADD COLUMN unread_mentions INTEGER NOT NULL DEFAULT 0",
                [],
            )?;
        }
        Ok(Self { conn })
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO meta(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| {
                r.get(0)
            })
            .optional()
            .map_err(Into::into)
    }

    /// Records a `@lid` <-> `@s.whatsapp.net` phone-number mapping and merges any duplicate `@lid` chat row.
    pub fn upsert_lid_pair(&self, lid: &str, pn: &str) -> Result<()> {
        if lid.is_empty() || pn.is_empty() || lid == pn {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO lid_map(lid, pn) VALUES (?1, ?2)
             ON CONFLICT(lid) DO UPDATE SET pn = excluded.pn",
            params![lid, pn],
        )?;
        // Merge contact names if any were previously saved under the LID key.
        if let Some((lid_saved, lid_push)) = self
            .conn
            .query_row(
                "SELECT saved_name, push_name FROM contacts WHERE jid = ?1",
                params![lid],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        {
            if !lid_saved.is_empty() {
                let _ = self.upsert_saved_contact(pn, &lid_saved);
            }
            if !lid_push.is_empty() {
                let _ = self.upsert_push_name(pn, &lid_push);
            }
        }
        // Merge duplicate LID chat row into the canonical phone-number chat if present.
        if let Some(lid_chat) = self
            .conn
            .query_row(
                "SELECT jid, name, is_group, last_ts, last_preview, unread, pinned, archived, muted, ephemeral_secs, unread_mentions FROM chats WHERE jid = ?1",
                params![lid],
                row_to_chat,
            )
            .optional()?
        {
            let _ = self.upsert_chat(&ChatSummary {
                jid: pn.to_owned(),
                ..lid_chat
            });
            let _ = self.conn.execute(
                "UPDATE OR IGNORE messages SET chat_jid = ?2 WHERE chat_jid = ?1",
                params![lid, pn],
            );
            let _ = self.conn.execute(
                "UPDATE OR IGNORE media_raw SET chat_jid = ?2 WHERE chat_jid = ?1",
                params![lid, pn],
            );
            let _ = self
                .conn
                .execute("DELETE FROM messages WHERE chat_jid = ?1", params![lid]);
            let _ = self
                .conn
                .execute("DELETE FROM media_raw WHERE chat_jid = ?1", params![lid]);
            let _ = self
                .conn
                .execute("DELETE FROM chats WHERE jid = ?1", params![lid]);
        }
        Ok(())
    }

    pub fn resolve_lid(&self, jid: &str) -> Option<String> {
        self.conn
            .query_row("SELECT pn FROM lid_map WHERE lid = ?1", params![jid], |r| {
                r.get(0)
            })
            .optional()
            .ok()
            .flatten()
    }

    /// Saves an authoritative phone address-book contact name (from WhatsApp `ContactUpdate`).
    /// Always takes priority over push names in both the chat list and group messages.
    pub fn upsert_saved_contact(&self, jid: &str, saved_name: &str) -> Result<()> {
        let saved_name = saved_name.trim();
        if jid.is_empty() || saved_name.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO contacts(jid, name, saved_name, push_name)
             VALUES (?1, ?2, ?2, '')
             ON CONFLICT(jid) DO UPDATE SET
               saved_name = excluded.saved_name,
               name = excluded.saved_name",
            params![jid, saved_name],
        )?;
        self.conn.execute(
            "UPDATE chats SET name = ?2 WHERE jid = ?1 AND is_group = 0",
            params![jid, saved_name],
        )?;
        Ok(())
    }

    /// Clears a saved address-book name when the contact is deleted on the phone,
    /// falling back gracefully to push name or phone number.
    pub fn clear_saved_contact(&self, jid: &str) -> Result<()> {
        if jid.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE contacts SET saved_name = '', name = push_name WHERE jid = ?1",
            params![jid],
        )?;
        let fallback = self
            .contact_name(jid)
            .unwrap_or_else(|| crate::model::short_jid(jid));
        self.conn.execute(
            "UPDATE chats SET name = ?2 WHERE jid = ?1 AND is_group = 0",
            params![jid, fallback],
        )?;
        Ok(())
    }

    /// Stores a user's self-set WhatsApp push name without ever overwriting a saved contact name.
    pub fn upsert_push_name(&self, jid: &str, push_name: &str) -> Result<()> {
        let push_name = push_name.trim();
        if jid.is_empty() || push_name.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "INSERT INTO contacts(jid, name, saved_name, push_name)
             VALUES (?1, ?2, '', ?2)
             ON CONFLICT(jid) DO UPDATE SET
               push_name = excluded.push_name,
               name = CASE WHEN contacts.saved_name != '' THEN contacts.saved_name ELSE excluded.push_name END",
            params![jid, push_name],
        )?;
        self.conn.execute(
            "UPDATE chats SET name = ?2
             WHERE jid = ?1 AND is_group = 0
               AND (name = '' OR name = ?1 OR name LIKE '+%')
               AND NOT EXISTS (SELECT 1 FROM contacts c WHERE c.jid = ?1 AND c.saved_name != '')",
            params![jid, push_name],
        )?;
        Ok(())
    }

    /// Returns the best WhatsApp display name for `jid`: saved phone contact name first, then push name.
    pub fn contact_name(&self, jid: &str) -> Option<String> {
        let canonical = self.resolve_lid(jid).unwrap_or_else(|| jid.to_owned());
        self.conn
            .query_row(
                "SELECT CASE
                            WHEN saved_name != '' THEN saved_name
                            WHEN push_name != '' THEN push_name
                            WHEN name != '' THEN name
                            ELSE NULL
                        END
                 FROM contacts
                 WHERE jid = ?1 OR jid = ?2
                 ORDER BY CASE WHEN saved_name != '' THEN 0 WHEN push_name != '' THEN 1 ELSE 2 END
                 LIMIT 1",
                params![canonical, jid],
                |r| r.get::<_, Option<String>>(0),
            )
            .optional()
            .ok()
            .flatten()
            .flatten()
            .filter(|s| !s.is_empty())
    }

    pub fn upsert_chat(&self, chat: &ChatSummary) -> Result<()> {
        self.conn.execute(
            "INSERT INTO chats(jid, name, is_group, last_ts, last_preview, unread, pinned, archived, muted, ephemeral_secs, unread_mentions)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(jid) DO UPDATE SET
               name = CASE
                   WHEN chats.is_group = 1 AND excluded.name != '' AND excluded.name NOT LIKE '+%' THEN excluded.name
                   WHEN chats.is_group = 0 AND excluded.name != '' AND (chats.name = '' OR chats.name LIKE '+%') THEN excluded.name
                   ELSE chats.name
               END,
               is_group = MAX(chats.is_group, excluded.is_group),
               last_ts = MAX(chats.last_ts, excluded.last_ts),
               last_preview = CASE WHEN excluded.last_ts >= chats.last_ts AND excluded.last_preview != '' THEN excluded.last_preview ELSE chats.last_preview END,
               unread = CASE WHEN excluded.unread > chats.unread THEN excluded.unread ELSE chats.unread END,
               pinned = MAX(chats.pinned, excluded.pinned),
               archived = MAX(chats.archived, excluded.archived),
               muted = MAX(chats.muted, excluded.muted),
               ephemeral_secs = CASE WHEN excluded.ephemeral_secs > 0 THEN excluded.ephemeral_secs ELSE chats.ephemeral_secs END,
               unread_mentions = MAX(chats.unread_mentions, excluded.unread_mentions)",
            params![
                chat.jid,
                chat.name,
                i32::from(chat.is_group),
                chat.last_ts,
                chat.last_preview,
                chat.unread,
                i32::from(chat.pinned),
                i32::from(chat.archived),
                i32::from(chat.muted),
                chat.ephemeral_secs,
                chat.unread_mentions,
            ],
        )?;
        Ok(())
    }

    pub fn ensure_chat_exists(&self, jid: &str, name: &str) -> Result<()> {
        let display = if name.trim().is_empty() {
            self.contact_name(jid)
                .unwrap_or_else(|| crate::model::short_jid(jid))
        } else {
            name.trim().to_owned()
        };
        let is_group = jid.ends_with("@g.us");
        self.conn.execute(
            "INSERT INTO chats(jid, name, is_group, last_ts, last_preview, unread)
             VALUES (?1, ?2, ?3, ?4, '', 0)
             ON CONFLICT(jid) DO UPDATE SET archived = 0",
            params![jid, display, i32::from(is_group), crate::model::now_unix()],
        )?;
        Ok(())
    }

    pub fn set_chat_pin(&self, chat_jid: &str, pinned: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET pinned = ?2 WHERE jid = ?1",
            params![chat_jid, i32::from(pinned)],
        )?;
        Ok(())
    }

    pub fn set_chat_archive(&self, chat_jid: &str, archived: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET archived = ?2, pinned = CASE WHEN ?2 = 1 THEN 0 ELSE pinned END WHERE jid = ?1",
            params![chat_jid, i32::from(archived)],
        )?;
        Ok(())
    }

    pub fn set_chat_mute(&self, chat_jid: &str, muted: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET muted = ?2 WHERE jid = ?1",
            params![chat_jid, i32::from(muted)],
        )?;
        Ok(())
    }

    pub fn set_chat_unread(&self, chat_jid: &str, unread: bool) -> Result<()> {
        if unread {
            self.conn.execute(
                "UPDATE chats SET unread = MAX(unread, 1) WHERE jid = ?1",
                params![chat_jid],
            )?;
        } else {
            self.conn.execute("UPDATE chats SET unread = 0 WHERE jid = ?1", params![chat_jid])?;
        }
        Ok(())
    }

    pub fn is_chat_muted(&self, chat_jid: &str) -> bool {
        self.conn
            .query_row(
                "SELECT muted FROM chats WHERE jid = ?1",
                params![chat_jid],
                |r| r.get::<_, i32>(0),
            )
            .optional()
            .ok()
            .flatten()
            .is_some_and(|v| v != 0)
    }

    pub fn set_chat_ephemeral(&self, chat_jid: &str, secs: u32) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET ephemeral_secs = ?2 WHERE jid = ?1",
            params![chat_jid, secs],
        )?;
        Ok(())
    }

    pub fn chat_ephemeral(&self, chat_jid: &str) -> u32 {
        self.conn
            .query_row(
                "SELECT ephemeral_secs FROM chats WHERE jid = ?1",
                params![chat_jid],
                |r| r.get::<_, u32>(0),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(0)
    }

    pub fn upsert_group_members(&self, chat_jid: &str, member_jids: &[String]) -> Result<()> {
        if !chat_jid.ends_with("@g.us") || member_jids.is_empty() {
            return Ok(());
        }
        let mut stmt = self.conn.prepare(
            "INSERT OR IGNORE INTO group_members(chat_jid, member_jid) VALUES (?1, ?2)",
        )?;
        for jid in member_jids {
            if !jid.is_empty() && jid != chat_jid {
                stmt.execute(params![chat_jid, jid])?;
            }
        }
        Ok(())
    }

    /// Returns deduplicated group participants (from synced group metadata + observed senders)
    /// resolved against the user's phone address book (`saved_name` > `push_name` > phone).
    pub fn list_group_members(
        &self,
        chat_jid: &str,
        exclude_me_jid: &str,
    ) -> Result<Vec<GroupMember>> {
        if !chat_jid.ends_with("@g.us") {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT COALESCE(lm.pn, gm.member_jid) AS canonical_jid,
                    COALESCE(
                        NULLIF(c_res.saved_name, ''),
                        NULLIF(c_raw.saved_name, ''),
                        NULLIF(c_res.push_name, ''),
                        NULLIF(c_raw.push_name, ''),
                        ''
                    ) AS resolved_name
             FROM (
                 SELECT member_jid FROM group_members WHERE chat_jid = ?1
                 UNION
                 SELECT sender_jid AS member_jid FROM messages
                 WHERE chat_jid = ?1 AND from_me = 0 AND sender_jid != '' AND sender_jid != ?1
             ) gm
             LEFT JOIN lid_map lm ON lm.lid = gm.member_jid
             LEFT JOIN contacts c_res ON c_res.jid = lm.pn
             LEFT JOIN contacts c_raw ON c_raw.jid = gm.member_jid
             LIMIT 250",
        )?;
        let me_tag = jid_user_tag(exclude_me_jid);
        let mut seen = std::collections::HashSet::new();
        let mut out = Vec::new();
        for row in stmt.query_map(params![chat_jid], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })? {
            let (jid, resolved) = row?;
            if jid.is_empty() || jid == chat_jid {
                continue;
            }
            let tag = jid_user_tag(&jid);
            if !me_tag.is_empty() && tag == me_tag {
                continue;
            }
            if !seen.insert(jid.clone()) {
                continue;
            }
            let display_name = if !resolved.trim().is_empty() {
                resolved.trim().to_owned()
            } else {
                short_jid(&jid)
            };
            out.push(GroupMember {
                jid,
                display_name,
                user_tag: tag,
            });
        }
        out.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
        });
        Ok(out)
    }

    /// Rewrites WhatsApp wire mention tokens (`@628123...` or `@12345lid`) to readable `@NamaKontak`.
    pub fn resolve_mention_text(
        &self,
        body: &str,
        mentioned_jids: &[String],
        me_jids: &[&str],
    ) -> String {
        if mentioned_jids.is_empty() || !body.contains('@') {
            return body.to_owned();
        }
        let mut out = body.to_owned();
        for raw_jid in mentioned_jids {
            let raw_tag = jid_user_tag(raw_jid);
            if raw_tag.is_empty() {
                continue;
            }
            let canonical = self
                .resolve_lid(raw_jid)
                .unwrap_or_else(|| raw_jid.clone());
            let canon_tag = jid_user_tag(&canonical);
            let is_me = me_jids.iter().any(|m| {
                let mt = jid_user_tag(m);
                !mt.is_empty() && (mt == raw_tag || mt == canon_tag)
            });
            let label = if is_me {
                "Saya".to_owned()
            } else {
                self.contact_name(&canonical)
                    .or_else(|| self.contact_name(raw_jid))
                    .unwrap_or_else(|| short_jid(&canonical))
            };
            // Keep mention single-token friendly by replacing whitespace with underscores only if needed?
            // Actually WhatsApp shows full name cleanly (`@Budi Santoso`); keep readable display name!
            let token_raw = format!("@{raw_tag}");
            let replacement = format!("@{label}");
            if out.contains(&token_raw) {
                out = out.replace(&token_raw, &replacement);
            }
            if canon_tag != raw_tag {
                let token_canon = format!("@{canon_tag}");
                if out.contains(&token_canon) {
                    out = out.replace(&token_canon, &replacement);
                }
            }
        }
        out
    }

    /// Lazy SQLite query backing the per-chat Media / Dokumen / Tautan gallery panel.
    pub fn list_gallery_items(
        &self,
        chat_jid: &str,
        tab: GalleryTab,
        limit: usize,
    ) -> Result<Vec<GalleryItem>> {
        let cap = limit.clamp(1, 150) as i64;
        let select_cols = message_select_sql();
        let mut out = Vec::new();
        match tab {
            GalleryTab::Media => {
                let sql = format!(
                    "{select_cols}
                     WHERE m.chat_jid = ?1 AND m.deleted = 0 AND m.view_once = 0 AND m.kind IN (1, 4)
                     ORDER BY m.ts DESC LIMIT ?2"
                );
                let mut stmt = self.conn.prepare(&sql)?;
                for row in stmt.query_map(params![chat_jid, cap], row_to_message)? {
                    let m = row?;
                    let (local_path, thumb_path, has_download_key, size_lbl, fname) =
                        match &m.media {
                            Some(mm) => (
                                mm.local_path.clone(),
                                mm.thumb_path.clone(),
                                mm.has_download_key,
                                mm.size.map(format_bytes).unwrap_or_default(),
                                mm.file_name.clone(),
                            ),
                            None => (None, None, false, String::new(), None),
                        };
                    let title = if !m.body.trim().is_empty() {
                        m.body.lines().next().unwrap_or("").chars().take(48).collect()
                    } else if let Some(n) = fname {
                        n
                    } else {
                        m.kind.label().to_owned()
                    };
                    let subtitle = if size_lbl.is_empty() {
                        m.kind.label().to_owned()
                    } else {
                        format!("{} · {size_lbl}", m.kind.label())
                    };
                    out.push(GalleryItem {
                        msg_id: m.id,
                        ts: m.ts,
                        sender_name: m.sender_name,
                        kind: m.kind,
                        title,
                        subtitle,
                        local_path,
                        thumb_path,
                        url: None,
                        has_download_key,
                    });
                }
            }
            GalleryTab::Docs => {
                let sql = format!(
                    "{select_cols}
                     WHERE m.chat_jid = ?1 AND m.deleted = 0 AND m.view_once = 0 AND m.kind = 2
                     ORDER BY m.ts DESC LIMIT ?2"
                );
                let mut stmt = self.conn.prepare(&sql)?;
                for row in stmt.query_map(params![chat_jid, cap], row_to_message)? {
                    let m = row?;
                    let (local_path, has_download_key, size_lbl, fname) = match &m.media {
                        Some(mm) => (
                            mm.local_path.clone(),
                            mm.has_download_key,
                            mm.size.map(format_bytes).unwrap_or_default(),
                            mm.file_name.clone(),
                        ),
                        None => (None, false, String::new(), None),
                    };
                    let title = fname
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Dokumen".into());
                    let subtitle = if size_lbl.is_empty() {
                        m.sender_name.clone()
                    } else {
                        format!("{size_lbl} · {}", m.sender_name)
                    };
                    out.push(GalleryItem {
                        msg_id: m.id,
                        ts: m.ts,
                        sender_name: m.sender_name,
                        kind: m.kind,
                        title,
                        subtitle,
                        local_path,
                        thumb_path: None,
                        url: None,
                        has_download_key,
                    });
                }
            }
            GalleryTab::Links => {
                let sql = format!(
                    "{select_cols}
                     WHERE m.chat_jid = ?1 AND m.deleted = 0
                       AND (m.body LIKE '%http://%' OR m.body LIKE '%https://%'
                            OR m.body LIKE '%HTTP://%' OR m.body LIKE '%HTTPS://%')
                     ORDER BY m.ts DESC LIMIT ?2"
                );
                let mut stmt = self.conn.prepare(&sql)?;
                for row in stmt.query_map(params![chat_jid, cap], row_to_message)? {
                    let m = row?;
                    let rich = parse_whatsapp_text(&m.body);
                    for span in rich.spans {
                        if let SpanKind::Link(url) = span.kind {
                            let host = url
                                .split("://")
                                .nth(1)
                                .and_then(|r| r.split('/').next())
                                .unwrap_or(&url)
                                .to_owned();
                            out.push(GalleryItem {
                                msg_id: m.id.clone(),
                                ts: m.ts,
                                sender_name: m.sender_name.clone(),
                                kind: MessageKind::Text,
                                title: host,
                                subtitle: url.clone(),
                                local_path: None,
                                thumb_path: None,
                                url: Some(url),
                                has_download_key: false,
                            });
                            if out.len() >= cap as usize {
                                break;
                            }
                        }
                    }
                    if out.len() >= cap as usize {
                        break;
                    }
                }
            }
        }
        Ok(out)
    }

    pub fn load_appearance(&self) -> AppearanceConfig {
        let theme_mode = self
            .get_meta("ui_theme_mode")
            .ok()
            .flatten()
            .map(|s| ThemeMode::parse(&s))
            .unwrap_or_default();
        let accent_rgb = self
            .get_meta("ui_accent_rgb")
            .ok()
            .flatten()
            .and_then(|s| u32::from_str_radix(s.trim(), 16).ok());
        let wallpaper_kind = self
            .get_meta("ui_wallpaper_kind")
            .ok()
            .flatten()
            .map(|s| WallpaperKind::parse(&s))
            .unwrap_or_default();
        let wallpaper_path = self
            .get_meta("ui_wallpaper_path")
            .ok()
            .flatten()
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let wallpaper_dim = self
            .get_meta("ui_wallpaper_dim")
            .ok()
            .flatten()
            .and_then(|s| s.parse::<u8>().ok())
            .map(|v| v.clamp(10, 85))
            .unwrap_or(40);
        let font_zoom = self
            .get_meta("ui_font_zoom")
            .ok()
            .flatten()
            .and_then(|s| s.parse::<u8>().ok())
            .map(|v| v.clamp(80, 150))
            .unwrap_or(100);
        AppearanceConfig {
            theme_mode,
            accent_rgb,
            wallpaper_kind,
            wallpaper_path,
            wallpaper_dim,
            font_zoom,
        }
    }

    pub fn save_appearance(&self, cfg: &AppearanceConfig) -> Result<()> {
        self.set_meta("ui_theme_mode", cfg.theme_mode.as_str())?;
        let accent_str = cfg
            .accent_rgb
            .map(|c| format!("{c:06X}"))
            .unwrap_or_default();
        self.set_meta("ui_accent_rgb", &accent_str)?;
        self.set_meta("ui_wallpaper_kind", cfg.wallpaper_kind.as_str())?;
        let wp_path = cfg
            .wallpaper_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.set_meta("ui_wallpaper_path", &wp_path)?;
        self.set_meta("ui_wallpaper_dim", &cfg.wallpaper_dim.to_string())?;
        self.set_meta("ui_font_zoom", &cfg.font_zoom.to_string())?;
        Ok(())
    }

    pub fn upsert_message(
        &self,
        msg: &ChatMessage,
        media_proto: Option<&[u8]>,
        increment_unread: bool,
    ) -> Result<()> {
        let preview = message_preview(msg);
        let is_group = msg.chat_jid.ends_with("@g.us");
        let fallback_name = self
            .contact_name(&msg.chat_jid)
            .unwrap_or_else(|| crate::model::short_jid(&msg.chat_jid));

        let mention_inc = i32::from(increment_unread && msg.mentions_me && !msg.from_me);
        self.conn.execute(
            "INSERT INTO chats(jid, name, is_group, last_ts, last_preview, unread, unread_mentions)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(jid) DO UPDATE SET
               last_ts = MAX(chats.last_ts, excluded.last_ts),
               last_preview = CASE WHEN excluded.last_ts >= chats.last_ts THEN excluded.last_preview ELSE chats.last_preview END,
               unread = chats.unread + ?6,
               unread_mentions = chats.unread_mentions + ?7",
            params![
                msg.chat_jid,
                fallback_name,
                i32::from(is_group),
                msg.ts,
                preview,
                i32::from(increment_unread),
                mention_inc,
            ],
        )?;

        if is_group && !msg.from_me && !msg.sender_jid.is_empty() && msg.sender_jid != msg.chat_jid {
            let _ = self.conn.execute(
                "INSERT OR IGNORE INTO group_members(chat_jid, member_jid) VALUES (?1, ?2)",
                params![msg.chat_jid, msg.sender_jid],
            );
        }

        let (quote_id, quote_sender, quote_text) = match &msg.quote {
            Some(q) => (
                Some(q.id.as_str()),
                Some(q.sender.as_str()),
                Some(q.preview.as_str()),
            ),
            None => (None, None, None),
        };
        let (media_name, media_mime, media_size, media_path, thumb_path) = match &msg.media {
            Some(m) => (
                m.file_name.as_deref(),
                m.mime.as_deref(),
                m.size.map(|s| s as i64),
                m.local_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                m.thumb_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            ),
            None => (None, None, None, None, None),
        };

        self.conn.execute(
            "INSERT INTO messages(
                 id, chat_jid, sender_jid, sender_name, from_me, ts, kind, body,
                 quote_id, quote_sender, quote_text, reactions,
                 media_name, media_mime, media_size, media_path, thumb_path,
                 status, edited, deleted, view_once, mentions_me
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
             ON CONFLICT(chat_jid, id) DO UPDATE SET
                 sender_jid = CASE
                     WHEN messages.sender_jid = messages.chat_jid AND excluded.sender_jid != excluded.chat_jid
                     THEN excluded.sender_jid
                     ELSE messages.sender_jid
                 END,
                 sender_name = CASE
                     WHEN excluded.sender_name != '' AND (
                         messages.sender_name = '' OR messages.sender_name LIKE '+%' OR messages.sender_name = 'Anggota'
                     )
                     THEN excluded.sender_name
                     ELSE messages.sender_name
                 END,
                 body = CASE WHEN messages.deleted = 1 THEN '' WHEN excluded.body != '' THEN excluded.body ELSE messages.body END,
                 reactions = CASE WHEN messages.deleted = 1 THEN '' WHEN excluded.reactions != '' THEN excluded.reactions ELSE messages.reactions END,
                 media_path = COALESCE(excluded.media_path, messages.media_path),
                 thumb_path = COALESCE(excluded.thumb_path, messages.thumb_path),
                 status = MAX(messages.status, excluded.status),
                 edited = MAX(messages.edited, excluded.edited),
                 deleted = MAX(messages.deleted, excluded.deleted),
                 view_once = MAX(messages.view_once, excluded.view_once),
                 mentions_me = MAX(messages.mentions_me, excluded.mentions_me)",
            params![
                msg.id,
                msg.chat_jid,
                msg.sender_jid,
                msg.sender_name,
                i32::from(msg.from_me),
                msg.ts,
                msg.kind as u8,
                msg.body,
                quote_id,
                quote_sender,
                quote_text,
                msg.reactions,
                media_name,
                media_mime,
                media_size,
                media_path,
                thumb_path,
                msg.status as u8,
                i32::from(msg.edited),
                i32::from(msg.deleted),
                i32::from(msg.view_once),
                i32::from(msg.mentions_me),
            ],
        )?;

        if let Some(proto) = media_proto {
            self.conn.execute(
                "INSERT INTO media_raw(chat_jid, msg_id, proto) VALUES (?1, ?2, ?3)
                 ON CONFLICT(chat_jid, msg_id) DO UPDATE SET proto = excluded.proto",
                params![msg.chat_jid, msg.id, proto],
            )?;
        }
        Ok(())
    }

    pub fn add_reaction(&self, chat_jid: &str, msg_id: &str, emoji: &str) -> Result<()> {
        let existing: Option<String> = self
            .conn
            .query_row(
                "SELECT reactions FROM messages WHERE chat_jid = ?1 AND id = ?2",
                params![chat_jid, msg_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(current) = existing else {
            return Ok(());
        };
        let mut parts: Vec<&str> = current.split_whitespace().collect();
        if emoji.is_empty() {
            parts.pop();
        } else if !parts.contains(&emoji) {
            parts.push(emoji);
        }
        let updated = parts.join(" ");
        self.conn.execute(
            "UPDATE messages SET reactions = ?3 WHERE chat_jid = ?1 AND id = ?2",
            params![chat_jid, msg_id, updated],
        )?;
        Ok(())
    }

    pub fn set_media_path(&self, chat_jid: &str, msg_id: &str, path: &Path) -> Result<()> {
        self.conn.execute(
            "UPDATE messages SET media_path = ?3 WHERE chat_jid = ?1 AND id = ?2",
            params![chat_jid, msg_id, path.to_string_lossy().as_ref()],
        )?;
        Ok(())
    }

    /// Monotonically advances delivery/read tick status (`Pending < Sent < Delivered < Read`).
    pub fn update_message_status(
        &self,
        chat_jid: &str,
        msg_ids: &[String],
        status: MessageStatus,
    ) -> Result<Vec<String>> {
        let mut changed = Vec::new();
        let st = status as u8;
        for id in msg_ids {
            let n = if chat_jid.is_empty() {
                self.conn.execute(
                    "UPDATE messages SET status = ?2 WHERE id = ?1 AND status < ?2",
                    params![id, st],
                )?
            } else {
                self.conn.execute(
                    "UPDATE messages SET status = ?3 WHERE chat_jid = ?1 AND id = ?2 AND status < ?3",
                    params![chat_jid, id, st],
                )?
            };
            if n > 0 {
                changed.push(id.clone());
            }
        }
        Ok(changed)
    }

    /// Advances status for a single message id (used for ServerAck when chat JID is unknown)
    /// and returns its owning `chat_jid` if found.
    pub fn update_message_status_by_id(
        &self,
        msg_id: &str,
        status: MessageStatus,
    ) -> Result<Option<String>> {
        let chat: Option<String> = self
            .conn
            .query_row(
                "SELECT chat_jid FROM messages WHERE id = ?1 LIMIT 1",
                params![msg_id],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(chat_jid) = chat {
            let _ = self.conn.execute(
                "UPDATE messages SET status = ?3 WHERE chat_jid = ?1 AND id = ?2 AND status < ?3",
                params![chat_jid, msg_id, status as u8],
            )?;
            return Ok(Some(chat_jid));
        }
        Ok(None)
    }

    /// Applies an edit to an archived message and refreshes the chat list preview if latest.
    pub fn edit_message(&self, chat_jid: &str, msg_id: &str, new_body: &str) -> Result<bool> {
        let updated = self.conn.execute(
            "UPDATE messages SET body = ?3, edited = 1
             WHERE chat_jid = ?1 AND id = ?2 AND deleted = 0",
            params![chat_jid, msg_id, new_body],
        )?;
        if updated > 0 {
            let _ = self.refresh_chat_tail(chat_jid);
            return Ok(true);
        }
        Ok(false)
    }

    /// Marks an archived message as revoked ("Pesan ini telah dihapus") and clears attachment metadata.
    pub fn revoke_message(&self, chat_jid: &str, msg_id: &str) -> Result<bool> {
        let updated = self.conn.execute(
            "UPDATE messages
             SET deleted = 1, body = '', reactions = '',
                 media_name = NULL, media_mime = NULL, media_size = NULL,
                 media_path = NULL, thumb_path = NULL
             WHERE chat_jid = ?1 AND id = ?2",
            params![chat_jid, msg_id],
        )?;
        let _ = self.conn.execute(
            "DELETE FROM media_raw WHERE chat_jid = ?1 AND msg_id = ?2",
            params![chat_jid, msg_id],
        );
        if updated > 0 {
            let _ = self.refresh_chat_tail(chat_jid);
            return Ok(true);
        }
        Ok(false)
    }

    /// Permanently deletes a single message from the local archive ("Delete for me").
    pub fn delete_message_local(&self, chat_jid: &str, msg_id: &str) -> Result<bool> {
        let removed = self.conn.execute(
            "DELETE FROM messages WHERE chat_jid = ?1 AND id = ?2",
            params![chat_jid, msg_id],
        )?;
        let _ = self.conn.execute(
            "DELETE FROM media_raw WHERE chat_jid = ?1 AND msg_id = ?2",
            params![chat_jid, msg_id],
        );
        if removed > 0 {
            let _ = self.refresh_chat_tail(chat_jid);
            return Ok(true);
        }
        Ok(false)
    }

    fn refresh_chat_tail(&self, chat_jid: &str) -> Result<()> {
        let sql = format!(
            "{} WHERE m.chat_jid = ?1 ORDER BY m.ts DESC LIMIT 1",
            message_select_sql()
        );
        let latest: Option<ChatMessage> = self
            .conn
            .query_row(&sql, params![chat_jid], row_to_message)
            .optional()?;
        match latest {
            Some(m) => {
                let preview = message_preview(&m);
                self.conn.execute(
                    "UPDATE chats SET last_ts = ?2, last_preview = ?3 WHERE jid = ?1",
                    params![chat_jid, m.ts, preview],
                )?;
            }
            None => {
                self.conn.execute(
                    "UPDATE chats SET last_preview = '' WHERE jid = ?1",
                    params![chat_jid],
                )?;
            }
        }
        Ok(())
    }

    pub fn get_media_proto(&self, chat_jid: &str, msg_id: &str) -> Result<Option<Vec<u8>>> {
        self.conn
            .query_row(
                "SELECT proto FROM media_raw WHERE chat_jid = ?1 AND msg_id = ?2",
                params![chat_jid, msg_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(Into::into)
    }

    pub fn mark_chat_read(&self, chat_jid: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE chats SET unread = 0, unread_mentions = 0 WHERE jid = ?1",
            params![chat_jid],
        )?;
        Ok(())
    }

    /// Lists chats with live WhatsApp contact name resolution (`saved_name` > `push_name` > chat fallback),
    /// pinned chats always first, filtered by `ChatFilter`.
    pub fn list_chats(
        &self,
        query: &str,
        filter: ChatFilter,
        limit: usize,
    ) -> Result<Vec<ChatSummary>> {
        let q = query.trim();
        let mut out = Vec::new();
        let filter_clause = match filter {
            ChatFilter::All => "ch.archived = 0",
            ChatFilter::Unread => "ch.archived = 0 AND ch.unread > 0",
            ChatFilter::Groups => "ch.archived = 0 AND ch.is_group = 1",
            ChatFilter::Archived => "ch.archived = 1",
        };
        let base_sql = format!(
            "SELECT ch.jid,
                    CASE
                        WHEN ch.is_group = 1 THEN ch.name
                        WHEN COALESCE(NULLIF(c_res.saved_name, ''), NULLIF(c_raw.saved_name, '')) IS NOT NULL
                            THEN COALESCE(NULLIF(c_res.saved_name, ''), NULLIF(c_raw.saved_name, ''))
                        WHEN COALESCE(NULLIF(c_res.push_name, ''), NULLIF(c_raw.push_name, '')) IS NOT NULL
                            THEN COALESCE(NULLIF(c_res.push_name, ''), NULLIF(c_raw.push_name, ''))
                        ELSE ch.name
                    END AS resolved_name,
                    ch.is_group, ch.last_ts, ch.last_preview, ch.unread,
                    ch.pinned, ch.archived, ch.muted, ch.ephemeral_secs, ch.unread_mentions
             FROM chats ch
             LEFT JOIN lid_map lm ON lm.lid = ch.jid
             LEFT JOIN contacts c_res ON c_res.jid = lm.pn
             LEFT JOIN contacts c_raw ON c_raw.jid = ch.jid
             WHERE {filter_clause}"
        );

        if q.is_empty() {
            let sql = format!("{base_sql} ORDER BY ch.pinned DESC, ch.last_ts DESC LIMIT ?1");
            let mut stmt = self.conn.prepare(&sql)?;
            for row in stmt.query_map(params![limit as i64], row_to_chat)? {
                out.push(row?);
            }
        } else {
            let pattern = format!("%{q}%");
            let sql = format!(
                "SELECT * FROM ({base_sql})
                 WHERE resolved_name LIKE ?1 OR jid LIKE ?1 OR last_preview LIKE ?1
                 ORDER BY pinned DESC, last_ts DESC
                 LIMIT ?2"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            for row in stmt.query_map(params![pattern, limit as i64], row_to_chat)? {
                out.push(row?);
            }
        }
        Ok(out)
    }

    pub fn set_chat_name(&self, chat_jid: &str, name: &str) -> Result<()> {
        let name = name.trim();
        if chat_jid.is_empty() || name.is_empty() {
            return Ok(());
        }
        self.conn.execute(
            "UPDATE chats SET name = ?2 WHERE jid = ?1",
            params![chat_jid, name],
        )?;
        Ok(())
    }

    pub fn list_unnamed_groups(&self, limit: usize) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT jid FROM chats
             WHERE is_group = 1 AND (name = '' OR name = jid OR name LIKE '+%')
             ORDER BY last_ts DESC
             LIMIT ?1",
        )?;
        let mut out = Vec::new();
        for row in stmt.query_map(params![limit as i64], |r| r.get::<_, String>(0))? {
            out.push(row?);
        }
        Ok(out)
    }

    /// Loads up to `limit` messages chronologically (oldest -> newest) before `before_ts`,
    /// dynamically resolving sender names from the synced WhatsApp contact book.
    pub fn load_messages(
        &self,
        chat_jid: &str,
        before_ts: Option<i64>,
        limit: usize,
    ) -> Result<(Vec<ChatMessage>, bool)> {
        let fetch = (limit + 1) as i64;
        let mut rows_vec = Vec::new();
        let select_cols = message_select_sql();
        if let Some(before) = before_ts {
            let sql = format!(
                "{select_cols} WHERE m.chat_jid = ?1 AND m.ts < ?2 ORDER BY m.ts DESC LIMIT ?3"
            );
            let mut stmt = self.conn.prepare(&sql)?;
            for row in stmt.query_map(params![chat_jid, before, fetch], row_to_message)? {
                rows_vec.push(row?);
            }
        } else {
            let sql = format!("{select_cols} WHERE m.chat_jid = ?1 ORDER BY m.ts DESC LIMIT ?2");
            let mut stmt = self.conn.prepare(&sql)?;
            for row in stmt.query_map(params![chat_jid, fetch], row_to_message)? {
                rows_vec.push(row?);
            }
        }
        let has_more = rows_vec.len() > limit;
        if has_more {
            rows_vec.truncate(limit);
        }
        rows_vec.reverse();
        Ok((rows_vec, has_more))
    }

    pub fn search_messages(&self, query: &str, limit: usize) -> Result<Vec<ChatMessage>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = format!("%{q}%");
        let sql = format!(
            "{} WHERE m.body LIKE ?1 OR m.media_name LIKE ?1 ORDER BY m.ts DESC LIMIT ?2",
            message_select_sql()
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let mut out = Vec::new();
        for row in stmt.query_map(params![pattern, limit as i64], row_to_message)? {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn in_transaction<T>(&mut self, f: impl FnOnce(&Archive) -> Result<T>) -> Result<T> {
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        match f(self) {
            Ok(val) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(val)
            }
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    pub fn chat_name(&self, chat_jid: &str) -> String {
        if !chat_jid.ends_with("@g.us")
            && let Some(name) = self.contact_name(chat_jid)
        {
            return name;
        }
        self.conn
            .query_row(
                "SELECT name FROM chats WHERE jid = ?1",
                params![chat_jid],
                |r| r.get::<_, String>(0),
            )
            .optional()
            .ok()
            .flatten()
            .filter(|s| !s.is_empty())
            .or_else(|| self.contact_name(chat_jid))
            .unwrap_or_else(|| crate::model::short_jid(chat_jid))
    }

    /// Seeds lightweight offline demo data for testing UI, keyboard shortcuts, and RAM without login.
    pub fn seed_demo_data(&mut self) -> Result<()> {
        let existing = self.list_chats("", ChatFilter::All, 1)?;
        if !existing.is_empty() {
            return Ok(());
        }
        let now = crate::model::now_unix();
        self.in_transaction(|db| {
            let chats = [
                ("62811100001@s.whatsapp.net", "Budi Santoso", false, true, false, 604_800u32),
                ("120363000099@g.us", "Tim Produk Ringan 🚀", true, false, false, 86_400u32),
                ("62811100002@s.whatsapp.net", "Siti Rahma", false, false, false, 0u32),
                ("62811100003@s.whatsapp.net", "Catatan Pribadi", false, false, true, 0u32),
            ];
            for (jid, name, is_group, pinned, muted, ephemeral_secs) in chats {
                if !is_group {
                    db.upsert_saved_contact(jid, name)?;
                }
                db.upsert_chat(&ChatSummary {
                    jid: jid.to_owned(),
                    name: name.to_owned(),
                    is_group,
                    last_ts: 0,
                    last_preview: String::new(),
                    unread: 0,
                    pinned,
                    archived: false,
                    muted,
                    ephemeral_secs,
                    unread_mentions: 0,
                })?;
            }
            db.upsert_saved_contact("62811100004@s.whatsapp.net", "Andi Pratama")?;
            db.upsert_group_members(
                "120363000099@g.us",
                &[
                    "62811100001@s.whatsapp.net".into(),
                    "62811100002@s.whatsapp.net".into(),
                    "62811100004@s.whatsapp.net".into(),
                ],
            )?;
            let samples = [
                (
                    "demo-1",
                    "62811100001@s.whatsapp.net",
                    "62811100001@s.whatsapp.net",
                    "Budi Santoso",
                    false,
                    now - 86_600,
                    MessageKind::Text,
                    "Halo! *WhatsLite* cepat sekali dibuka di laptop RAM 4GB 🔥\nCoba cek _format teks_, ~coret~, `kode`, dan link https://github.com/oxidezap/whatsapp-rust",
                    None,
                    "👍",
                    None,
                    false,
                    false,
                ),
                (
                    "demo-2",
                    "62811100001@s.whatsapp.net",
                    "me",
                    "Saya",
                    true,
                    now - 180,
                    MessageKind::Text,
                    "Betul, pakai *Win32 + Direct2D* native tanpa Electron. Klik kanan pesan ini untuk _Edit_ atau _Hapus_!",
                    Some(Quote {
                        id: "demo-1".into(),
                        sender: "Budi Santoso".into(),
                        preview: "Halo! WhatsLite cepat sekali dibuka...".into(),
                    }),
                    "❤️",
                    None,
                    false,
                    false,
                ),
                (
                    "demo-3",
                    "62811100001@s.whatsapp.net",
                    "62811100001@s.whatsapp.net",
                    "Budi Santoso",
                    false,
                    now - 120,
                    MessageKind::Document,
                    "Laporan benchmark performa Q4",
                    None,
                    "",
                    Some(MediaMeta {
                        file_name: Some("benchmark-whatslite.pdf".into()),
                        mime: Some("application/pdf".into()),
                        size: Some(245_760),
                        local_path: None,
                        thumb_path: None,
                        has_download_key: false,
                    }),
                    false,
                    false,
                ),
                (
                    "demo-sticker",
                    "62811100001@s.whatsapp.net",
                    "62811100001@s.whatsapp.net",
                    "Budi Santoso",
                    false,
                    now - 80,
                    MessageKind::Sticker,
                    "",
                    None,
                    "",
                    Some(MediaMeta {
                        file_name: Some("stiker-demo.png".into()),
                        mime: Some("image/png".into()),
                        size: Some(8_192),
                        local_path: None,
                        thumb_path: None,
                        has_download_key: false,
                    }),
                    false,
                    false,
                ),
                (
                    "demo-vo",
                    "62811100001@s.whatsapp.net",
                    "62811100001@s.whatsapp.net",
                    "Budi Santoso",
                    false,
                    now - 45,
                    MessageKind::Image,
                    "",
                    None,
                    "",
                    Some(MediaMeta {
                        file_name: None,
                        mime: Some("image/jpeg".into()),
                        size: Some(64_000),
                        local_path: None,
                        thumb_path: None,
                        has_download_key: false,
                    }),
                    true,
                    false,
                ),
                (
                    "demo-4",
                    "120363000099@g.us",
                    "62811100002@s.whatsapp.net",
                    "Siti Rahma",
                    false,
                    now - 240,
                    MessageKind::Text,
                    "Halo @Saya! Cek rilis terbaru di https://github.com/JubanDewan/WhatsLite — ketik `@` untuk tag anggota grup!",
                    None,
                    "",
                    None,
                    false,
                    true,
                ),
                (
                    "demo-5",
                    "62811100002@s.whatsapp.net",
                    "62811100002@s.whatsapp.net",
                    "Siti Rahma",
                    false,
                    now - 580,
                    MessageKind::Image,
                    "Desain baru sudah final — klik foto untuk membuka di Windows Photos.",
                    None,
                    "",
                    Some(MediaMeta {
                        file_name: Some("ui-wireframe.png".into()),
                        mime: Some("image/png".into()),
                        size: Some(128_000),
                        local_path: None,
                        thumb_path: None,
                        has_download_key: false,
                    }),
                    false,
                    false,
                ),
                (
                    "demo-6",
                    "62811100003@s.whatsapp.net",
                    "me",
                    "Saya",
                    true,
                    now - 900,
                    MessageKind::Text,
                    "Mode offline-first: semua arsip tersimpan di SQLite lokal dan terbuka instan.",
                    None,
                    "",
                    None,
                    false,
                    false,
                ),
            ];
            for (
                id,
                chat,
                sender,
                sname,
                from_me,
                ts,
                kind,
                body,
                quote,
                react,
                media,
                view_once,
                mentions_me,
            ) in samples
            {
                let status = if id == "demo-2" {
                    MessageStatus::Read
                } else if from_me {
                    MessageStatus::Delivered
                } else {
                    MessageStatus::Sent
                };
                db.upsert_message(
                    &ChatMessage {
                        id: id.into(),
                        chat_jid: chat.into(),
                        sender_jid: sender.into(),
                        sender_name: sname.into(),
                        from_me,
                        ts,
                        kind,
                        body: body.into(),
                        quote,
                        reactions: react.into(),
                        media,
                        status,
                        edited: false,
                        deleted: false,
                        view_once,
                        mentions_me,
                    },
                    None,
                    !from_me && chat == "120363000099@g.us",
                )?;
            }
            Ok(())
        })
    }
}

fn message_select_sql() -> &'static str {
    "SELECT m.id, m.chat_jid, COALESCE(lm.pn, m.sender_jid),
            CASE
                WHEN m.from_me = 1 THEN 'Saya'
                WHEN COALESCE(NULLIF(c_res.saved_name, ''), NULLIF(c_raw.saved_name, '')) IS NOT NULL
                    THEN COALESCE(NULLIF(c_res.saved_name, ''), NULLIF(c_raw.saved_name, ''))
                WHEN COALESCE(NULLIF(c_res.push_name, ''), NULLIF(c_raw.push_name, '')) IS NOT NULL
                    THEN COALESCE(NULLIF(c_res.push_name, ''), NULLIF(c_raw.push_name, ''))
                WHEN m.chat_jid LIKE '%@g.us' AND m.sender_jid = m.chat_jid THEN 'Anggota'
                ELSE m.sender_name
            END,
            m.from_me, m.ts, m.kind,
            m.body, m.quote_id, m.quote_sender, m.quote_text, m.reactions,
            m.media_name, m.media_mime, m.media_size, m.media_path, m.thumb_path,
            m.status, m.edited, m.deleted,
            EXISTS(SELECT 1 FROM media_raw r WHERE r.chat_jid = m.chat_jid AND r.msg_id = m.id),
            m.view_once, m.mentions_me
     FROM messages m
     LEFT JOIN lid_map lm ON lm.lid = m.sender_jid
     LEFT JOIN contacts c_res ON c_res.jid = lm.pn
     LEFT JOIN contacts c_raw ON c_raw.jid = m.sender_jid"
}

fn message_preview(msg: &ChatMessage) -> String {
    if msg.deleted {
        return "Pesan ini telah dihapus".into();
    }
    if msg.view_once {
        return format!("① {} sekali lihat", msg.kind.label());
    }
    if msg.kind == MessageKind::Sticker {
        return "[Stiker]".into();
    }
    let text = if !msg.body.is_empty() {
        msg.body.as_str()
    } else if let Some(media) = &msg.media {
        media
            .file_name
            .as_deref()
            .unwrap_or_else(|| msg.kind.label())
    } else {
        msg.kind.label()
    };
    let clean: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = clean.chars().take(64).collect();
    if clean.chars().count() > 64 {
        out.push('…');
    }
    if msg.kind != MessageKind::Text && !msg.body.is_empty() {
        format!("[{}] {out}", msg.kind.label())
    } else {
        out
    }
}

fn row_to_chat(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatSummary> {
    Ok(ChatSummary {
        jid: row.get(0)?,
        name: row.get(1)?,
        is_group: row.get::<_, i32>(2)? != 0,
        last_ts: row.get(3)?,
        last_preview: row.get(4)?,
        unread: row.get::<_, u32>(5)?,
        pinned: row.get::<_, i32>(6)? != 0,
        archived: row.get::<_, i32>(7)? != 0,
        muted: row.get::<_, i32>(8)? != 0,
        ephemeral_secs: row.get::<_, u32>(9)?,
        unread_mentions: row.get::<_, u32>(10)?,
    })
}

fn row_to_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChatMessage> {
    let kind = MessageKind::from_u8(row.get::<_, u8>(6)?);
    let quote = match row.get::<_, Option<String>>(8)? {
        Some(id) => Some(Quote {
            id,
            sender: row.get::<_, Option<String>>(9)?.unwrap_or_default(),
            preview: row.get::<_, Option<String>>(10)?.unwrap_or_default(),
        }),
        None => None,
    };
    let media_name: Option<String> = row.get(12)?;
    let media_mime: Option<String> = row.get(13)?;
    let media_size: Option<i64> = row.get(14)?;
    let media_path: Option<String> = row.get(15)?;
    let thumb_path: Option<String> = row.get(16)?;
    let status = MessageStatus::from_u8(row.get::<_, u8>(17)?);
    let edited: bool = row.get::<_, i32>(18)? != 0;
    let deleted: bool = row.get::<_, i32>(19)? != 0;
    let has_key: bool = row.get::<_, i32>(20)? != 0;
    let view_once: bool = row.get::<_, i32>(21)? != 0;
    let mentions_me: bool = row.get::<_, i32>(22)? != 0;
    let media = if !deleted
        && (kind != MessageKind::Text
            || media_name.is_some()
            || media_path.is_some()
            || thumb_path.is_some()
            || has_key)
    {
        Some(MediaMeta {
            file_name: media_name,
            mime: media_mime,
            size: media_size.and_then(|s| u64::try_from(s).ok()),
            local_path: media_path.map(PathBuf::from),
            thumb_path: thumb_path.map(PathBuf::from),
            has_download_key: has_key,
        })
    } else {
        None
    };

    Ok(ChatMessage {
        id: row.get(0)?,
        chat_jid: row.get(1)?,
        sender_jid: row.get(2)?,
        sender_name: row.get(3)?,
        from_me: row.get::<_, i32>(4)? != 0,
        ts: row.get(5)?,
        kind,
        body: row.get(7)?,
        quote,
        reactions: row.get(11)?,
        media,
        status,
        edited,
        deleted,
        view_once,
        mentions_me,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_pagination_and_search_work_offline() {
        let mut db = Archive::open_in_memory().unwrap();
        let chat = "628123@s.whatsapp.net";
        db.in_transaction(|a| {
            for i in 1..=65i64 {
                a.upsert_message(
                    &ChatMessage {
                        id: format!("m-{i}"),
                        chat_jid: chat.into(),
                        sender_jid: chat.into(),
                        sender_name: "Alice".into(),
                        from_me: i % 2 == 0,
                        ts: 1_000 + i,
                        kind: MessageKind::Text,
                        body: if i == 42 {
                            "Catatan penting jadwal rilis".into()
                        } else {
                            format!("Pesan nomor {i}")
                        },
                        quote: None,
                        reactions: String::new(),
                        media: None,
                        status: MessageStatus::Sent,
                        edited: false,
                        deleted: false,
                        view_once: false,
                        mentions_me: false,
                    },
                    None,
                    i % 2 != 0,
                )?;
            }
            Ok(())
        })
        .unwrap();

        let (page1, has_more1) = db.load_messages(chat, None, 40).unwrap();
        assert_eq!(page1.len(), 40);
        assert!(has_more1);
        assert_eq!(page1.first().unwrap().ts, 1026);
        assert_eq!(page1.last().unwrap().ts, 1065);

        let (page2, has_more2) = db
            .load_messages(chat, Some(page1.first().unwrap().ts), 40)
            .unwrap();
        assert_eq!(page2.len(), 25);
        assert!(!has_more2);
        assert_eq!(page2.first().unwrap().ts, 1001);

        let hits = db.search_messages("jadwal rilis", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "m-42");

        db.mark_chat_read(chat).unwrap();
        let chats = db.list_chats("", ChatFilter::All, 10).unwrap();
        assert_eq!(chats[0].unread, 0);
    }

    #[test]
    fn saved_contact_name_always_wins_over_push_name_and_resolves_lid() {
        let db = Archive::open_in_memory().unwrap();
        let group = "120363444444@g.us";
        let pn = "628111222333@s.whatsapp.net";
        let lid = "998877@lid";

        // Push name arrives first, then saved phone contact arrives later
        db.upsert_push_name(pn, "Raka Push").unwrap();
        db.upsert_chat(&ChatSummary {
            jid: pn.into(),
            name: "Raka Push".into(),
            is_group: false,
            last_ts: 100,
            last_preview: "hi".into(),
            unread: 0,
            pinned: false,
            archived: false,
            muted: false,
            ephemeral_secs: 0,
            unread_mentions: 0,
        })
        .unwrap();
        db.upsert_saved_contact(pn, "Mas Raka Kantor").unwrap();
        // A later push name update must NOT overwrite the phone's saved contact name
        db.upsert_push_name(pn, "Raka New Push").unwrap();
        db.upsert_lid_pair(lid, pn).unwrap();

        let chats = db.list_chats("", ChatFilter::All, 10).unwrap();
        assert_eq!(chats[0].name, "Mas Raka Kantor");

        // Legacy group row with group JID as sender + LID row in group
        db.upsert_message(
            &ChatMessage {
                id: "g1".into(),
                chat_jid: group.into(),
                sender_jid: group.into(),
                sender_name: "+120363444444".into(),
                from_me: false,
                ts: 100,
                kind: MessageKind::Text,
                body: "pesan lama".into(),
                quote: None,
                reactions: String::new(),
                media: None,
                status: MessageStatus::Sent,
                edited: false,
                deleted: false,
                view_once: false,
                mentions_me: false,
            },
            None,
            false,
        )
        .unwrap();
        db.upsert_message(
            &ChatMessage {
                id: "g2".into(),
                chat_jid: group.into(),
                sender_jid: lid.into(),
                sender_name: "+998877".into(),
                from_me: false,
                ts: 101,
                kind: MessageKind::Text,
                body: "halo grup".into(),
                quote: None,
                reactions: String::new(),
                media: None,
                status: MessageStatus::Sent,
                edited: false,
                deleted: false,
                view_once: false,
                mentions_me: false,
            },
            None,
            false,
        )
        .unwrap();

        let (msgs, _) = db.load_messages(group, None, 10).unwrap();
        assert_eq!(msgs[0].sender_name, "Anggota");
        assert_eq!(msgs[1].sender_name, "Mas Raka Kantor");
        assert_eq!(msgs[1].sender_jid, pn);
    }

    #[test]
    fn edit_revoke_delete_and_monotonic_status_updates_work() {
        let db = Archive::open_in_memory().unwrap();
        let chat = "628999@s.whatsapp.net";
        for (id, ts, body) in [("m1", 100, "awal"), ("m2", 200, "kedua")] {
            db.upsert_message(
                &ChatMessage {
                    id: id.into(),
                    chat_jid: chat.into(),
                    sender_jid: "me".into(),
                    sender_name: "Saya".into(),
                    from_me: true,
                    ts,
                    kind: MessageKind::Text,
                    body: body.into(),
                    quote: None,
                    reactions: String::new(),
                    media: None,
                    status: MessageStatus::Pending,
                    edited: false,
                    deleted: false,
                    view_once: false,
                    mentions_me: false,
                },
                None,
                false,
            )
            .unwrap();
        }

        // Status advances monotonically: Pending -> Delivered -> Read; Sent cannot downgrade Read.
        assert_eq!(
            db.update_message_status(chat, &["m1".into()], MessageStatus::Delivered)
                .unwrap(),
            vec!["m1"]
        );
        assert_eq!(
            db.update_message_status(chat, &["m1".into()], MessageStatus::Read)
                .unwrap(),
            vec!["m1"]
        );
        assert!(
            db.update_message_status(chat, &["m1".into()], MessageStatus::Sent)
                .unwrap()
                .is_empty()
        );

        // Edit updates body, sets edited flag, and updates chat preview.
        assert!(db.edit_message(chat, "m2", "sudah diedit").unwrap());
        let chats = db.list_chats("", ChatFilter::All, 10).unwrap();
        assert_eq!(chats[0].last_preview, "sudah diedit");

        // Revoke marks tombstone and clears body.
        assert!(db.revoke_message(chat, "m2").unwrap());
        let (msgs, _) = db.load_messages(chat, None, 10).unwrap();
        assert_eq!(msgs[0].status, MessageStatus::Read);
        assert!(msgs[1].deleted);
        assert!(msgs[1].body.is_empty());

        // Delete for me removes row and falls back chat preview to m1.
        assert!(db.delete_message_local(chat, "m2").unwrap());
        let (msgs2, _) = db.load_messages(chat, None, 10).unwrap();
        assert_eq!(msgs2.len(), 1);
        assert_eq!(msgs2[0].id, "m1");
        let chats2 = db.list_chats("", ChatFilter::All, 10).unwrap();
        assert_eq!(chats2[0].last_preview, "awal");
    }

    #[test]
    fn pin_archive_mute_filters_and_appearance_persist() {
        let db = Archive::open_in_memory().unwrap();
        for (jid, name, is_group, ts) in [
            ("1@s.whatsapp.net", "Satu", false, 100),
            ("2@g.us", "Grup Dua", true, 200),
            ("3@s.whatsapp.net", "Tiga", false, 300),
        ] {
            db.upsert_chat(&ChatSummary {
                jid: jid.into(),
                name: name.into(),
                is_group,
                last_ts: ts,
                last_preview: "halo".into(),
                unread: if jid.starts_with('1') { 2 } else { 0 },
                pinned: false,
                archived: false,
                muted: false,
                ephemeral_secs: 0,
                unread_mentions: 0,
            })
            .unwrap();
        }
        // Pin chat 1 -> must sort ahead of newer chat 3.
        db.set_chat_pin("1@s.whatsapp.net", true).unwrap();
        // Archive chat 3 -> must leave All and appear only under Archived.
        db.set_chat_archive("3@s.whatsapp.net", true).unwrap();
        db.set_chat_mute("2@g.us", true).unwrap();

        let all = db.list_chats("", ChatFilter::All, 10).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].jid, "1@s.whatsapp.net");
        assert!(all[0].pinned);
        assert!(db.is_chat_muted("2@g.us"));

        let unread = db.list_chats("", ChatFilter::Unread, 10).unwrap();
        assert_eq!(unread.len(), 1);
        let groups = db.list_chats("", ChatFilter::Groups, 10).unwrap();
        assert_eq!(groups.len(), 1);
        let archived = db.list_chats("", ChatFilter::Archived, 10).unwrap();
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].jid, "3@s.whatsapp.net");

        let cfg = AppearanceConfig {
            theme_mode: ThemeMode::Oled,
            accent_rgb: Some(0x2B7DE9),
            wallpaper_kind: WallpaperKind::Pattern,
            wallpaper_path: None,
            wallpaper_dim: 60,
            font_zoom: 115,
        };
        db.save_appearance(&cfg).unwrap();
        assert_eq!(db.load_appearance(), cfg);
    }

    #[test]
    fn gallery_ephemeral_view_once_and_group_mentions_work() {
        let mut db = Archive::open_in_memory().unwrap();
        db.seed_demo_data().unwrap();

        let chats = db.list_chats("", ChatFilter::All, 20).unwrap();
        let budi = chats
            .iter()
            .find(|c| c.jid == "62811100001@s.whatsapp.net")
            .unwrap();
        assert_eq!(budi.ephemeral_secs, 604_800);

        let group = chats
            .iter()
            .find(|c| c.jid == "120363000099@g.us")
            .unwrap();
        assert_eq!(group.unread_mentions, 1);

        // View-once photo in Budi's chat must NOT leak into the Media gallery!
        let budi_media = db
            .list_gallery_items("62811100001@s.whatsapp.net", GalleryTab::Media, 50)
            .unwrap();
        assert!(budi_media.is_empty());

        let budi_docs = db
            .list_gallery_items("62811100001@s.whatsapp.net", GalleryTab::Docs, 50)
            .unwrap();
        assert_eq!(budi_docs.len(), 1);
        assert_eq!(budi_docs[0].title, "benchmark-whatslite.pdf");

        let budi_links = db
            .list_gallery_items("62811100001@s.whatsapp.net", GalleryTab::Links, 50)
            .unwrap();
        assert_eq!(budi_links.len(), 1);
        assert!(budi_links[0].url.as_deref().unwrap().contains("whatsapp-rust"));

        let members = db
            .list_group_members("120363000099@g.us", "me@s.whatsapp.net")
            .unwrap();
        assert_eq!(members.len(), 3);
        assert_eq!(members[0].display_name, "Andi Pratama");

        // Opening/reading the group clears unread_mentions badge.
        db.mark_chat_read("120363000099@g.us").unwrap();
        let after = db.list_chats("", ChatFilter::All, 20).unwrap();
        assert_eq!(
            after
                .iter()
                .find(|c| c.jid == "120363000099@g.us")
                .unwrap()
                .unread_mentions,
            0
        );
    }
}
