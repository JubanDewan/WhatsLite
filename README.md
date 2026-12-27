<p align="center">
  <img src="docs/assets/banner.png" alt="WhatsLite — Ultra-Lightweight Native WhatsApp Client for Windows" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Version-0.3.0-00A884?style=flat-square" alt="Version 0.3.0" />
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-1E2630?style=flat-square&logo=windows" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Built%20with-Rust%20%2B%20Win32%20Direct2D-1E2630?style=flat-square&logo=rust" alt="Rust + Win32 Direct2D" />
  <img src="https://img.shields.io/badge/External%20DLLs-0-00A884?style=flat-square" alt="Zero External DLLs" />
  <img src="https://img.shields.io/badge/License-MIT-1E2630?style=flat-square" alt="MIT License" />
</p>

<p align="center">
  <strong>Klien WhatsApp desktop native untuk Windows yang super ringan — tanpa Electron, tanpa WebView2, tanpa telemetri.</strong><br />
  Dirancang agar tetap responsif di laptop spesifikasi rendah (RAM 4 GB) dengan konsumsi memori ~13 MB dan 0% CPU saat idle.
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
  <img src="docs/assets/screenshot-chat.png" alt="Tampilan percakapan WhatsLite dengan mode gelap, emoji berwarna, format teks WhatsApp, link klik-langsung, dan status centang biru" width="92%" />
  <br />
  <sub><em>Tampilan utama WhatsLite (mode demo offline) — Direct2D + DirectWrite dengan emoji berwarna Segoe UI, format teks WhatsApp, tautan klik-langsung, kutipan balasan, reaksi, dan centang terbaca.</em></sub>
</p>

<table>
  <tr>
    <td width="62%" align="center">
      <img src="docs/assets/screenshot-photo.png" alt="Pratinjau foto lazy di dalam gelembung chat WhatsLite" width="100%" />
      <br />
      <sub><strong>Pratinjau Foto di Bubble Chat</strong> — lazy-decode via Windows WIC dengan cache RAM ketat (maks. 8 thumbnail aktif).</sub>
    </td>
    <td width="38%" align="center">
      <img src="docs/assets/screenshot-installer.png" alt="Installer GUI native Win32 WhatsLite Setup" width="100%" />
      <br />
      <sub><strong>Installer Native Win32 (4,62 MB)</strong> — per-user tanpa hak Administrator, terdaftar di Installed Apps & dilengkapi uninstaller bersih.</sub>
    </td>
  </tr>
</table>

---

## Fitur Utama

- **Penautan Fleksibel & Offline-First:** Tautkan perangkat via **QR Code** atau **kode nomor HP** (8 digit). Semua arsip chat & kontak tersimpan lokal di SQLite (mode WAL) sehingga riwayat tetap terbuka instan bahkan saat offline.
- **Nama Kontak Sinkron dengan HP:** Menyinkronkan buku alamat WhatsApp (`CriticalUnblockLow`) secara otomatis sehingga nama kontak & pengirim di grup cocok dengan yang tersimpan di HP Anda.
- **Paste Screenshot & File (`Ctrl+V`):** Tempel langsung tangkapan layar (`Win+Shift+S`, PrintScreen, *Copy Image* browser) atau file salinan dari File Explorer ke kotak pesan — otomatis di-encode ke PNG melalui Windows WIC tanpa library tambahan.
- **Bar Pratinjau Multi-File + Caption:** Seret (*drag-and-drop*) hingga 10 file sekaligus, paste gambar, atau pilih banyak file lewat `+ File` / `Ctrl+O`. Semua file masuk ke bar pratinjau dulu (bisa hapus per file atau tulis caption) sebelum benar-benar dikirim.
- **Pratinjau Foto Lazy (Hemat RAM):** Thumbnail foto tampil langsung di dalam gelembung chat (termasuk pratinjau `jpeg_thumbnail` sebelum unduh HD) dengan cache LRU ketat maksimal **8 bitmap aktif**. Klik foto untuk unduh HD atau buka penuh di Windows Photos.
- **Edit, Hapus, Centang Terbaca & Mengetik:**
  - Klik kanan pesan untuk **Balas**, **Edit pesan**, **Reaksi**, **Hapus untuk saya** (sinkron antar perangkat), dan **Hapus untuk semua**.
  - Status centang real-time (`◷` pending, `✓` terkirim, `✓✓` diterima, `✓✓` biru dibaca), label `diedit`, serta indikator **"sedang mengetik..." / "sedang merekam suara..."**.
