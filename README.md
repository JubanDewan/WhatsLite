<p align="center">
  <img src="docs/assets/banner.png" alt="WhatsLite — Ultra-Lightweight Native WhatsApp Client for Windows" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Version-1.0.0-00A884?style=flat-square" alt="Version 1.0.0" />
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-1E2630?style=flat-square&logo=windows" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Built%20with-Rust%20%2B%20Win32%20Direct2D-1E2630?style=flat-square&logo=rust" alt="Rust + Win32 Direct2D" />
  <img src="https://img.shields.io/badge/External%20DLLs-0-00A884?style=flat-square" alt="Zero External DLLs" />
  <img src="https://img.shields.io/badge/License-MIT-1E2630?style=flat-square" alt="MIT License" />
</p>

<p align="center">
  <strong>Klien WhatsApp desktop native untuk Windows yang super ringan — tanpa Electron, tanpa WebView2, tanpa telemetri.</strong><br />
  Dirancang agar tetap responsif di laptop spesifikasi rendah (RAM 4 GB) dengan konsumsi memori ~13,6 MB aktif, <strong>mode latar belakang System Tray</strong> (~0,20–1,28 MB Working Set), dan 0% CPU saat idle.
</p>

<p align="center">
  <a href="#tampilan">Tampilan</a> ·
  <a href="#fitur-utama">Fitur Utama</a> ·
  <a href="#performa-terukur">Performa</a> ·
  <a href="#instalasi">Instalasi</a> ·
  <a href="#pintasan-keyboard">Pintasan</a> ·
  <a href="#build-dari-source">Build dari Source</a> ·
  <a href="#arsitektur">Arsitektur</a>
</p>

---

## Tampilan

<p align="center">
  <img src="docs/assets/screenshot-chat.png" alt="Tampilan utama WhatsLite v0.6.0 dengan avatar melingkar di sidebar & header, pemutar voice note inline (1x/1.5x/2x), stiker WebP alpha, kartu View Once, chip bintang, dan tombol picker emoji" width="92%" />
  <br />
  <sub><em>Tampilan utama WhatsLite v0.6.0 (mode demo offline) — <strong>avatar profil melingkar</strong> di sidebar &amp; header, <strong>pemutar Voice Note inline</strong> (<code>▶</code> + kecepatan <code>1x / 1.5x / 2x</code>), <strong>stiker WebP transparan</strong>, kartu <strong>Foto sekali lihat</strong>, chip <strong>Pesan Berbintang (<code>★</code>)</strong>, tombol <strong>Picker Emoji &amp; Stiker (<code>☺</code>)</strong>, dan menu <strong>Setting</strong> terpusat.</em></sub>
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-censor.png" alt="Sensor cepat screenshot sebelum kirim dengan Kotak Hitam dan Pikselasi di WhatsLite v0.7.0" width="100%" />
      <br />
      <sub><strong>Sensor Cepat Screenshot Sebelum Kirim (v0.7.0)</strong> — klik <strong><code>✏ Sensor Foto</code></strong> setelah <code>Ctrl+V</code> atau drag-drop untuk menutup nomor rekening, alamat, atau nama dengan <strong><code>■ Kotak Hitam</code></strong> maupun <strong><code>▦ Pikselasi</code></strong> (diproses lokal via WIC, 0 KB RAM setelah selesai).</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-info.png" alt="Panel Info Grup, ubah timer pesan sementara, serta kartu Polling, Lokasi, dan Kontak vCard di WhatsLite" width="100%" />
      <br />
      <sub><strong>Kartu Polling, Lokasi, Kontak &amp; Panel Info Chat/Grup</strong> — vote polling langsung, buka lokasi di Google Maps, mulai chat dari vCard, serta ubah <strong>Timer Pesan Sementara</strong> (<code>Mati / 24 jam / 7 hari / 90 hari</code>), salin <strong>Link Undangan Grup</strong>, dan lihat daftar anggota + badge <strong>Admin</strong>.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-lightbox.png" alt="Pratinjau foto penuh Lightbox dalam aplikasi dengan zoom 50%-300%, pan, salin gambar, dan simpan sebagai" width="100%" />
      <br />
      <sub><strong>Lightbox Foto di Dalam Aplikasi</strong> — klik foto untuk melihat ukuran penuh dengan zoom <code>50%–300%</code> (scroll / tombol <code>- +</code>), seret untuk geser, <strong>Salin Gambar</strong> (<code>Ctrl+C</code>), dan <strong>Simpan Sebagai...</strong> (1 bitmap saja, langsung dilepas saat ditutup).</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-picker.png" alt="Picker Emoji full-color Segoe UI Emoji dan tab Stiker Favorit di WhatsLite" width="100%" />
      <br />
      <sub><strong>Picker Emoji (<code>☺</code>), Reaksi Bebas &amp; Stiker Favorit</strong> — 64 emoji berwarna bawaan Windows (<strong>0 KB aset</strong>) untuk kotak pesan maupun reaksi emoji bebas, plus tab <strong><code>★ Stiker</code></strong> untuk menyimpan &amp; mengirim ulang stiker favorit.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-gallery.png" alt="Panel Galeri Media, Dokumen, dan Tautan per chat di WhatsLite" width="100%" />
      <br />
      <sub><strong>Panel Galeri Media, Dokumen &amp; Tautan</strong> — akses langsung seluruh foto, dokumen, dan link di chat aktif dari query SQLite lokal tanpa scroll panjang (memori dilepas ke 0 KB saat ditutup).</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-mention.png" alt="Popup Mention @Anggota di grup dengan navigasi keyboard ringan di WhatsLite" width="100%" />
      <br />
      <sub><strong>Mention <code>@Anggota</code> di Grup &amp; Badge <code>@</code></strong> — ketik <code>@</code> di grup untuk menandai anggota lewat popup Direct2D ringan (<code>↑↓</code> + <code>Enter</code>/<code>Tab</code>) lengkap dengan badge <code>@</code> di daftar chat.</sub>
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/assets/screenshot-theme.png" alt="Kustomisasi tema OLED, warna aksen Ocean Blue, dan wallpaper gambar area chat di WhatsLite" width="76%" />
  <br />
  <sub><strong>Kustomisasi Tema, Warna &amp; Wallpaper</strong> — diakses dari menu <strong>Setting</strong>: mode <strong>OLED Hitam Pekat</strong> + aksen <strong>Ocean Blue</strong> (atau warna bebas) + wallpaper gambar area chat via Windows WIC (<code>960×600</code> hemat RAM).</sub>
