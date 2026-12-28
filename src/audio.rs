//! Ultra-lightweight inline voice note player:
//! - Pure-Rust Ogg/Opus decoding (`ogg` + `mousiki`, 0 C/C++ libs, 0 external DLLs)
//! - Native Windows `winmm.dll` (`waveOut`) playback on a transient thread
//! - Live `1x / 1.5x / 2x` pitch-preserving overlap-add playback speed
//! - Zero background threads, 0% CPU, and 0 KB PCM retained in RAM when paused/stopped

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mousiki::c_style_api::opus_decoder::{OpusDecoder, opus_decode, opus_decoder_create};
use mousiki::c_style_api::opus_encoder::{opus_encode, opus_encoder_create};

use crate::model::{NotifSoundKind, VoicePlaybackState};

const SAMPLE_RATE: u32 = 48_000;
const MAX_AUDIO_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Cap decoded mono 48 kHz PCM to 10 minutes (~57 MB worst case, typical 30s voice note ~2.8 MB).
const MAX_DECODED_SAMPLES: usize = 48_000 * 60 * 10;

pub struct DecodedAudio {
    pub sample_rate: u32,
    pub samples: Vec<i16>,
}

impl DecodedAudio {
    pub fn duration_ms(&self) -> u32 {
        if self.sample_rate == 0 {
            return 0;
        }
        ((self.samples.len() as u64 * 1000) / self.sample_rate as u64) as u32
    }
}

/// Decodes a WhatsApp `.ogg` / `.opus` voice note (or standard 16-bit PCM `.wav`) into mono `i16` PCM.
pub fn decode_audio_file(path: &Path) -> Result<DecodedAudio, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("Gagal membaca file audio: {e}"))?;
    if meta.len() == 0 {
        return Err("File audio kosong.".into());
    }
    if meta.len() > MAX_AUDIO_FILE_BYTES {
        return Err("Ukuran pesan suara melebihi batas 16 MB.".into());
    }
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
    {
        return decode_wav_pcm(path);
    }
    decode_ogg_opus(path)
}

fn decode_ogg_opus(path: &Path) -> Result<DecodedAudio, String> {
    let file = File::open(path).map_err(|e| format!("Gagal membuka pesan suara: {e}"))?;
    let mut reader = ogg::reading::PacketReader::new(BufReader::new(file));

    let mut channels: usize = 1;
    let mut pre_skip: usize = 0;
    let mut decoder: Option<OpusDecoder<'static>> = None;
    let mut samples: Vec<i16> = Vec::new();
    // Max Opus frame size at 48 kHz is 120 ms = 5760 samples per channel (stereo = 11520).
    let mut frame_buf = vec![0i16; 5760 * 2];

    loop {
        let pkt = match reader.read_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(err) => {
                if !samples.is_empty() {
                    break;
                }
                return Err(format!("Format Ogg/Opus tidak valid: {err}"));
            }
        };
        let data = pkt.data.as_slice();
        if data.is_empty() {
            continue;
        }
        if data.starts_with(b"OpusHead") && data.len() >= 19 {
            channels = usize::from(data[9]).clamp(1, 2);
            pre_skip = u16::from_le_bytes([data[10], data[11]]) as usize;
            decoder = Some(
                opus_decoder_create(SAMPLE_RATE as i32, channels as i32)
                    .map_err(|e| format!("Gagal inisialisasi decoder Opus: {e:?}"))?,
            );
            continue;
        }
        if data.starts_with(b"OpusTags") {
            continue;
        }
        let dec = match decoder.as_mut() {
            Some(d) => d,
            None => {
                decoder = Some(
                    opus_decoder_create(SAMPLE_RATE as i32, 1)
                        .map_err(|e| format!("Gagal inisialisasi decoder Opus: {e:?}"))?,
                );
                decoder.as_mut().unwrap()
            }
        };
        let decoded_per_ch = match opus_decode(
            dec,
            Some(data),
            data.len(),
            &mut frame_buf,
            5760,
            false,
        ) {
            Ok(n) => n,
            Err(_) => continue,
        };
        if channels == 1 {
            samples.extend_from_slice(&frame_buf[..decoded_per_ch]);
        } else {
            for i in 0..decoded_per_ch {
                let l = i32::from(frame_buf[i * 2]);
                let r = i32::from(frame_buf[i * 2 + 1]);
                samples.push(((l + r) / 2) as i16);
            }
        }
        if samples.len() >= MAX_DECODED_SAMPLES {
            samples.truncate(MAX_DECODED_SAMPLES);
            break;
        }
    }

    if pre_skip > 0 && pre_skip < samples.len() {
        samples.drain(..pre_skip);
    }
    if samples.is_empty() {
        return Err("Tidak ada frame audio Opus yang dapat diputar.".into());
    }
    Ok(DecodedAudio {
        sample_rate: SAMPLE_RATE,
        samples,
    })
}