- **Format Teks WhatsApp & Tautan Klik-Langsung:** Merender `*tebal*`, `_miring_`, `~coret~`, `` `kode` ``, ```` ```blok kode``` ````, dan emoji berwarna secara native melalui DirectWrite, lengkap dengan deteksi tautan `http://` / `https://` yang aman.
- **Tema Gelap/Terang Otomatis & System Tray:** Mengikuti tema sistem Windows 10/11 (termasuk titlebar DWM gelap), DPI tinggi (125%–200%), dan dapat disembunyikan ke System Tray dengan notifikasi balon pesan masuk.

---

## Performa Terukur

Diukur langsung pada rilis **WhatsLite v0.3.0** (`x86_64-pc-windows-gnu`, `opt-level = "z"`, LTO, stripped):

| Metrik | WhatsLite v0.3.0 | Klien Berbasis Electron / WebView (Umum) |
| :--- | :--- | :--- |
| **Ukuran Installer** | **4,62 MB** (`WhatsLite-Setup-0.3.0.exe`) | ~80 – 150 MB |
| **Ukuran Binary `.exe`** | **9,38 MB** (tunggal, portabel) | ~200 – 450 MB terpasang |
| **Konsumsi RAM (Private)** | **~13,5 MB** (~33 MB Working Set) | ~300 – 700+ MB |
| **Konsumsi CPU saat Idle** | **0%** (event-driven `GetMessageW`) | 1 – 5% |
| **Dependensi DLL Eksternal** | **0** (hanya DLL bawaan Windows) | Bundel Chromium + Node.js |
| **Cache Thumbnail Aktif** | Maks. **8 bitmap** (LRU ketat) | Tidak dibatasi / browser heap |

---

## Instalasi

### 1. Menggunakan Installer Windows (Disarankan)
1. Unduh `WhatsLite-Setup-0.3.0.exe` dari halaman **Releases**.
2. Jalankan installer — **tidak memerlukan hak Administrator (tanpa UAC)**, terpasang rapi di `%LOCALAPPDATA%\Programs\WhatsLite`.
3. Pilih opsi shortcut Start Menu, Desktop, atau autostart saat Windows menyala, lalu klik **Pasang**.

Untuk instalasi otomatis (*silent*):
```powershell
.\WhatsLite-Setup-0.3.0.exe --silent
```
Opsi CLI tambahan: `--dir <folder>`, `--no-shortcuts`, `--no-launch`, `--no-register`.

### 2. Mode Portabel / Mode Demo Offline
Jalankan langsung `whatslite.exe`, atau coba antarmuka tanpa menautkan akun WhatsApp dengan mode demo:
```powershell
.\whatslite.exe --demo
```

### Menghapus Instalasi
Buka **Settings → Installed Apps → WhatsLite → Uninstall** (atau jalankan `uninstall.exe` di folder instalasi). Uninstaller menanyakan secara terpisah apakah arsip chat lokal di `%LOCALAPPDATA%\WhatsLite` ingin disimpan atau dihapus.

---

## Pintasan Keyboard

| Pintasan | Fungsi |
| :--- | :--- |
| `Enter` / `Shift+Enter` | Kirim pesan (atau simpan edit / kirim file staged) / Baris baru |
| `Ctrl+V` | Tempel screenshot, file dari Explorer, atau teks ke kotak pesan |
| `Ctrl+O` | Buka pemilih file (mendukung banyak file sekaligus) |
| `Ctrl+K` | Fokus ke pencarian chat & pesan lokal |
| `Alt+↑` / `Alt+↓` | Pindah ke percakapan sebelumnya / berikutnya |
| `Ctrl+M` | Sembunyikan jendela ke System Tray |
| `Esc` | Batalkan mode edit, batalkan file staged, batalkan balasan, atau tutup hasil pencarian |
| `Klik Ganda` pada pesan | Balas cepat pesan tersebut |
| `Klik Kanan` pada pesan | Menu Balas, Salin, Edit, Reaksi, Unduh/Buka lampiran, Hapus |