</p>

<p align="center">
  <img src="docs/assets/screenshot-installer.png" alt="Installer GUI native Win32 WhatsLite Setup 1.0.0" width="460" />
  <br />
  <sub><strong>Installer Native Win32 (5,15 MB)</strong> — per-user tanpa hak Administrator, opsi autostart latar belakang (<code>--background</code>), penangan tautan <code>whatsapp://</code>, terdaftar di Installed Apps &amp; dilengkapi uninstaller bersih.</sub>
</p>

---

## Fitur Utama

### Baru di v1.0.0 (Rilis Stabil — Latar Belakang Penuh, Kode 8 Digit, Riwayat HP, Cache &amp; HD)
- **Mode Latar Belakang Penuh (`System Tray` + Single-Instance + Autostart `--background`):**
  - **Tutup (`×`) Tetap Jalan di Latar Belakang:** Menutup jendela secara default menyembunyikan WhatsLite ke System Tray (otomatis melepas cache bitmap &amp; memangkas RAM hingga **~0,20–1,28 MB Working Set**), sambil tetap menerima pesan &amp; notifikasi suara/balon. Bisa diatur lewat `Setting → Tetap jalan di latar belakang saat ditutup (×)`; keluar penuh lewat klik kanan Tray → **Keluar Sepenuhnya** atau `Setting → Keluar dari WhatsLite`.
  - **Mulai Otomatis di Latar Belakang (`--background`):** Toggle langsung di `Setting → Jalankan di latar belakang saat Windows menyala` (maupun saat instalasi) agar WhatsLite langsung aktif senyap di Tray saat Windows menyala.
  - **Anti Aplikasi Ganda (*Single-Instance*) &amp; Tooltip Dinamis:** Klik shortcut lagi saat berjalan di Tray langsung memunculkan jendela yang aktif; tooltip ikon Tray menampilkan status koneksi dan jumlah pesan belum dibaca.