fn decode_wav_pcm(path: &Path) -> Result<DecodedAudio, String> {
    let raw = std::fs::read(path).map_err(|e| format!("Gagal membaca WAV: {e}"))?;
    if raw.len() < 44 || &raw[0..4] != b"RIFF" || &raw[8..12] != b"WAVE" {
        return Err("Header WAV tidak valid.".into());
    }
    let mut pos = 12usize;
    let mut sr = 48_000u32;
    let mut ch = 1u16;
    let mut bps = 16u16;
    let mut data_slice: Option<&[u8]> = None;
    while pos + 8 <= raw.len() {
        let id = &raw[pos..pos + 4];
        let sz = u32::from_le_bytes([raw[pos + 4], raw[pos + 5], raw[pos + 6], raw[pos + 7]]) as usize;
        pos += 8;
        if pos + sz > raw.len() {
            break;
        }
        if id == b"fmt " && sz >= 16 {
            let fmt = u16::from_le_bytes([raw[pos], raw[pos + 1]]);
            if fmt != 1 {
                return Err("Hanya WAV PCM 16-bit yang didukung.".into());
            }
            ch = u16::from_le_bytes([raw[pos + 2], raw[pos + 3]]).clamp(1, 2);
            sr = u32::from_le_bytes([raw[pos + 4], raw[pos + 5], raw[pos + 6], raw[pos + 7]]);
            bps = u16::from_le_bytes([raw[pos + 14], raw[pos + 15]]);
        } else if id == b"data" {
            data_slice = Some(&raw[pos..pos + sz]);
            break;
        }
        pos += sz + (sz & 1);
    }
    if bps != 16 {
        return Err("Hanya WAV 16-bit yang didukung.".into());
    }
    let bytes = data_slice.ok_or_else(|| "Data PCM WAV tidak ditemukan.".to_owned())?;
    let frame_bytes = (ch as usize) * 2;
    let count = (bytes.len() / frame_bytes).min(MAX_DECODED_SAMPLES);
    let mut samples = Vec::with_capacity(count);
    for i in 0..count {
        let base = i * frame_bytes;
        let s0 = i16::from_le_bytes([bytes[base], bytes[base + 1]]);
        if ch == 1 {
            samples.push(s0);
        } else {
            let s1 = i16::from_le_bytes([bytes[base + 2], bytes[base + 3]]);
            samples.push(((i32::from(s0) + i32::from(s1)) / 2) as i16);
        }
    }
    Ok(DecodedAudio {
        sample_rate: sr.clamp(8_000, 96_000),
        samples,
    })
}

/// Synthesizes a short 2.4s gentle musical chime `.ogg` (Opus) file for `--demo` voice playback
/// using pure-Rust `mousiki` + `ogg`, proving the full decode & playback stack offline.
pub fn ensure_demo_voice_ogg(data_dir: &Path) -> Option<PathBuf> {
    let path = data_dir.join("demo-voice.ogg");
    if path.is_file() {
        return Some(path);
    }
    std::fs::create_dir_all(data_dir).ok()?;
    write_test_opus_ogg(&path, 2_400).ok()?;
    Some(path)
}

