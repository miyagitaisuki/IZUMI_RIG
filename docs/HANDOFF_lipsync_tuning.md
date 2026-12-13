# HANDOFF — Hiệu chỉnh lip-sync nguyên âm trên máy có AivisSpeech

Dành cho phiên Claude chạy **trên máy thật** (có AivisSpeech Engine, có loa/tai nghe).
Phiên cloud trước không có engine và không nghe được, nên chưa làm được các việc dưới đây.

## 1. Bối cảnh ngắn

- Repo `miyagitaisuki/IZUMI_RIG`, Rust workspace. Lip-sync dùng một schema viseme chung
  (`A/I/U/E/O/Sil` + `mouth_open_y` + `mouth_form`) với hai nguồn:
  - Real-time (`talk-bridge`): `PcmLipSyncAnalyzer` + `VowelEstimator` (LPC formant, F1/F2).
  - Offline (`studio-adapter`): `VisemeTimeline` (từ `/audio_query`) **hoặc** `wav_lipsync`
    (chạy estimator trên WAV đã render).
- **AivisSpeech không có timing thật**: đã đo trên cả 4 giọng, `vowel_length = 0.0`,
  `consonant_length = 0.0/null`. Vì vậy Podcast (PR-01/PR-07) dùng đường **WAV**:
  `WavAudio::parse` → `lipsync_frames_from_wav` hoặc
  `remotion::render_wav_sequence_sha256`. `VisemeTimeline` giữ cho engine khác.
- Fixture thật đã có trong repo: `tests/fixtures/voices/` (4 giọng nagi/izumi/hana/fumi;
  xem `README.md` và `manifest.json` ở đó: engine 1.2.0, 44100 Hz, 16-bit mono).

## 2. Kết quả đo hiện tại (đây là vấn đề cần giải quyết)

