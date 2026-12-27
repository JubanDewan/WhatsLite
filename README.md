<p align="center">
  <img src="docs/assets/banner.png" alt="WhatsLite — Ultra-Lightweight Native WhatsApp Client for Windows" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Version-0.4.0-00A884?style=flat-square" alt="Version 0.4.0" />
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-1E2630?style=flat-square&logo=windows" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Built%20with-Rust%20%2B%20Win32%20Direct2D-1E2630?style=flat-square&logo=rust" alt="Rust + Win32 Direct2D" />
  <img src="https://img.shields.io/badge/External%20DLLs-0-00A884?style=flat-square" alt="Zero External DLLs" />
  <img src="https://img.shields.io/badge/License-MIT-1E2630?style=flat-square" alt="MIT License" />
</p>

<p align="center">
  <strong>Klien WhatsApp desktop native untuk Windows yang super ringan — tanpa Electron, tanpa WebView2, tanpa telemetri.</strong><br />
  Dirancang agar tetap responsif di laptop spesifikasi rendah (RAM 4 GB) dengan konsumsi memori ~13 MB aktif, <strong>&lt; 1 MB Working Set saat di System Tray</strong>, dan 0% CPU saat idle.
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
  <img src="docs/assets/screenshot-chat.png" alt="Tampilan utama WhatsLite v0.4.0 dengan chip filter chat, indikator pin dan mute, pemisah tanggal, format teks WhatsApp, tautan klik-langsung, dan centang terbaca" width="92%" />
  <br />
  <sub><em>Tampilan utama WhatsLite v0.4.0 (mode demo offline) — chip filter cepat (Semua/Belum/Grup/Arsip), chat tersemat (📌) & dibisukan (🔇), pemisah tanggal, emoji berwarna Segoe UI, format teks WhatsApp, kutipan klik-lompat, dan centang biru.</em></sub>
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-theme.png" alt="Kustomisasi tema OLED, warna aksen Ocean Blue, dan wallpaper gambar area chat di WhatsLite" width="100%" />
      <br />
      <sub><strong>Kustomisasi Tema, Warna & Wallpaper</strong> — mode <strong>OLED Hitam Pekat</strong> + aksen <strong>Ocean Blue</strong> (atau warna bebas) + wallpaper gambar area chat via Windows WIC dengan peredupan otomatis.</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-photo.png" alt="Pratinjau foto lazy di dalam bubble chat dan wallpaper pola prosedural 0 KB RAM" width="100%" />
      <br />
      <sub><strong>Pratinjau Foto Lazy & Pola Wallpaper 0 KB RAM</strong> — thumbnail foto di dalam bubble (cache LRU maks. 8 bitmap) di atas latar <strong>Pola Halus</strong> Direct2D tanpa tekstur gambar.</sub>
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/assets/screenshot-installer.png" alt="Installer GUI native Win32 WhatsLite Setup 0.4.0" width="460" />
  <br />
  <sub><strong>Installer Native Win32 (4,64 MB)</strong> — per-user tanpa hak Administrator, terdaftar di Installed Apps & dilengkapi uninstaller bersih.</sub>
</p>

---

## Fitur Utama

### Kustomisasi Tampilan Ringan
- **Tema & Warna Aksen Bebas (`Tema`):** Pilih mode **Otomatis (Ikuti Windows)**, **Gelap**, **Terang**, atau **OLED Hitam Pekat**, lengkap dengan 7 preset warna aksen (Emerald, Ocean Blue, Violet, Coral, Amber, Rose, Slate) serta **pemilih warna kustom native Windows** (`ChooseColorW`). Warna bubble dan aksen diturunkan otomatis agar kontras teks tetap nyaman dibaca.
- **Wallpaper Area Chat Hemat RAM:** Pilih **Warna Polos**, **Pola Halus** (digambar prosedural Direct2D dengan **0 KB** RAM tambahan), atau **Pilih Gambar...** (otomatis di-resize lewat Windows WIC maks. `1280×800` PNG dan disimpan sebagai 1 bitmap aktif dengan pengatur peredupan `20%`–`80%`).
- **Zoom Ukuran Teks (`Ctrl++` / `Ctrl+-` / `Ctrl+0`):** Atur skala teks percakapan 80%–150% (tersimpan otomatis) dan mendukung penuh layar DPI tinggi (125%–200%).