- **Login Kode 8 Digit (*Pair with Phone Number*):**
  - Selain scan QR, masukkan nomor HP (`0812...` otomatis dinormalisasi ke `62812...`) lalu klik **`Kode 8 Digit`** untuk menautkan tanpa kamera, lengkap dengan tombol **`Salin Kode`**, **`Kembali ke QR`**, dan proteksi agar rotasi QR 20 detik tidak menimpa kode yang sedang tampil.
- **Tandai Belum Dibaca (*Mark as Unread*) &amp; Tarik Riwayat Lebih Lama dari HP:**
  - Tandai chat belum dibaca / sudah dibaca dari klik kanan sidebar maupun panel **Info Chat/Grup** (sinkron dengan HP).
  - Tombol **`↑ Muat pesan lebih lama`** untuk paginasi arsip SQLite lokal, dan saat mencapai ujung arsip lokal tampil tombol **`☁ Tarik riwayat lebih lama dari HP`** untuk meminta riwayat lama *on-demand* langsung dari HP (`fetch_message_history`).
- **Lompat ke Pesan Asli (*Jump to Quoted Message*) Lintas Halaman:**
  - Klik kotak kutipan balasan pada bubble (atau item di Galeri) langsung menggulir tepat ke pesan aslinya dengan sorotan aksen — bahkan bila pesan tersebut berada jauh di halaman arsip sebelumnya.
- **Manajemen Penyimpanan &amp; Bersihkan Cache (`Setting → Penyimpanan &amp; Bersihkan Cache...`):**
  - Panel drawer Direct2D yang merinci pemakaian disk (**Media/Foto/Thumbnail**, **Avatar Profil**, **Cache Stiker**, **Stiker Favorit**, dan **Database Chat &amp; Sesi**) dengan tombol 1-klik **Bersihkan Cache Media**, **Bersihkan Cache Avatar**, **Bersihkan Semua Cache** + `WAL checkpoint`, dan **Buka Folder** — tanpa menghapus riwayat teks, sesi login, maupun stiker favorit.
- **Dukungan Link `wa.me` / `whatsapp://` &amp; Kirim Foto Kualitas Asli (`📄 HD Asli`):**
  - Mendukung argumen CLI `whatslite <nomor | wa.me | whatsapp://>` serta penangan protokol per-user **`whatsapp://`** (terdaftar otomatis oleh installer &amp; dapat diatur di `Setting`) — klik link `wa.me/...` di dalam chat maupun browser langsung membuka percakapan di WhatsLite (dengan draf pesan terisi aman tanpa kirim otomatis).
  - Toggle **`🖼 Standar` ↔ `📄 HD (Asli)`** pada bar pratinjau lampiran foto untuk mengirim foto tanpa kompresi JPEG sebagai dokumen asli.

### Fitur v0.7.0 (Notifikasi Suara Cerdas &amp; Sensor Cepat Screenshot)
- **Notifikasi Suara Cerdas + Klik Balon Buka Chat + Mode Privasi Notif (`Setting → Suara Notifikasi`):**
  - Pilih **Nada Lembut WhatsLite** *(chime dua nada 220 ms disintesis instan di memori, 0 KB aset eksternal &amp; 0 KB RAM saat diam)*, **Suara Bawaan Windows**, **File `.wav` Custom**, atau **Mati (Senyap)** lengkap dengan tombol **▶ Tes Suara Notifikasi**.
  - **Cerdas &amp; Anti-Spam:** Menghormati **Mute (`🔇`)**, *cooldown* anti-spam 2 detik, tidak berbunyi bila chat tersebut sedang aktif dibuka, dan **klik balon notifikasi Windows langsung memunculkan WhatsLite serta membuka chat pengirimnya**.
  - **Mode Privasi Notifikasi:** Opsi **Sembunyikan Isi Pesan di Notifikasi** agar balon hanya menampilkan *"Pesan baru dari [Nama]"* saat bekerja di kantor atau layar proyektor.