Công cụ đo: `crates/izumi-studio-adapter/examples/vowel_report.rs` (PR #20).

```bash
unset CARGO_TARGET_DIR   # tránh đổ artifact vào target của IZUMI_STUDIO_RUST
cargo run --release -p izumi-studio-adapter --example vowel_report
cargo run --release -p izumi-studio-adapter --example vowel_report -- --decimate 4
```

Kết quả (60 file nguyên âm kéo dài, bỏ 0,1 s đầu/cuối, cửa sổ 40 ms hop 10 ms):

| Điều kiện | Cửa sổ có kết quả | Độ chính xác tổng |
|---|---|---|
| 44,1 kHz nguyên bản | ~320 / ~2000 | 36,6% |
| hạ mẫu ×4 (11,025 kHz) | ~1930 / ~2000 | 40,5% |

Theo giọng (11 kHz): **nagi** あいうお 87–95%, え 45% (nhầm sang い);
**fumi** (F0 142 Hz) rất không đều (あ 100%, う 0%, お 12%);
**hana** (F0 266 Hz) 6–47%; **izumi** (F0 256 Hz) 0–70%.

Nguyên nhân đã xác định:
1. `LPC_ORDER = 18` cố định → ở 44,1 kHz không đủ cực dưới 4 kHz. Cần hạ mẫu về ~11 kHz.
2. `F1_RANGE = (250, 950)` trong `crates/izumi-avatar-core/src/vowel.rs` → F1 của あ ở hana/izumi
   khoảng 1000 Hz, nằm ngoài vùng tìm (estimator báo 300 Hz cho あ của izumi).
3. F0 > ~250 Hz: khoảng cách hài âm ≈ khoảng cách formant → LPC bám vào hài âm.
   (Đã ghi trong doc của `vowel.rs`: chỉ đáng tin tới F0 ~250 Hz.)
4. `PROTOTYPES` (a 750/1250, i 320/2300, u 350/1350, e 500/1950, o 500/900) chỉnh theo
   nguyên âm **tổng hợp**, chưa theo giọng TTS thật.

## 3. Việc cần làm (theo thứ tự)

**Bước A — sửa chắc chắn đúng, rồi đo lại**
1. Thêm hạ mẫu (low-pass + decimate về ~11 kHz) vào đường `wav_lipsync`
   (hoặc ngay trong `VowelEstimator` nếu sr > 16 kHz). Không đổi hành vi ở 24 kHz mà test
   hiện có đang dựa vào.
2. Mở `F1_RANGE` lên ~1200 Hz; kiểm tra `GRID_*` (lưới 200–3200 Hz) còn đủ.
3. Chạy lại `vowel_report`, ghi bảng trước/sau vào PR.

**Bước B — nếu A chưa đủ (mục tiêu gợi ý: ≥ 80% mỗi nguyên âm, mỗi giọng)**
- Bảng `PROTOTYPES` riêng theo giọng (hoặc theo dải F0), chọn bằng trung bình ≥ 3 take
  (`/synthesis` không tái lập từng bit nên không tune trên 1 file).
- Cân nhắc cepstrum/MFCC nếu giọng F0 > 250 Hz vẫn kém (người dùng ban đầu đề nghị MFCC).
- Thêm test hồi quy dùng fixture (độ chính xác tối thiểu theo giọng), không dùng ngưỡng
  nới lỏng để cho xanh.

**Bước C — nghe thật và đối chiếu (chỉ làm được trên máy có engine)**
1. Dựng engine: `http://127.0.0.1:10101` (AivisSpeech Engine 1.2.0).
   Kiểm tra: `curl http://127.0.0.1:10101/version`.
2. Sinh thêm mẫu **câu thật** (không chỉ nguyên âm kéo dài), ví dụ lời podcast của Nagi:
   `POST /audio_query?text=...&speaker=<id>` → `POST /synthesis?speaker=<id>`
   (body = audio_query JSON, trả WAV). Speaker id có trong `manifest.json`
   (izumi 1431611904, fumi 606865152, hana 1325133120, nagi 317489376).
3. Chạy `render_wav_sequence_sha256` hoặc `lipsync_frames_from_wav` trên câu đó, xuất
   `viseme`/`mouth_open_y`/`mouth_form` theo từng frame ra CSV, **nghe WAV và so với
   viseme từng khung** (đặc biệt え, お, và đoạn nối giữa các mora).
4. Ghi lại chỗ lệch bằng thời điểm (giây) + viseme mong đợi/thực tế → dùng làm test.

## 4. Ràng buộc đã chốt (đừng phá)

- Không đưa secret vào CLI flag: API key chỉ qua biến môi trường `GEMINI_API_KEY`.
- Thread audio real-time: không khoá, không cấp phát ở đường nóng (`rtrb` + atomics).
- Lib không được panic, parse dữ liệu ngoài phải fail-closed (xem `wav_lipsync.rs`).
- Workspace lints cấm `unwrap` trong test (dùng `expect`). MSRV thật là **1.88**.
- Kiểm tra trước khi push: `cargo fmt --all`,
  `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`,
  `cargo +1.88.0 check --locked --workspace --all-targets`, `cargo deny check`,
  `node --test crates/izumi-talk-bridge/ui/p2l_bridge.test.mjs`.
- `deny.toml` đang ignore `RUSTSEC-2026-0344` (ruzstd 0.8.3, kéo bởi `p2l-runtime` ghim rev
  `f4aa42b…`). Gỡ khi nâng `p2l-runtime` lên bản dùng ruzstd ≥ 0.9.1.
- Giấy phép fixture: izumi/fumi/hana ACML 1.0 (fumi phải ghi nguồn); nagi là model riêng.
- PR để draft; người dùng tự đánh dấu ready và merge.

## 5. File cần đọc trước

- `crates/izumi-avatar-core/src/vowel.rs` (estimator, `PROTOTYPES`, `F1_RANGE`, `LPC_ORDER`)
- `crates/izumi-avatar-core/src/lipsync.rs` (trộn estimate với bộ cũ theo confidence)
- `crates/izumi-studio-adapter/src/wav_lipsync.rs`, `remotion.rs`, `audio_query.rs`
- `crates/izumi-studio-adapter/examples/vowel_report.rs`
- `tests/fixtures/voices/README.md`, `manifest.json`

## 6. Cách báo cáo kết quả

Mỗi vòng: bảng `vowel_report` trước/sau, danh sách khung lệch nghe được (giây, mong đợi vs
thực tế), và quyết định còn mở. Mục tiêu cuối: bạn nghe một đoạn podcast render ra và thấy
miệng khớp, không chỉ số liệu đẹp.

## 7. Kết quả Bước C — Nagi podcast thực tế (2026-12-13)

- **Engine:** AivisSpeech `1.2.0` (`http://127.0.0.1:10101`), speaker `NAGI` (`317489376`, style `ノーマル`).
- **Thông số tổng hợp đạt nghiệm thu nghe:** `speedScale = 0.90`, `pauseLengthScale = 1.6`, `tempoDynamicsScale = 1.25` (kèm ngắt cụm bằng `、`; `speedScale = 1.0` mặc định đọc hơi dính và ngang).
- **Đối chiếu 30 fps (`DEFAULT_VISEME_SMOOTHING_RADIUS = 1`):**
  - `Sil` khớp đúng dấu ngắt câu; bộ lọc 3-frame giảm nhiễu giật 1 khung từ 40 xuống 15 trên mẫu `8.33s` (và tách mượt trên mẫu `9.72s`).
  - Cụm khớp tốt: `こんにちは` (`O → ... → A`), `お礼の言葉から` (`O → E → U → O → A`).
  - Điểm lệch còn mở để tune sâu hơn: `5.77–6.37s` ở cụm `練習しましょう` vẫn bị kẹt ở `E` (18 khung) do `NAGI.mean[3]` (`E`) nằm gần gốc tọa độ cepstrum khi gặp âm xát `しゅ/しょ`; đuôi `です。` vô thanh (`9.27–9.47s`) nghiêng về `E` nhẹ (`max_open = 0.21`).