### Navigasi & Produktivitas Harian
- **Filter Cepat, Pin, Mute, Arsip & Draft:** Chip filter instan (`Semua`, `Belum`, `Grup`, `Arsip`), klik kanan chat untuk **Pin (`📌`)**, **Bisukan (`🔇`)**, **Arsipkan**, atau **Tandai Belum/Sudah Dibaca** (tersinkronisasi dua arah dengan HP melalui `whatsapp-rust`). Ketikan yang belum dikirim tersimpan otomatis per chat sebagai **`[Draft]`**.
- **Pemisah Tanggal, Lompat ke Bawah & Klik Kutipan:** Pembatas hari (`Hari ini`, `Kemarin`, tanggal lokal), tombol melayang **`↓`** saat menggulir ke atas (lengkap dengan penghitung pesan baru), serta **klik kotak kutipan** untuk melompat dan menyorot pesan aslinya.
- **Pencarian di Dalam Chat (`Ctrl+F`), Chat Baru (`Ctrl+N`) & Pesan ke Diri Sendiri (`Saya`):** Cari kata kunci di percakapan aktif dengan navigasi `↑`/`↓`, mulai chat langsung dari nomor HP (format lokal `08...` otomatis menjadi `628...`), dan buka chat pribadi 1-klik lewat tombol **`Saya`**.
- **Mode Fokus (`Ctrl+\`) & Always-on-Top (`Ctrl+T`):** Sembunyikan sidebar untuk layar sempit/split-screen dan sematkan jendela di atas aplikasi lain saat multitasking.

### Pesan, Media & Sinkronisasi
- **Penautan Fleksibel & Offline-First:** Tautkan perangkat via **QR Code** atau **kode nomor HP** (8 digit). Seluruh arsip chat & kontak tersimpan lokal di SQLite (mode WAL) sehingga riwayat terbuka instan bahkan saat offline.
- **Nama Kontak Sinkron dengan HP:** Menyinkronkan buku alamat WhatsApp (`CriticalUnblockLow`) secara otomatis sehingga nama kontak & pengirim di grup cocok dengan yang tersimpan di HP Anda.
- **Paste Screenshot & File (`Ctrl+V`):** Tempel langsung tangkapan layar (`Win+Shift+S`, PrintScreen, *Copy Image* browser) atau file salinan dari File Explorer ke kotak pesan — otomatis di-encode ke PNG melalui Windows WIC tanpa library tambahan.
- **Bar Pratinjau Multi-File + Caption:** Seret (*drag-and-drop*) hingga 10 file sekaligus, paste gambar, atau pilih banyak file lewat `+ File` / `Ctrl+O`. Semua file masuk ke bar pratinjau dulu (bisa hapus per file atau tulis caption) sebelum benar-benar dikirim.
- **Pratinjau Foto Lazy (Hemat RAM):** Thumbnail foto tampil langsung di dalam gelembung chat (termasuk pratinjau `jpeg_thumbnail` sebelum unduh HD) dengan cache LRU ketat maksimal **8 bitmap aktif**. Klik foto untuk unduh HD atau buka penuh di Windows Photos.
- **Edit, Hapus, Centang Terbaca & Mengetik:** Klik kanan pesan untuk **Balas**, **Edit pesan**, **Reaksi**, **Hapus untuk saya** (sinkron antar perangkat), dan **Hapus untuk semua**. Dilengkapi status centang real-time (`◷`, `✓`, `✓✓`, `✓✓` biru), label `diedit`, serta indikator **"sedang mengetik..."**.
- **Format Teks WhatsApp & Tautan Klik-Langsung:** Merender `*tebal*`, `_miring_`, `~coret~`, `` `kode` ``, ```` ```blok kode``` ````, dan emoji berwarna secara native melalui DirectWrite, lengkap dengan deteksi tautan `http://` / `https://` yang aman.

### Efisiensi Background & Keandalan
- **Auto-Trim RAM di System Tray:** Saat disembunyikan ke tray (`Tray` / `Ctrl+M`), WhatsLite langsung melepas cache thumbnail serta bitmap wallpaper lalu memangkas *Working Set* ke **< 1 MB** sambil tetap menerima notifikasi & kedip taskbar halus (`FlashWindowEx`) untuk chat yang tidak dibisukan.
- **Auto-Reconnect Pasca Sleep/Hibernate:** Mendeteksi event bangun sistem Windows (`WM_POWERBROADCAST`) untuk langsung memulihkan koneksi WhatsApp tanpa perlu restart aplikasi.

---

## Performa Terukur

Diukur langsung pada rilis **WhatsLite v0.4.0** (`x86_64-pc-windows-gnu`, `opt-level = "z"`, LTO, stripped):

| Metrik | WhatsLite v0.4.0 | Klien Berbasis Electron / WebView (Umum) |
| :--- | :--- | :--- |
| **Ukuran Installer** | **4,64 MB** (`WhatsLite-Setup-0.4.0.exe`) | ~80 – 150 MB |
| **Ukuran Binary `.exe`** | **9,43 MB** (tunggal, portabel) | ~200 – 450 MB terpasang |
| **Konsumsi RAM Aktif (Private)** | **~13,0 MB** (~23,6 MB Working Set; ~17,4 MB dgn wallpaper HD) | ~300 – 700+ MB |
| **Konsumsi RAM di System Tray (WS)** | **~0,2 – 5 MB** (Auto-Trim `SetProcessWorkingSetSize`) | ~150 – 400+ MB |
| **Konsumsi CPU saat Idle** | **0%** (event-driven `GetMessageW`) | 1 – 5% |
| **Dependensi DLL Eksternal** | **0** (hanya DLL bawaan Windows) | Bundel Chromium + Node.js |
| **Cache Bitmap Aktif** | Maks. **8 thumbnail** + **1 wallpaper** (dilepas di tray) | Tidak dibatasi / browser heap |

---

## Instalasi

### 1. Menggunakan Installer Windows (Disarankan)
1. Unduh `WhatsLite-Setup-0.4.0.exe` dari halaman **Releases**.
2. Jalankan installer — **tidak memerlukan hak Administrator (tanpa UAC)**, terpasang rapi di `%LOCALAPPDATA%\Programs\WhatsLite`.
3. Pilih opsi shortcut Start Menu, Desktop, atau autostart saat Windows menyala, lalu klik **Pasang**.

Untuk instalasi otomatis (*silent*):
```powershell
.\WhatsLite-Setup-0.4.0.exe --silent
```
Opsi CLI tambahan: `--dir <folder>`, `--no-shortcuts`, `--no-launch`, `--no-register`.

### 2. Mode Portabel / Mode Demo Offline
Jalankan langsung `whatslite.exe`, atau coba seluruh antarmuka tanpa menautkan akun WhatsApp dengan mode demo:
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
| `Ctrl+K` | Fokus ke pencarian global chat & pesan lokal |
| `Ctrl+F` | Cari teks di dalam percakapan aktif (`Enter` / `Shift+Enter` untuk pindah hasil) |
| `Ctrl+N` | Mulai chat baru langsung dari nomor telepon |
| `Ctrl+\` | Mode Fokus — sembunyikan / tampilkan sidebar daftar chat |
| `Ctrl+T` | Aktifkan / matikan Always-on-Top |
| `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Perbesar / perkecil / reset ukuran teks percakapan (80%–150%) |
| `Alt+↑` / `Alt+↓` | Pindah ke percakapan sebelumnya / berikutnya |
| `Ctrl+M` | Sembunyikan jendela ke System Tray & trim RAM otomatis |
| `Esc` | Tutup pencarian, chat baru, mode edit, file staged, atau kutipan balasan |
| `Klik` pada kotak kutipan | Lompat dan sorot pesan asli yang dikutip |
| `Klik Ganda` pada pesan | Balas cepat pesan tersebut |
| `Klik Kanan` pada chat | Menu Sematkan (Pin), Bisukan (Mute), Arsipkan, Tandai Belum/Sudah Dibaca |
| `Klik Kanan` pada pesan | Menu Balas, Salin, Edit, Reaksi, Unduh/Buka lampiran, Hapus |

---

## Build dari Source

### Prasyarat (Windows x64)
- Rust toolchain **`stable-x86_64-pc-windows-gnu`** (sudah diset otomatis via [rust-toolchain.toml](rust-toolchain.toml))
- MinGW-W64 (`gcc` & `windres` di `PATH`, mis. dari WinLibs / MSYS2)

### Menjalankan Tes & Build Aplikasi
```powershell
# Jalankan seluruh unit test (21 test offline)
cargo test

# Build executable rilis teroptimasi -> target\release\whatslite.exe
cargo build --release
```

### Membangun Installer (`dist\WhatsLite-Setup-0.4.0.exe`)
Satu perintah berikut membangun `whatslite.exe`, `whatslite-uninstall.exe`, mengompres payload dengan DEFLATE, lalu menyusun installer native Win32:
```powershell
powershell -ExecutionPolicy Bypass -File packaging\build-installer.ps1
```
*(Tersedia juga resep opsional Inno Setup 6 di [packaging/whatslite.iss](packaging/whatslite.iss) bila ingin memaketkan menggunakan `iscc`.)*

---

## Arsitektur

```mermaid
flowchart LR
    UI["Win32 Event Loop<br/>Direct2D + DirectWrite + WIC<br/>(0% Idle CPU, Auto-Trim Tray)"]
    Waker["Win32 PostMessage Waker"]
    Worker["Single-Thread Tokio Worker<br/>(backend.rs)"]
    WA["whatsapp-rust<br/>(Protokol E2E WhatsApp)"]
    DB[("SQLite Archive (WAL)<br/>%LOCALAPPDATA%\\WhatsLite")]

    UI -- "BackendCmd (mpsc)" --> Worker
    Worker -- "UiEvent + Waker" --> Waker --> UI
    Worker <--> WA
    Worker <--> DB
```

- **UI Thread (`src/ui/`):** 100% event-driven (`GetMessageW`), tanpa polling frame 60 fps. Merender tema kustom, wallpaper, teks, emoji berwarna, format WhatsApp, dan thumbnail lewat Direct2D/DirectWrite + WIC.
- **Backend Thread (`src/backend.rs`):** Satu thread Tokio (`current_thread`) menangani koneksi `whatsapp-rust`, sinkronisasi kontak/pin/arsip/mute/riwayat, serta arsip SQLite lokal dengan paginasi malas (`PAGE_SIZE = 40`).
- **Keamanan Lapisan Shell (`src/safety.rs`):** Sanitasi nama file anti-BiDi/path-traversal, *allowlist* ekstensi lampiran (file berbahaya seperti `.exe`/`.bat`/`.ps1` hanya ditunjukkan di Explorer, tidak pernah dieksekusi), serta validasi ketat URL `http://` & `https://`.

---

## Privasi, Batasan & Penafian

- **100% Lokal & Bebas Telemetri:** Tidak ada server perantara, tidak ada analitik, dan tidak ada pengiriman isi pesan ke pihak ketiga. Sesi, konfigurasi tampilan, wallpaper, dan arsip hanya tersimpan di `%LOCALAPPDATA%\WhatsLite`.
- **Tanpa Otomasi / Bot:** WhatsLite dirancang khusus untuk penggunaan pribadi secara manual. Tidak menyediakan fitur auto-reply, pesan terjadwal, broadcast massal, atau API bot agar akun tetap aman dan mematuhi ketentuan WhatsApp.
- **Penafian:** WhatsLite adalah proyek klien open-source independen yang menggunakan pustaka protokol [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) dan **tidak berafiliasi, disponsori, atau didukung oleh WhatsApp LLC maupun Meta Platforms, Inc.**

## Lisensi

Dirilis di bawah lisensi [MIT](LICENSE).
