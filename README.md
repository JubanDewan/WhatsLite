<p align="center">
  <img src="docs/assets/banner.png" alt="WhatsLite — Ultra-Lightweight Native WhatsApp Client for Windows" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Version-0.5.0-00A884?style=flat-square" alt="Version 0.5.0" />
  <img src="https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-1E2630?style=flat-square&logo=windows" alt="Windows 10/11 x64" />
  <img src="https://img.shields.io/badge/Built%20with-Rust%20%2B%20Win32%20Direct2D-1E2630?style=flat-square&logo=rust" alt="Rust + Win32 Direct2D" />
  <img src="https://img.shields.io/badge/External%20DLLs-0-00A884?style=flat-square" alt="Zero External DLLs" />
  <img src="https://img.shields.io/badge/License-MIT-1E2630?style=flat-square" alt="MIT License" />
</p>

<p align="center">
  <strong>Klien WhatsApp desktop native untuk Windows yang super ringan — tanpa Electron, tanpa WebView2, tanpa telemetri.</strong><br />
  Dirancang agar tetap responsif di laptop spesifikasi rendah (RAM 4 GB) dengan konsumsi memori ~13,6 MB aktif, <strong>Auto-Trim RAM saat di System Tray</strong>, dan 0% CPU saat idle.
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
  <img src="docs/assets/screenshot-chat.png" alt="Tampilan utama WhatsLite v0.5.0 dengan tombol Setting di pojok kanan atas, stiker WebP transparan, indikator pesan sementara, kartu View Once, dan badge @ mention di sidebar" width="92%" />
  <br />
  <sub><em>Tampilan utama WhatsLite v0.5.0 (mode demo offline) — header rapi dengan tombol <strong>Setting</strong> terpusat di pojok kanan atas, stiker WebP transparan, indikator timer <strong>Pesan sementara</strong>, kartu <strong>Foto sekali lihat</strong>, badge <strong>@</strong> di sidebar, chip filter chat, dan centang terbaca.</em></sub>
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-gallery.png" alt="Panel Galeri Media, Dokumen, dan Tautan per chat di WhatsLite v0.5.0" width="100%" />
      <br />
      <sub><strong>Panel Galeri Media, Dokumen & Tautan</strong> — akses langsung seluruh foto, dokumen, dan link di chat aktif dari query SQLite lokal tanpa scroll panjang (memori dilepas ke 0 KB saat ditutup).</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-mention.png" alt="Popup Mention @Anggota di grup dengan navigasi keyboard ringan di WhatsLite v0.5.0" width="100%" />
      <br />
      <sub><strong>Mention <code>@Anggota</code> di Grup & Badge <code>@</code></strong> — ketik <code>@</code> di grup untuk menandai anggota lewat popup Direct2D ringan (<code>↑↓</code> + <code>Enter</code>/<code>Tab</code>) lengkap dengan penandaan <code>@</code> di daftar chat.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-theme.png" alt="Kustomisasi tema OLED, warna aksen Ocean Blue, dan wallpaper gambar area chat di WhatsLite" width="100%" />
      <br />
      <sub><strong>Kustomisasi Tema, Warna & Wallpaper</strong> — diakses dari menu <strong>Setting</strong>: mode <strong>OLED Hitam Pekat</strong> + aksen <strong>Ocean Blue</strong> (atau warna bebas) + wallpaper gambar area chat via Windows WIC.</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/screenshot-photo.png" alt="Pratinjau foto lazy di dalam bubble chat dan wallpaper pola prosedural 0 KB RAM" width="100%" />
      <br />
      <sub><strong>Pratinjau Foto Lazy & Pola Wallpaper 0 KB RAM</strong> — thumbnail foto di dalam bubble (cache LRU maks. 8 bitmap) di atas latar <strong>Pola Halus</strong> Direct2D tanpa tekstur gambar.</sub>
    </td>
  </tr>
</table>

<p align="center">
  <img src="docs/assets/screenshot-installer.png" alt="Installer GUI native Win32 WhatsLite Setup 0.5.0" width="460" />
  <br />
  <sub><strong>Installer Native Win32 (4,75 MB)</strong> — per-user tanpa hak Administrator, terdaftar di Installed Apps & dilengkapi uninstaller bersih.</sub>
</p>

---

## Fitur Utama

### Header Ringkas & Menu `Setting` Terpusat
- **Tombol `Setting` di Pojok Kanan Atas:** Menyatukan **Always-on-Top (`Ctrl+T`)**, **Sembunyikan ke Tray (`Ctrl+M`)**, **Tema & Warna**, **Wallpaper Area Chat**, **Ukuran Huruf (`80%–150%`)**, serta **Putuskan Tautan / Tautkan QR** dalam satu menu popup native Win32 (**0 KB RAM tambahan**). Header percakapan tetap bersih dan lega (`Cari`, `Galeri`, `+ File`, `Setting`).
- **Kustomisasi Warna & Tema:** 4 mode tema (**Otomatis**, **Gelap**, **Terang**, **OLED Hitam Pekat**), 7 preset warna aksen, dan **pemilih warna bebas native Windows** (`ChooseColorW`) yang menurunkan warna bubble & kontras teks otomatis.
- **Wallpaper Area Chat Hemat RAM:** Pilihan **Warna Polos**, **Pola Halus** (prosedural Direct2D, **0 KB RAM**), atau **Pilih Foto Wallpaper...** (di-resize otomatis via WIC maks. `1280×800` PNG dengan kontrol peredupan `20%`–`80%`).