pub fn write_test_opus_ogg(path: &Path, duration_ms: u32) -> Result<(), String> {
    const OPUS_APP_AUDIO: i32 = 2049;
    let mut enc = opus_encoder_create(SAMPLE_RATE as i32, 1, OPUS_APP_AUDIO)
        .map_err(|e| format!("opus encoder init: {e:?}"))?;
    let file = File::create(path).map_err(|e| e.to_string())?;
    let mut writer = ogg::writing::PacketWriter::new(file);
    let serial = 0x574C_0001u32;

    // 1. OpusHead (19 bytes, mono, 48 kHz, pre_skip = 312)
    let mut head = Vec::with_capacity(19);
    head.extend_from_slice(b"OpusHead");
    head.push(1); // version
    head.push(1); // channels
    head.extend_from_slice(&312u16.to_le_bytes()); // pre_skip
    head.extend_from_slice(&SAMPLE_RATE.to_le_bytes()); // original sample rate
    head.extend_from_slice(&0i16.to_le_bytes()); // output gain
    head.push(0); // mapping family
    writer
        .write_packet(
            head,
            serial,
            ogg::writing::PacketWriteEndInfo::EndPage,
            0,
        )
        .map_err(|e| e.to_string())?;

    // 2. OpusTags
    let vendor = b"WhatsLite";
    let mut tags = Vec::new();
    tags.extend_from_slice(b"OpusTags");
    tags.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    tags.extend_from_slice(vendor);
    tags.extend_from_slice(&0u32.to_le_bytes());
    writer
        .write_packet(
            tags,
            serial,
            ogg::writing::PacketWriteEndInfo::EndPage,
            0,
        )
        .map_err(|e| e.to_string())?;

    // 3. 20 ms Opus frames (960 samples @ 48 kHz) of a gentle three-note chime
    let frame_size = 960usize;
    let total_frames = ((duration_ms as usize) / 20).max(5);
    let mut pcm = vec![0i16; frame_size];
    let mut out_pkt = vec![0u8; 4000];
    let mut granule: u64 = 0;

    for f in 0..total_frames {
        let note_hz = match (f * 3) / total_frames {
            0 => 523.25f32, // C5
            1 => 659.25f32, // E5
            _ => 783.99f32, // G5
        };
        for (i, sample) in pcm.iter_mut().enumerate() {
            let global_idx = f * frame_size + i;
            let t = global_idx as f32 / SAMPLE_RATE as f32;
            let local_frac = (i as f32) / (frame_size as f32);
            let env = if f + 2 >= total_frames {
                (1.0 - local_frac).max(0.0) * 0.25
            } else {
                0.22
            };
            let s = (2.0 * std::f32::consts::PI * note_hz * t).sin() * env * 24_000.0;
            *sample = s as i16;
        }
        let n = opus_encode(&mut enc, &pcm, frame_size, &mut out_pkt)
            .map_err(|e| format!("opus encode: {e:?}"))?;
        granule += frame_size as u64;
        let end_info = if f + 1 == total_frames {
            ogg::writing::PacketWriteEndInfo::EndStream
        } else {
            ogg::writing::PacketWriteEndInfo::NormalPacket
        };
        writer
            .write_packet(out_pkt[..n].to_vec(), serial, end_info, granule)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Generates one pitch-preserving OLA output chunk from `samples` starting at `*cursor`,
/// advancing `*cursor` faster when `speed_x10 > 10` (`15` = 1.5x, `20` = 2.0x).
fn fill_ola_chunk(samples: &[i16], cursor: &mut usize, speed_x10: u8, out: &mut Vec<i16>) {
    out.clear();
    let sr_chunk = 1920usize; // 40 ms @ 48 kHz
    if *cursor >= samples.len() {
        return;
    }
    if speed_x10 <= 10 {
        let end = (*cursor + sr_chunk).min(samples.len());
        out.extend_from_slice(&samples[*cursor..end]);
        *cursor = end;
        return;
    }

    // Pitch-preserving overlap-add in 24 ms windows with 6 ms crossfade.
    let win = 1152usize;
    let overlap = 288usize;
    let syn_hop = win - overlap; // 864 output samples per window
    let ana_hop = (syn_hop * usize::from(speed_x10)) / 10;

    while out.len() < sr_chunk && *cursor < samples.len() {
        let start = *cursor;
        let avail = (samples.len() - start).min(win);
        if avail <= overlap {
            out.extend_from_slice(&samples[start..]);
            *cursor = samples.len();
            break;
        }
        if out.len() >= overlap {
            let base = out.len() - overlap;
            for k in 0..overlap {
                let w = k as f32 / overlap as f32;
                let mixed = out[base + k] as f32 * (1.0 - w) + samples[start + k] as f32 * w;
                out[base + k] = mixed.round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
            }
            out.extend_from_slice(&samples[start + overlap..start + avail]);
        } else {
            out.extend_from_slice(&samples[start..start + avail]);
        }
        *cursor = start.saturating_add(ana_hop);
    }
}

/// Zero-idle-overhead inline voice player owned by the UI thread.
pub struct VoicePlayer {
    active_key: Option<(String, String)>,
    stop_flag: Arc<AtomicBool>,
    playing: Arc<AtomicBool>,
    pos_ms: Arc<AtomicU32>,
    total_ms: Arc<AtomicU32>,
    speed_x10: Arc<AtomicU8>,
    thread: Option<JoinHandle<()>>,
}

impl Default for VoicePlayer {
    fn default() -> Self {
        Self {
            active_key: None,
            stop_flag: Arc::new(AtomicBool::new(false)),
            playing: Arc::new(AtomicBool::new(false)),
            pos_ms: Arc::new(AtomicU32::new(0)),
            total_ms: Arc::new(AtomicU32::new(0)),
            speed_x10: Arc::new(AtomicU8::new(10)),
            thread: None,
        }
    }
}

impl VoicePlayer {
    pub fn speed_x10(&self) -> u8 {
        self.speed_x10.load(Ordering::Relaxed)
    }

    pub fn cycle_speed(&self) -> u8 {
        let next = match self.speed_x10.load(Ordering::Relaxed) {
            10 => 15,
            15 => 20,
            _ => 10,
        };
        self.speed_x10.store(next, Ordering::Relaxed);
        next
    }

    pub fn is_playing(&self, chat_jid: &str, msg_id: &str) -> bool {
        self.playing.load(Ordering::Relaxed)
            && self
                .active_key
                .as_ref()
                .is_some_and(|(c, m)| c == chat_jid && m == msg_id)
    }

    pub fn state(&self) -> Option<VoicePlaybackState> {
        let (chat_jid, msg_id) = self.active_key.as_ref()?;
        let playing = self.playing.load(Ordering::Relaxed);
        if !playing {
            return None;
        }
        Some(VoicePlaybackState {
            chat_jid: chat_jid.clone(),
            msg_id: msg_id.clone(),
            playing,
            pos_ms: self.pos_ms.load(Ordering::Relaxed),
            total_ms: self.total_ms.load(Ordering::Relaxed),
            speed_x10: self.speed_x10.load(Ordering::Relaxed),
        })
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
        self.playing.store(false, Ordering::SeqCst);
        self.pos_ms.store(0, Ordering::Relaxed);
        self.active_key = None;
    }

    pub fn play(
        &mut self,
        chat_jid: String,
        msg_id: String,
        path: PathBuf,
        on_update: Arc<dyn Fn() + Send + Sync>,
        on_error: Arc<dyn Fn(String) + Send + Sync>,
    ) {
        self.stop();
        self.stop_flag.store(false, Ordering::SeqCst);
        self.playing.store(true, Ordering::SeqCst);
        self.pos_ms.store(0, Ordering::Relaxed);
        self.total_ms.store(0, Ordering::Relaxed);
        self.active_key = Some((chat_jid, msg_id));

        let stop_flag = Arc::clone(&self.stop_flag);
        let playing = Arc::clone(&self.playing);
        let pos_ms = Arc::clone(&self.pos_ms);
        let total_ms = Arc::clone(&self.total_ms);
        let speed_x10 = Arc::clone(&self.speed_x10);

        self.thread = std::thread::Builder::new()
            .name("whatslite-voice".into())
            .spawn(move || {
                match decode_audio_file(&path) {
                    Ok(decoded) => {
                        total_ms.store(decoded.duration_ms(), Ordering::Relaxed);
                        on_update();
                        #[cfg(windows)]
                        {
                            if let Err(err) = play_pcm_windows(
                                &decoded,
                                &stop_flag,
                                &pos_ms,
                                &speed_x10,
                                &on_update,
                            ) {
                                on_error(err);
                            }
                        }
                        #[cfg(not(windows))]
                        {
                            let _ = (&decoded, &stop_flag, &pos_ms, &speed_x10, &on_error);
                        }
                        // `decoded` PCM buffer drops immediately here -> 0 KB retained RAM!
                    }
                    Err(err) => {
                        on_error(err);
                    }
                }
                playing.store(false, Ordering::SeqCst);
                pos_ms.store(0, Ordering::Relaxed);
                on_update();
            })
            .ok();
    }
}

impl Drop for VoicePlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(windows)]
fn play_pcm_windows(
    audio: &DecodedAudio,
    stop_flag: &AtomicBool,
    pos_ms: &AtomicU32,
    speed_x10: &AtomicU8,
    on_update: &Arc<dyn Fn() + Send + Sync>,
) -> Result<(), String> {
    use windows_sys::Win32::Media::Audio::{
        CALLBACK_NULL, HWAVEOUT, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE,
        waveOutClose, waveOutOpen, waveOutPrepareHeader, waveOutReset, waveOutUnprepareHeader,
        waveOutWrite,
    };

    let wfx = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: 1,
        nSamplesPerSec: audio.sample_rate,
        nAvgBytesPerSec: audio.sample_rate * 2,
        nBlockAlign: 2,
        wBitsPerSample: 16,
        cbSize: 0,
    };

    let mut hwo: HWAVEOUT = std::ptr::null_mut();
    let res = unsafe { waveOutOpen(&mut hwo, WAVE_MAPPER, &wfx, 0, 0, CALLBACK_NULL) };
    if res != 0 || hwo.is_null() {
        return Err(format!("Gagal membuka perangkat audio Windows (kode {res})."));
    }

    let mut bufs: [Vec<i16>; 2] = [Vec::with_capacity(4096), Vec::with_capacity(4096)];
    let mut hdrs: [WAVEHDR; 2] = unsafe { [std::mem::zeroed(), std::mem::zeroed()] };
    let mut in_flight = [false, false];
    let mut cursor = 0usize;
    let mut last_notify = Instant::now();

    let submit_slot = |slot: usize,
                       hwo: HWAVEOUT,
                       bufs: &mut [Vec<i16>; 2],
                       hdrs: &mut [WAVEHDR; 2],
                       in_flight: &mut [bool; 2],
                       cursor: &mut usize|
     -> bool {
        fill_ola_chunk(
            &audio.samples,
            cursor,
            speed_x10.load(Ordering::Relaxed),
            &mut bufs[slot],
        );
        if bufs[slot].is_empty() {
            return false;
        }
        hdrs[slot] = unsafe { std::mem::zeroed() };
        hdrs[slot].lpData = bufs[slot].as_mut_ptr().cast();
        hdrs[slot].dwBufferLength = (bufs[slot].len() * 2) as u32;
        unsafe {
            if waveOutPrepareHeader(hwo, &mut hdrs[slot], size_of::<WAVEHDR>() as u32) != 0 {
                return false;
            }
            if waveOutWrite(hwo, &mut hdrs[slot], size_of::<WAVEHDR>() as u32) != 0 {
                let _ = waveOutUnprepareHeader(hwo, &mut hdrs[slot], size_of::<WAVEHDR>() as u32);
                return false;
            }
        }
        in_flight[slot] = true;
        true
    };

    // Prime double buffers
    for slot in 0..2 {
        if !submit_slot(slot, hwo, &mut bufs, &mut hdrs, &mut in_flight, &mut cursor) {
            break;
        }
    }

    while (in_flight[0] || in_flight[1]) && !stop_flag.load(Ordering::Relaxed) {
        let mut progressed = false;
        for slot in 0..2 {
            if in_flight[slot] && (hdrs[slot].dwFlags & WHDR_DONE) != 0 {
                unsafe {
                    let _ =
                        waveOutUnprepareHeader(hwo, &mut hdrs[slot], size_of::<WAVEHDR>() as u32);
                }
                in_flight[slot] = false;
                progressed = true;
                if cursor < audio.samples.len() && !stop_flag.load(Ordering::Relaxed) {
                    let _ =
                        submit_slot(slot, hwo, &mut bufs, &mut hdrs, &mut in_flight, &mut cursor);
                }
            }
        }
        let cur_ms = ((cursor as u64 * 1000) / audio.sample_rate as u64) as u32;
        pos_ms.store(cur_ms.min(audio.duration_ms()), Ordering::Relaxed);
        if last_notify.elapsed() >= Duration::from_millis(160) {
            last_notify = Instant::now();
            on_update();
        }
        if !progressed {
            std::thread::sleep(Duration::from_millis(12));
        }
    }

    unsafe {
        if stop_flag.load(Ordering::Relaxed) {
            let _ = waveOutReset(hwo);
        }
        for slot in 0..2 {
            if in_flight[slot] {
                let _ = waveOutUnprepareHeader(hwo, &mut hdrs[slot], size_of::<WAVEHDR>() as u32);
            }
        }
        let _ = waveOutClose(hwo);
    }
    Ok(())
}