- **Sensor Cepat Screenshot Sebelum Kirim (`■ Kotak Hitam` &amp; `▦ Pikselasi`):**
  - Setelah `Win+Shift+S` → `Ctrl+V` atau seret foto ke jendela, klik thumbnail foto atau tombol **`✏ Sensor Foto`** di bar pratinjau untuk menyeret kotak sensor di atas nomor rekening, alamat, atau info sensitif.
  - Mendukung **`■ Kotak Hitam`** permanen maupun **`▦ Pikselasi`** mosaik, lengkap dengan **`↶ Undo` (`Ctrl+Z`)**, **`Reset`**, dan **`✓ Terapkan` (`Enter`)** — dirender lokal via Windows WIC lalu buffer gambar langsung dilepas (**0 KB RAM**).

### Fitur Lengkap v0.6.0 (Tetap Ultra-Ringan)
- **Pemutar Voice Note Inline (`▶` + `1x / 1.5x / 2x`):** Memutar pesan suara `.ogg` (Opus) langsung di dalam bubble chat tanpa aplikasi eksternal! Menggunakan decoder **pure-Rust** (`ogg` + `mousiki`, **0 DLL eksternal**) dan API audio bawaan Windows (`winmm.dll` / `waveOut`) pada thread transien dengan perubahan kecepatan **`1x` / `1.5x` / `2x`** yang menjaga nada suara (*pitch-preserving OLA*). Saat berhenti, buffer PCM langsung dibebaskan (**0 KB RAM** &amp; **0% CPU**).
- **Simpan &amp; Kirim Stiker Favorit (`★ Stiker`):** Klik kanan stiker apa pun di chat → **Simpan ke Stiker Favorit ★**, lalu kirim kembali kapan saja lewat tombol **`☺` → tab `★ Stiker`** (klik kanan stiker di picker untuk menghapus).
- **Teruskan Pesan (*Forward*) &amp; Pesan Berbintang (`⭐`):** Klik kanan pesan → **Bintangi pesan ⭐** (sinkron dengan HP) dan lihat seluruh pesan berbintang lewat chip filter **`⭐`** di sidebar; atau pilih **Teruskan pesan...** untuk mengirim ulang ke chat/grup lain melalui modal pemilih target.
- **Avatar / Foto Profil Kontak &amp; Grup di Sidebar &amp; Header:** Diambil secara malas (*lazy-fetch*), disimpan di disk lokal, dan dirender melingkar halus lewat cache LRU terpisah maks. **20 avatar** (`36×36` px, total hanya **~103 KB RAM**), dengan fallback lingkaran inisial warna-warni — langsung dilepas saat minimize atau masuk System Tray.
- **Kartu Polling Grup (*Poll* + Vote), Lokasi, &amp; Kontak (`vCard`):**
  - **Polling:** Tampil sebagai kartu interaktif dengan bilah progres &amp; jumlah suara — klik opsi untuk memberikan/mengubah suara langsung (`client.polls().vote_raw`) lengkap dengan dekripsi suara masuk secara real-time.
  - **Lokasi (`📍`):** Menampilkan nama tempat, alamat/koordinat, dan tombol aman **Buka di Google Maps ↗**.
  - **Kontak (`vCard`):** Menampilkan nama, nomor HP, avatar inisial, dan tombol 1-klik **Chat** untuk langsung memulai percakapan.
- **Picker Emoji (`☺`) &amp; Reaksi Emoji Bebas:** Tombol **`☺`** di samping kotak pesan membuka popup Direct2D berisi 64 emoji penuh warna (*Segoe UI Emoji*, **0 KB aset**) serta tab stiker favorit. Klik kanan pesan → **Reaksi lainnya... ☺** untuk bereaksi dengan emoji bebas selain 4 reaksi cepat.
- **Pratinjau Foto Penuh di Dalam Aplikasi (*Lightbox* + Zoom + Salin Gambar):** Klik foto yang sudah diunduh untuk membuka Lightbox layar penuh dengan zoom **`50%–300%`** (tombol `-`/`100%`/`+` atau scroll mouse), seret untuk geser (*pan*), **Salin Gambar (`Ctrl+C`)** ke clipboard (`CF_DIB`), **Simpan Sebagai...**, dan pintasan **Photos**. Hanya menyimpan **1 bitmap aktif** yang langsung dibebaskan begitu `Esc`/tutup ditekan.
- **Panel Info Chat / Grup &amp; Ubah Timer Pesan Sementara:** Klik nama kontak/grup di header untuk membuka drawer **Info Chat / Grup** (saling eksklusif dengan Galeri): foto profil besar, deskripsi grup, tombol ubah **Pesan Sementara** (`Mati` / `24 jam` / `7 hari` / `90 hari`), tindakan cepat (`Pin`/`Bisukan`/`Arsip`/`Galeri`), **Salin Link Undangan Grup**, serta daftar anggota lengkap dengan badge **`Admin`**.