---

## Build dari Source

### Prasyarat (Windows x64)
- Rust toolchain **`stable-x86_64-pc-windows-gnu`** (sudah diset otomatis via [rust-toolchain.toml](rust-toolchain.toml))
- MinGW-W64 (`gcc` & `windres` di `PATH`, mis. dari WinLibs / MSYS2)

### Menjalankan Tes & Build Aplikasi
```powershell
# Jalankan seluruh unit test (17 test offline)
cargo test

# Build executable rilis teroptimasi -> target\release\whatslite.exe
cargo build --release
```

### Membangun Installer (`dist\WhatsLite-Setup-0.3.0.exe`)
Satu perintah berikut membangun `whatslite.exe`, `whatslite-uninstall.exe`, mengompres payload dengan DEFLATE, lalu menyusun installer native Win32:
```powershell
powershell -ExecutionPolicy Bypass -File packaging\build-installer.ps1
```
*(Tersedia juga resep opsional Inno Setup 6 di [packaging/whatslite.iss](packaging/whatslite.iss) bila ingin memaketkan menggunakan `iscc`.)*

---

## Arsitektur

```mermaid
flowchart LR
    UI["Win32 Event Loop<br/>Direct2D + DirectWrite + WIC<br/>(0% Idle CPU, LRU 8 Thumbs)"]
    Waker["Win32 PostMessage Waker"]
    Worker["Single-Thread Tokio Worker<br/>(backend.rs)"]
    WA["whatsapp-rust<br/>(Protokol E2E WhatsApp)"]
    DB[("SQLite Archive (WAL)<br/>%LOCALAPPDATA%\\WhatsLite")]

    UI -- "BackendCmd (mpsc)" --> Worker
    Worker -- "UiEvent + Waker" --> Waker --> UI
    Worker <--> WA
    Worker <--> DB
```

- **UI Thread (`src/ui/`):** 100% event-driven (`GetMessageW`), tanpa polling frame 60 fps. Merender teks, emoji berwarna, format WhatsApp, dan thumbnail lewat Direct2D/DirectWrite + WIC.
- **Backend Thread (`src/backend.rs`):** Satu thread Tokio (`current_thread`) menangani koneksi `whatsapp-rust`, sinkronisasi kontak/riwayat, serta arsip SQLite lokal dengan paginasi malas (`PAGE_SIZE = 40`).
- **Keamanan Lapisan Shell (`src/safety.rs`):** Sanitasi nama file anti-BiDi/path-traversal, *allowlist* ekstensi lampiran (file berbahaya seperti `.exe`/`.bat`/`.ps1` hanya ditunjukkan di Explorer, tidak pernah dieksekusi), serta validasi ketat URL `http://` & `https://`.

---

## Privasi, Batasan & Penafian

- **100% Lokal & Bebas Telemetri:** Tidak ada server perantara, tidak ada analitik, dan tidak ada pengiriman isi pesan ke pihak ketiga. Sesi dan arsip hanya tersimpan di `%LOCALAPPDATA%\WhatsLite`.
- **Tanpa Otomasi / Bot:** WhatsLite dirancang khusus untuk penggunaan pribadi secara manual. Tidak menyediakan fitur auto-reply, pesan terjadwal, broadcast massal, atau API bot agar akun tetap aman dan mematuhi ketentuan WhatsApp.
- **Penafian:** WhatsLite adalah proyek klien open-source independen yang menggunakan pustaka protokol [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) dan **tidak berafiliasi, disponsori, atau didukung oleh WhatsApp LLC maupun Meta Platforms, Inc.**

## Lisensi

Dirilis di bawah lisensi [MIT](LICENSE).