/// Synthesizes a gentle, warm two-note WhatsLite notification chime (220 ms @ 24 kHz mono PCM,
/// ~10.5 KB transient buffer, 0 KB external audio assets).
pub fn synthesize_soft_chime() -> DecodedAudio {
    const SR: u32 = 24_000;
    const TOTAL_MS: usize = 220;
    let total_samples = (SR as usize * TOTAL_MS) / 1000;
    let note2_start = (SR as usize * 85) / 1000;
    let mut samples = Vec::with_capacity(total_samples);

    for i in 0..total_samples {
        let t = i as f32 / SR as f32;
        let mut s = 0.0f32;

        // First soft tone: F5 (698.46 Hz) + gentle 2nd harmonic
        if i < (SR as usize * 130) / 1000 {
            let env = (i as f32 / 140.0).min(1.0) * (-t * 22.0).exp();
            s += (2.0 * std::f32::consts::PI * 698.46 * t).sin() * 0.72 * env;
            s += (2.0 * std::f32::consts::PI * 1396.91 * t).sin() * 0.16 * env;
        }
        // Second crisp rising tone: A5 (880.0 Hz)
        if i >= note2_start {
            let i2 = i - note2_start;
            let t2 = i2 as f32 / SR as f32;
            let env2 = (i2 as f32 / 140.0).min(1.0) * (-t2 * 19.0).exp();
            s += (2.0 * std::f32::consts::PI * 880.0 * t2).sin() * 0.78 * env2;
            s += (2.0 * std::f32::consts::PI * 1760.0 * t2).sin() * 0.14 * env2;
        }
        samples.push((s * 14_500.0).clamp(i16::MIN as f32, i16::MAX as f32) as i16);
    }
    DecodedAudio {
        sample_rate: SR,
        samples,
    }
}