### Header Ringkas, Stiker, Galeri, Tema &amp; Produktivitas Harian
- **Tombol `Setting` Terpusat:** Menyatukan **Always-on-Top (`Ctrl+T`)**, **Sembunyikan ke Tray (`Ctrl+M`)**, **Tema &amp; Warna** (Auto / Dark / Light / OLED + 7 preset + pemilih warna bebas), **Wallpaper Area Chat** (Polos / Pola 0 KB / Foto WIC teroptimasi + kontrol redup `20%–80%`), **Ukuran Huruf (`80%–150%`)**, serta **Putuskan Tautan / Tautkan QR**.
- **Tampilan Stiker WebP Native, Panel Galeri, &amp; Privasi View Once:** Decoder stiker WebP pure-Rust ber-alpha, **Galeri Media/Dokumen/Tautan** per chat dari SQLite lokal, indikator timer pesan sementara di header, serta kartu **Media Sekali Lihat** tanpa menyimpan file sensitif.
- **Mention `@Anggota`, Filter Cepat, Pin/Mute/Arsip, Draft &amp; Drag-and-Drop:** Popup `@mention` di grup + badge `@`, chip filter (`Semua`/`Belum`/`Grup`/`⭐`/`Arsip`), **Paste Screenshot (`Ctrl+V`)**, seret hingga 10 file sekaligus dengan caption, Edit/Hapus pesan, centang biru real-time, format `*tebal*`/`_miring_`/`~coret~`/`` `kode` ``, serta **Auto-Trim RAM di System Tray** &amp; **Auto-Reconnect pasca Sleep**.

---

## Performa Terukur

Diukur langsung pada rilis **WhatsLite v1.0.0** (`x86_64-pc-windows-gnu`, `opt-level = "z"`, LTO, stripped):

| Metrik | WhatsLite v1.0.0 | Klien Berbasis Electron / WebView (Umum) |
| :--- | :--- | :--- |
| **Ukuran Installer** | **5,15 MB** (`WhatsLite-Setup-1.0.0.exe`) | ~80 – 150 MB |
| **Ukuran Binary `.exe`** | **10,49 MB** (tunggal, portabel) | ~200 – 450 MB terpasang |
| **Konsumsi RAM Aktif (Commit / Working Set)** | **~13,6 MB** Commit · **Auto-Trim otomatis** pasca-sync, saat diam, minimize &amp; Tray | ~300 – 700+ MB |
| **Working Set di Latar Belakang (`--background` / Tray)** | **~0,20 – 1,28 MB** *(lepas seluruh cache bitmap + `PRAGMA shrink_memory` + `HeapCompact`)* | ~150 – 400+ MB |
| **Konsumsi CPU saat Idle** | **0%** (event-driven `GetMessageW`, thread audio 0 saat berhenti) | 1 – 5% |
| **Dependensi DLL Eksternal** | **0** (hanya DLL bawaan Windows, termasuk `winmm.dll`) | Bundel Chromium + Node.js |
| **Cache Bitmap &amp; DB Aktif** | Maks. **5** thumbnail + **20** avatar (`36×36`, ~103 KB) + **1** wallpaper (`960×600`) + SQLite **512 KB** | Tidak dibatasi / browser heap |

---

## Instalasi

### 1. Menggunakan Installer Windows (Disarankan)
1. Unduh `WhatsLite-Setup-1.0.0.exe` dari halaman **Releases**.
2. Jalankan installer — **tidak memerlukan hak Administrator (tanpa UAC)**, terpasang rapi di `%LOCALAPPDATA%\Programs\WhatsLite`, serta otomatis mendaftarkan tautan `whatsapp://`.
3. Pilih opsi shortcut Start Menu, Desktop, atau **Jalankan di latar belakang (Tray) saat Windows menyala**, lalu klik **Pasang**.

