<p align="center">
  <a href="https://omphalai.xyz"><img src="assets/banner-x.png" alt="OmphalAI" width="100%"></a>
</p>

<p align="center">
  <a href="https://omphalai.xyz">Coba langsung</a> · <a href="https://x.com/OmphalAI">X</a> · <a href="README.md">English</a>
</p>

# OmphalAI

Server AI pribadi untuk beberapa orang atau aplikasi sekaligus, di komputer sendiri. Mesin AI-nya dari [Pythia](https://github.com/PythiaLearning/pythia) (MIT); servernya ditulis ulang. Lihat [NOTICE.md](NOTICE.md) untuk asal kode dan bagian yang diubah.

## Mulai

Kalau kamu memakai berkas zip, program Windows siap pakai ada di folder utamanya, jadi tidak perlu dibangun dulu. Buka PowerShell di folder itu:

```powershell
.\omphalai.exe serve Qwen/Qwen2.5-1.5B-Instruct
```

Dari kode sumber:

```powershell
cargo build --release
```

```powershell
.\target\release\omphalai.exe serve Qwen/Qwen2.5-1.5B-Instruct
```

Model diunduh dari Hugging Face saat pertama kali dipakai, lalu disimpan di `models/`. Folder model sendiri juga bisa dipakai. Halaman server (status langsung, cara menghubungkan aplikasi, dan perintah kunci) ada di `http://localhost:8080`, dan API untuk aplikasi lain di `http://localhost:8080/v1`.

Server memakai kartu grafis kalau ada (untuk model 50 juta bobot ke atas), selain itu prosesor. Paksa dengan `--gpu` atau `--cpu`.

## Pengguna

Selama belum ada kunci, siapa pun di komputer ini bisa memakai server. Begitu kunci pertama dibuat, semua permintaan butuh kunci.

```powershell
.\target\release\omphalai.exe keys add budi --per-minute 30 --per-day 200000 --parallel 2
```

Kunci hanya ditampilkan sekali; yang disimpan hanya hash-nya. Perubahan langsung berlaku tanpa menyalakan ulang server. Beri `--admin` supaya pemegang kunci bisa melihat pemakaian semua orang di halaman status.

## Dibuka ke jaringan

```powershell
.\target\release\omphalai.exe serve Qwen/Qwen2.5-1.5B-Instruct --host 0.0.0.0
```

Server menolak jalan di jaringan kalau belum ada kunci. Lalu lintasnya HTTP biasa tanpa enkripsi: untuk internet, taruh di belakang tunnel atau proxy HTTPS, dan izinkan namanya dengan `--allow-host nama.domain`.

## Dari aplikasi

```python
from openai import OpenAI

client = OpenAI(base_url="http://localhost:8080/v1", api_key="ps-...")
answer = client.chat.completions.create(
    model="any",
    messages=[{"role": "user", "content": "Halo!"}],
)
print(answer.choices[0].message.content)
```

| Alamat | Isi |
|---|---|
| `POST /v1/chat/completions` | percakapan, streaming, tools |
| `POST /v1/completions` | melanjutkan teks |
| `GET /v1/models` | nama model |
| `GET /v1/status` | beban server dan pemakaian hari ini |
| `GET /health` | hidup atau tidak, tanpa kunci |

Satu server memuat satu model; nama model di permintaan tidak diperiksa. Yang belum ada ditolak dengan pesan jelas: embeddings, `response_format` JSON, `tool_choice: required`, `n` lebih dari 1, dan `logprobs`.

## Cara kerjanya

- Satu thread memegang model dan memberi setiap jawaban satu langkah bergiliran, jadi beberapa orang dijawab bersamaan (`--slots`). Kecepatan totalnya terbagi.
- Antrean mendahulukan pengguna yang jawaban berjalannya paling sedikit.
- Percakapan selesai tetap di memori (`--cache-mb`), jadi pertanyaan lanjutan tidak dibaca dari awal. Ingatan ini tidak pernah dibagi antarpengguna.
- Klien yang pergi menghentikan jawabannya. Yang dihitung hanya token yang benar-benar dibuat.
- Isi percakapan tidak pernah ditulis ke log atau disk.

## Kecepatan

RTX 2060 dan prosesor 12 thread, bobot acak seukuran Qwen2.5 0.5B, satu jawaban (`cargo run --release -p pythia-gpu --example size`):

| | Membaca | Menulis |
|---|---|---|
| Kartu grafis, 8-bit, kode Pythia asli | 180 token/s | 1,4 token/s |
| Kartu grafis, 8-bit, di sini | 1.374 token/s | 35,7 token/s |
| Prosesor | 307 token/s | 35,3 token/s |

Model sungguhan, Qwen2.5 1.5B Instruct 4-bit dari Hugging Face:

| | Menulis, satu jawaban | Empat pengguna, total | Kata pertama, pertanyaan ±1.500 token |
|---|---|---|---|
| Kartu grafis | 19,5 token/s | 19,1 token/s | 3,6 detik |
| Prosesor | 14,3 token/s | 13,9 token/s | 14,9 detik |

Supaya model kecil tidak mengulang-ulang, server memakai `repeat_penalty` 1,1. Kalau permintaan membawa `tools`, nilainya 1,0, karena penalti itu membuat model melewatkan panggilan kedua. Aplikasi bisa mengirim nilainya sendiri.

## Halaman dan objek 3D

Halaman server ada di `crates/server/src/status.html`, dan gambar 3D-nya di `scene.js` (WebGL, tanpa pustaka luar). Setiap baris balok yang naik di sekitar batu adalah satu jawaban yang sedang ditulis.

- Model 3D dibuat oleh `assets/build.py`. Hasilnya `assets/scene.blend` (untuk diubah di Blender) dan `crates/server/src/scene.glb` (dipakai halaman):

  ```powershell
  & "C:\Program Files\Blender Foundation\Blender 5.3\blender.exe" -b --factory-startup -P assets\build.py
  ```

  Skrip ini menimpa `scene.blend`, jadi simpan perubahanmu dengan nama lain.
- Semua berkas halaman ikut dimasukkan ke program, jadi bangun ulang server setelah mengubahnya.
- Scroll dihaluskan dengan GSAP (`gsap.js`, ditanam di program jadi tidak butuh internet), diatur di `scroll.js`: roda mouse, tautan menu, dan bagian yang muncul mengikuti guliran. Lama geraknya adalah angka `.95` di sana. "Pause motion" juga mematikannya.
- Dua adegan besar mengikuti scroll: di bagian atas jaring terangkat dari batu, dan di Features satu gambar tetap di layar sambil berganti sesuai langkah yang dibaca (`tale` di `scene.js`).
- Gambar di Connect dan Access juga digerakkan scroll (`scrubs` di `scene.js`), dan alamat serta kunci di contoh kode menyala bergantian.
- Di Status, panel menegak saat digulir (`stand` di `status.html`). Objek di kotak angkanya memakai data server: satu baris balok per jawaban (paling banyak 8) dan satu balok per permintaan yang menunggu (paling banyak 24).
- Logonya objek 3D: kawat emas yang melilit cahaya biru (`mark` di `scene.js`). Ia berputar saat halaman dibuka, saat digulir, dan saat disentuh penunjuk; kalau diam tidak memakai kartu grafis. Gambar diamnya ada di `assets/logo.png` (1024 px, latar transparan) dan `crates/server/src/icon.png` (ikon tab, di lingkaran putih).
- Latar seluruh halaman adalah aurora yang bergerak pelan (`#aurora` di `status.html`), dengan biru dari grafik data dan perunggu dari objek 3D. Ia digambar seperempat ukuran, sekitar 24 kali per detik, supaya ringan. Kekuatannya diatur di baris `alpha`: angka pertama untuk mode hitam, kedua untuk putih.
- Ada mode hitam (bawaan) dan putih, dengan tombol bulan/matahari di kanan atas; browser itu mengingat pilihannya. Warna halaman ada di dua blok `:root` di `status.html`, dan pencahayaan 3D untuk mode putih memakai `day` di `scene.js`.
- Animasi selalu menyala, juga kalau animasi Windows dimatikan. Tombol "Pause motion" di halaman menghentikannya, dan browser itu mengingat pilihannya.
- Animasi bagian atas memakai kartu grafis yang sama dengan model: di RTX 2060 kecepatan menulis turun dari 22,6 ke 20,6 token/detik selama terlihat. Kalau digulir lewat atau tabnya disembunyikan, animasi itu berhenti.

## Tes

```powershell
cargo test --workspace --features pythia-core/parallel,pythia-core/chat
```

Termasuk perbandingan kartu grafis dengan prosesor di semua format bobot.

**Membangun di Windows:** toolchain Rust `x86_64-pc-windows-gnu` cukup, tanpa Visual Studio. Ia butuh `dlltool.exe` di PATH: salin `llvm-ar.exe` dari `rustup component add llvm-tools` dengan nama itu. Linker-nya sudah diatur di `.cargo/config.toml`.