/// Plays a non-blocking incoming message notification sound according to the user's setting.
/// Keeps 0 KB audio buffers in RAM once playback finishes.
pub fn play_notification_sound(kind: NotifSoundKind, custom_wav: Option<&Path>) {
    match kind {
        NotifSoundKind::Off => {}
        NotifSoundKind::System => {
            #[cfg(windows)]
            {
                use windows_sys::Win32::Media::Audio::{
                    PlaySoundW, SND_ALIAS, SND_ASYNC, SND_NODEFAULT,
                };
                let alias: Vec<u16> = "SystemNotification\0".encode_utf16().collect();
                let played = unsafe {
                    PlaySoundW(
                        alias.as_ptr(),
                        std::ptr::null_mut(),
                        SND_ALIAS | SND_ASYNC | SND_NODEFAULT,
                    ) != 0
                };
                if !played {
                    play_soft_chime_async();
                }
            }
        }
        NotifSoundKind::CustomWav => {
            #[cfg(windows)]
            {
                if let Some(p) = custom_wav
                    && p.is_file()
                    && std::fs::metadata(p).is_ok_and(|m| m.len() > 0 && m.len() <= 2 * 1024 * 1024)
                {
                    use windows_sys::Win32::Media::Audio::{
                        PlaySoundW, SND_ASYNC, SND_FILENAME, SND_NODEFAULT,
                    };
                    let mut wide: Vec<u16> = p.to_string_lossy().encode_utf16().collect();
                    wide.push(0);
                    let played = unsafe {
                        PlaySoundW(
                            wide.as_ptr(),
                            std::ptr::null_mut(),
                            SND_FILENAME | SND_ASYNC | SND_NODEFAULT,
                        ) != 0
                    };
                    if played {
                        return;
                    }
                }
                play_soft_chime_async();
            }
        }
        NotifSoundKind::SoftChime => {
            #[cfg(windows)]
            play_soft_chime_async();
        }
    }
}