### Stiker, Galeri Chat, Privasi & Grup (Baru di v0.5.0)
- **Tampilan Stiker WebP Native (Hemat RAM):** Mendukung stiker WhatsApp `.webp` (statis maupun pratinjau frame pertama stiker animasi) dengan transparansi alpha penuh lewat decoder pure-Rust ultra-kecil (`image-webp`, **0 DLL eksternal** — tetap jalan di Windows 10/11 tanpa ekstensi WebP Store). Stiker diunduh malas maksimal 4 terbaru di chat aktif, di-decode pada ukuran ringkas (`148×148` px, ~87 KB/stiker), berbagi cache LRU maks. **8 bitmap**, dan langsung dilepas saat ke tray.
- **Panel Galeri Media, Dokumen & Tautan (`Galeri`):** Tombol ringkas di header untuk menelusuri semua **Media** (Foto/Video), **Dokumen**, dan **Tautan** di percakapan aktif langsung dari SQLite lokal, lengkap dengan tombol `↗` untuk melompat ke pesan aslinya. Seluruh daftar langsung dibebaskan (`shrink_to_fit`) saat panel ditutup.
- **Indikator Pesan Sementara & Media View Once:** Menampilkan badge **`⏱ Pesan sementara 24 jam / 7 hari / 90 hari`** di header saat chat memakai timer hapus otomatis, serta kartu khusus **`① Foto/Video/Audio sekali lihat`** tanpa menyimpan thumbnail atau file ke disk/RAM.
- **Mention `@Anggota` di Grup & Badge `@` di Sidebar:** Ketik **`@`** di grup untuk memunculkan popup ringan daftar anggota grup (pilih dengan `↑`/`↓` lalu `Enter`/`Tab` atau klik) yang mengirim tag mention resmi WhatsApp (`mentioned_jid`). Grup yang menyebut Anda menampilkan badge **`@`** jelas di sidebar.

### Navigasi, Media & Efisiensi Harian
- **Filter Cepat, Pin, Mute, Arsip & Draft:** Chip filter instan (`Semua`, `Belum`, `Grup`, `Arsip`), klik kanan chat untuk **Pin (`📌`)**, **Bisukan (`🔇`)**, **Arsipkan**, atau **Tandai Belum/Sudah Dibaca** (sinkron dua arah dengan HP), plus **Draft otomatis** per chat.
- **Pemisah Tanggal, Lompat ke Bawah (`↓`), Klik Kutipan, `Ctrl+F`, `Ctrl+N` & `Saya`:** Navigasi percakapan cepat lengkap dengan pencarian di dalam chat, mulai chat dari nomor HP (`08...` → `628...`), dan tombol 1-klik **Pesan ke Diri Sendiri**.
- **Paste Screenshot (`Ctrl+V`) & Drag-and-Drop Multi-File:** Tempel tangkapan layar (`Win+Shift+S`) atau seret hingga 10 file sekaligus ke bar pratinjau + caption sebelum dikirim.
- **Edit, Hapus, Centang Terbaca, Format Teks & Link:** Mendukung Edit, Hapus untuk saya/semua, centang biru real-time, indikator mengetik, format `*tebal*`/`_miring_`/`~coret~`/`` `kode` ``, emoji berwarna, serta tautan `https://` tervalidasi.
- **Auto-Trim RAM di System Tray & Auto-Reconnect Pasca Sleep:** Melepas cache thumbnail + wallpaper dan memangkas *Working Set* saat disembunyikan ke tray, serta memulihkan koneksi otomatis saat Windows bangun dari Sleep/Hibernate (`WM_POWERBROADCAST`).

---

## Performa Terukur

Diukur langsung pada rilis **WhatsLite v0.5.0** (`x86_64-pc-windows-gnu`, `opt-level = "z"`, LTO, stripped):

| Metrik | WhatsLite v0.5.0 | Klien Berbasis Electron / WebView (Umum) |
| :--- | :--- | :--- |
| **Ukuran Installer** | **4,75 MB** (`WhatsLite-Setup-0.5.0.exe`) | ~80 – 150 MB |
| **Ukuran Binary `.exe`** | **9,68 MB** (tunggal, portabel) | ~200 – 450 MB terpasang |
| **Konsumsi RAM Aktif (Private)** | **~13,6 MB** *(+0,6 MB saat Galeri terbuka; ~17 MB dgn wallpaper HD)* | ~300 – 700+ MB |
| **Konsumsi RAM di System Tray** | **Auto-Trim** (`SetProcessWorkingSetSize` + lepas seluruh cache bitmap) | ~150 – 400+ MB |
| **Konsumsi CPU saat Idle** | **0%** (event-driven `GetMessageW`) | 1 – 5% |
| **Dependensi DLL Eksternal** | **0** (hanya DLL bawaan Windows) | Bundel Chromium + Node.js |
| **Cache Bitmap Aktif** | Maks. **8 bitmap** (foto + stiker + galeri) + **1 wallpaper** (dilepas di tray) | Tidak dibatasi / browser heap |