Untuk instalasi otomatis (*silent*):
```powershell
.\WhatsLite-Setup-1.0.0.exe --silent
```
Opsi CLI tambahan: `--dir <folder>`, `--no-shortcuts`, `--no-launch`, `--no-register`.

### 2. Mode Portabel, Latar Belakang, Tautan &amp; Demo Offline
Jalankan langsung `whatslite.exe`, mulai diam-diam di System Tray, buka chat dari tautan `wa.me` / nomor HP, atau coba seluruh antarmuka secara offline:
```powershell
.\whatslite.exe --background
.\whatslite.exe "https://wa.me/6281234567890?text=Halo"
.\whatslite.exe --demo
```

### Menghapus Instalasi
Buka **Settings → Installed Apps → WhatsLite → Uninstall** (atau jalankan `uninstall.exe` di folder instalasi). Uninstaller menanyakan secara terpisah apakah arsip chat lokal di `%LOCALAPPDATA%\WhatsLite` ingin disimpan atau dihapus.

---

## Pintasan Keyboard

| Pintasan | Fungsi |
| :--- | :--- |
| `Enter` / `Shift+Enter` | Kirim pesan (atau sisipkan `@mention` saat popup terbuka) / Baris baru |
| `@` di grup | Buka popup tag `@Anggota` (`↑`/`↓` pilih, `Enter`/`Tab` sisipkan, `Esc` tutup) |
| `Ctrl+V` | Tempel screenshot, file dari Explorer, atau teks ke kotak pesan (klik `✏ Sensor Foto` untuk menyensor sebelum kirim) |
| `Ctrl+Z` / `Enter` (di Sensor Foto) | Undo kotak sensor terakhir / Terapkan sensor foto |
| `Ctrl+C` (di Lightbox) | Salin foto yang sedang dibuka di Lightbox ke clipboard (`CF_DIB`) |
| `Scroll` / `Seret` (di Lightbox) | Zoom foto `50%–300%` / Geser area foto |
| `Ctrl+O` | Buka pemilih file (mendukung banyak file sekaligus) |
| `Ctrl+K` | Fokus ke pencarian global chat &amp; pesan lokal |
| `Ctrl+F` | Cari teks di dalam percakapan aktif (`Enter` / `Shift+Enter` untuk pindah hasil) |
| `Ctrl+N` | Mulai chat baru langsung dari nomor telepon |
| `Ctrl+\` | Mode Fokus — sembunyikan / tampilkan sidebar daftar chat |
| `Ctrl+T` | Aktifkan / matikan Always-on-Top |
| `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Perbesar / perkecil / reset ukuran teks percakapan (`80%–150%`) |
| `Alt+↑` / `Alt+↓` | Pindah ke percakapan sebelumnya / berikutnya |
| `Ctrl+M` | Sembunyikan jendela ke System Tray &amp; trim RAM otomatis |
| `Esc` | Tutup Lightbox, Sensor Foto, modal Forward, picker Emoji/Stiker, `@mention`, Penyimpanan, Info, Galeri, pencarian, atau edit/balas |
| `Klik` pada kotak kutipan balasan | Lompat langsung ke pesan asli (termasuk yang berada di halaman arsip sebelumnya) |
| `Klik` pada nama chat/grup di header | Buka/tutup panel **Info Chat / Grup** &amp; pengaturan **Timer Pesan Sementara** |
| `Klik` pada foto di bubble / Galeri | Buka pratinjau penuh **Lightbox** di dalam aplikasi |
| `Klik Ganda` pada pesan | Balas cepat pesan tersebut |
| `Klik Kanan` pada chat / pesan / stiker | Menu Pin/Mute/Arsip, Balas, Teruskan, Bintangi `⭐`, Simpan Stiker Favorit, Reaksi Bebas, Edit, Hapus |

---

## Build dari Source