#[cfg(windows)]
fn play_soft_chime_async() {
    let _ = std::thread::Builder::new()
        .name("whatslite-chime".into())
        .spawn(|| {
            let chime = synthesize_soft_chime();
            let stop = AtomicBool::new(false);
            let pos = AtomicU32::new(0);
            let speed = AtomicU8::new(10);
            let noop: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
            let _ = play_pcm_windows(&chime, &stop, &pos, &speed, &noop);
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ogg_opus_encode_decode_and_speed_scale_work() {
        let dir = tempfile::tempdir().unwrap();
        let ogg_path = dir.path().join("voice.ogg");
        write_test_opus_ogg(&ogg_path, 400).unwrap();
        let decoded = decode_audio_file(&ogg_path).unwrap();
        assert_eq!(decoded.sample_rate, 48_000);
        assert!(decoded.duration_ms() >= 300 && decoded.duration_ms() <= 500);

        let mut cursor = 0usize;
        let mut out = Vec::new();
        fill_ola_chunk(&decoded.samples, &mut cursor, 20, &mut out);
        assert!(!out.is_empty());
        assert!(cursor > out.len()); // 2.0x advances source cursor faster than output length
    }

    #[test]
    fn soft_chime_synthesizes_clean_bounded_pcm() {
        let chime = synthesize_soft_chime();
        assert_eq!(chime.sample_rate, 24_000);
        assert!(chime.duration_ms() >= 200 && chime.duration_ms() <= 240);
        assert!(chime.samples.iter().any(|&s| s.abs() > 2000));
    }
}