---

## Instalasi

### 1. Menggunakan Installer Windows (Disarankan)
1. Unduh `WhatsLite-Setup-0.5.0.exe` dari halaman **Releases**.
2. Jalankan installer — **tidak memerlukan hak Administrator (tanpa UAC)**, terpasang rapi di `%LOCALAPPDATA%\Programs\WhatsLite`.
3. Pilih opsi shortcut Start Menu, Desktop, atau autostart saat Windows menyala, lalu klik **Pasang**.

Untuk instalasi otomatis (*silent*):
```powershell
.\WhatsLite-Setup-0.5.0.exe --silent
```
Opsi CLI tambahan: `--dir <folder>`, `--no-shortcuts`, `--no-launch`, `--no-register`.

### 2. Mode Portabel / Mode Demo Offline
Jalankan langsung `whatslite.exe`, atau coba seluruh antarmuka (stiker WebP, View Once, Galeri, `@mention`, dan tema) tanpa menautkan akun WhatsApp:
```powershell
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
| `Esc` | Tutup popup `@mention`, pencarian, Galeri, chat baru, mode edit, file staged, atau balasan |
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
# Jalankan seluruh unit test (24 test offline)
cargo test

# Build executable rilis teroptimasi -> target\release\whatslite.exe
cargo build --release
```

### Membangun Installer (`dist\WhatsLite-Setup-0.5.0.exe`)
Satu perintah berikut membangun `whatslite.exe`, `whatslite-uninstall.exe`, mengompres payload dengan DEFLATE, lalu menyusun installer native Win32:
```powershell
powershell -ExecutionPolicy Bypass -File packaging\build-installer.ps1
```
*(Tersedia juga resep opsional Inno Setup 6 di [packaging/whatslite.iss](packaging/whatslite.iss) bila ingin memaketkan menggunakan `iscc`.)*

---

## Arsitektur

```mermaid
flowchart LR
    UI["Win32 Event Loop<br/>Direct2D + DirectWrite + WIC + WebP<br/>(0% Idle CPU, LRU 8 Bitmaps, Auto-Trim Tray)"]
    Waker["Win32 PostMessage Waker"]
    Worker["Single-Thread Tokio Worker<br/>(backend.rs)"]
    WA["whatsapp-rust<br/>(Protokol E2E WhatsApp)"]
    DB[("SQLite Archive (WAL)<br/>%LOCALAPPDATA%\\WhatsLite")]

    UI -- "BackendCmd (mpsc)" --> Worker
    Worker -- "UiEvent + Waker" --> Waker --> UI
    Worker <--> WA
    Worker <--> DB
```

- **UI Thread (`src/ui/`):** 100% event-driven (`GetMessageW`), tanpa polling frame 60 fps. Merender menu `Setting`, panel `Galeri`, popup `@mention`, stiker WebP alpha, tema kustom, wallpaper, teks berformat, dan thumbnail lewat Direct2D/DirectWrite + WIC + `image-webp`.
- **Backend Thread (`src/backend.rs`):** Satu thread Tokio (`current_thread`) menangani koneksi `whatsapp-rust`, sinkronisasi kontak/grup/pin/arsip/mute/timer/riwayat, unduh stiker & lampiran terbatas, serta arsip SQLite lokal dengan paginasi malas (`PAGE_SIZE = 40`).
- **Keamanan Lapisan Shell (`src/safety.rs`):** Sanitasi nama file anti-BiDi/path-traversal, *allowlist* ekstensi lampiran, proteksi media View Once agar tidak pernah disimpan ke disk, serta validasi ketat URL `http://` & `https://`.

---

## Privasi, Batasan & Penafian

- **100% Lokal & Bebas Telemetri:** Tidak ada server perantara, tidak ada analitik, dan tidak ada pengiriman isi pesan ke pihak ketiga. Sesi, konfigurasi tampilan, wallpaper, stiker tercache, dan arsip hanya tersimpan di `%LOCALAPPDATA%\WhatsLite`.
- **Tanpa Otomasi / Bot:** WhatsLite dirancang khusus untuk penggunaan pribadi secara manual. Tidak menyediakan fitur auto-reply, pesan terjadwal, broadcast massal, atau API bot agar akun tetap aman dan mematuhi ketentuan WhatsApp.
- **Penafian:** WhatsLite adalah proyek klien open-source independen yang menggunakan pustaka protokol [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) dan **tidak berafiliasi, disponsori, atau didukung oleh WhatsApp LLC maupun Meta Platforms, Inc.**

## Lisensi

Dirilis di bawah lisensi [MIT](LICENSE).