### Prasyarat (Windows x64)
- Rust toolchain **`stable-x86_64-pc-windows-gnu`** (sudah diset otomatis via [rust-toolchain.toml](rust-toolchain.toml))
- MinGW-W64 (`gcc` &amp; `windres` di `PATH`, mis. dari WinLibs / MSYS2)

### Menjalankan Tes &amp; Build Aplikasi
```powershell
# Jalankan seluruh unit test (32 test offline)
cargo test

# Build executable rilis teroptimasi -> target\release\whatslite.exe
cargo build --release
```

### Membangun Installer (`dist\WhatsLite-Setup-1.0.0.exe`)
Satu perintah berikut membangun `whatslite.exe`, `whatslite-uninstall.exe`, mengompres payload dengan DEFLATE, lalu menyusun installer native Win32:
```powershell
powershell -ExecutionPolicy Bypass -File packaging\build-installer.ps1
```
*(Tersedia juga resep opsional Inno Setup 6 di [packaging/whatslite.iss](packaging/whatslite.iss) bila ingin memaketkan menggunakan `iscc`.)*

---

## Arsitektur

```mermaid
flowchart LR
    UI["Win32 Event Loop<br/>Direct2D + DirectWrite + WIC + WebP + Audio<br/>(0% Idle CPU, LRU Bitmaps/Avatars, Auto-Trim Tray)"]
    Waker["Win32 PostMessage Waker"]
    Worker["Single-Thread Tokio Worker<br/>(backend.rs)"]
    WA["whatsapp-rust<br/>(Protokol E2E WhatsApp)"]
    DB[("SQLite Archive (WAL)<br/>%LOCALAPPDATA%\\WhatsLite")]

    UI -- "BackendCmd (mpsc)" --> Worker
    Worker -- "UiEvent + Waker" --> Waker --> UI
    Worker <--> WA
    Worker <--> DB
```

- **UI Thread (`src/ui/`):** 100% event-driven (`GetMessageW`), tanpa polling frame 60 fps. Merender avatar melingkar, pemutar voice note inline, kartu poll/lokasi/vCard, picker emoji/stiker favorit, Lightbox foto, panel Info &amp; Galeri, serta tema/wallpaper lewat Direct2D/DirectWrite + WIC + `image-webp`.
- **Audio Inline (`src/audio.rs`):** Decoder pure-Rust Ogg/Opus (`ogg` + `mousiki`) + output `winmm.dll` (`waveOut`) pada thread transien dengan OLA time-scaling `1x/1.5x/2x` (0 KB PCM &amp; 0 thread saat berhenti).
- **Backend Thread (`src/backend.rs`):** Satu thread Tokio (`current_thread`) menangani koneksi `whatsapp-rust`, sinkronisasi kontak/grup/pin/arsip/mute/star/poll/timer/avatar/riwayat, unduh stiker &amp; lampiran terbatas, serta arsip SQLite lokal dengan paginasi malas (`PAGE_SIZE = 40`).
- **Keamanan Lapisan Shell (`src/safety.rs`):** Sanitasi nama file anti-BiDi/path-traversal, *allowlist* ekstensi lampiran, proteksi media View Once agar tidak pernah disimpan ke disk, serta validasi ketat URL `http://` &amp; `https://`.

---

## Privasi, Batasan &amp; Penafian

- **100% Lokal &amp; Bebas Telemetri:** Tidak ada server perantara, tidak ada analitik, dan tidak ada pengiriman isi pesan ke pihak ketiga. Sesi, konfigurasi tampilan, avatar/stiker tercache, dan arsip hanya tersimpan di `%LOCALAPPDATA%\WhatsLite`.
- **Tanpa Otomasi / Bot:** WhatsLite dirancang khusus untuk penggunaan pribadi secara manual. Tidak menyediakan fitur auto-reply, pesan terjadwal, broadcast massal, atau API bot agar akun tetap aman dan mematuhi ketentuan WhatsApp.
- **Penafian:** WhatsLite adalah proyek klien open-source independen yang menggunakan pustaka protokol [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) dan **tidak berafiliasi, disponsori, atau didukung oleh WhatsApp LLC maupun Meta Platforms, Inc.**

## Lisensi

Dirilis di bawah lisensi [MIT](LICENSE).
