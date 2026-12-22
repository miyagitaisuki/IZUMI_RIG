# Thiết kế nâng cấp `IZUMI_RIG` từ `hyperlogue/catchlight` (v0.14.0)

- **Hợp đồng áp dụng:** `contracts/HD-20261222-catchlight-upgrade.md` (`REQ-01..REQ-07`)
- **Nguồn đối chiếu đã xác minh:** `https://github.com/hyperlogue/catchlight` (commit `7751ea753247b58c37532001e42f94765db2b7c3`, ngày truy cập `2026-12-22`)
- **Giấy phép nguồn:** `MIT OR Apache-2.0` (`LICENSE-MIT`, `LICENSE-APACHE`) — tương thích hoàn toàn với `IZUMI_RIG` (`MIT`) và `cargo deny`.

## 1. Lip-sync neural 27 KB (`REQ-01`, `REQ-02`, `REQ-03`, `REQ-04`)

### Tệp gốc đã kiểm chứng trong Catchlight
- `crates/catchlight-extension-expressions/src/lipsync/fft.rs` (3,227 bytes) — Radix-2 iterative FFT không phụ thuộc crate ngoài.
- `crates/catchlight-extension-expressions/src/lipsync/fitted.rs` (6,938 bytes) — MLP 32 Mel bands + hiss (>3 kHz) + loudness/peak × 4 hop context (`136 -> 48 tanh -> 4`), softmax với ngưỡng `CERTAIN = 0.9`.
- `crates/catchlight-extension-expressions/src/lipsync/mod.rs` (14,547 bytes) — Window Hann ~40 ms, `Loudness` thích ứng sàn ồn, smoothing attack/release/blend.
- `crates/catchlight-extension-expressions/src/lipsync/shapes.bin` (27,224 bytes) — Trọng số float32 little-endian nhúng tĩnh qua `include_bytes!`.

### Lưu ý kỹ thuật quan trọng (trung thực từ mã nguồn thật)
- `README.md` của Catchlight nêu *"21 lip-sync visemes"* cho toàn bộ model nhân vật auto-rig, nhưng bản thân mạng neural 27 KB (`shapes.bin`) xuất **4 hình miệng âm học** (`ae` / open, `iy` / wide, `uw` / round, `ss` / fricative), được huấn luyện trên giọng tổng hợp **tiếng Anh và tiếng Trung** ở hop `512 / 24 kHz` (`21.33 ms`).
- Trong `IZUMI_RIG`, ta giữ nguyên schema `LipSyncFrame` 6 viseme (`A/I/U/E/O/Sil`) qua `crates/izumi-avatar-core/src/neural_lipsync.rs`:
  - `map_shapes_to_viseme`: ánh xạ tổ hợp 4 shape + `open_level` về 6 viseme.
  - `map_viseme_21_to_izumi`: ánh xạ tất định đủ 21 nhãn viseme chuẩn (`sil`, `PP`, `FF`, `TH`, `DD`, `kk`, `CH`, `SS`, `nn`, `RR`, `aa`, `E`, `I`, `O`, `U`, và biến thể Catchlight).
- Ở `crates/izumi-studio-adapter/src/wav_lipsync.rs`, thêm `LipSyncBackend::{Lpc, Neural}` (mặc định `Lpc`) và hàm `lipsync_frames_from_wav_with_backend`. Đường realtime `PcmLipSyncAnalyzer` (`RT-06`) giữ nguyên để bảo toàn độ trễ barge-in `3–5 ms`.

## 2. Chống gập cổ áo / chồng lớp trang phục (`REQ-05`)

### Tệp gốc đã kiểm chứng trong Catchlight
- Commit `7751ea753247b58c37532001e42f94765db2b7c3` (`auto-rig: keep overlapping garments from folding the collar`):
  - `crates/catchlight-auto-rig/src/rig/frame.rs` (`measure`, `chest_guide`)
  - `crates/catchlight-auto-rig/src/rig/build.rs` (`split_at_height`)

### Cơ chế đưa vào `IZUMI_RIG`
- Khi lớp dưới (`bottomwear` / `pelvis`) vươn cao lên ngang ngực/cổ áo dưới lớp áo khoác (`lower.y0 < shoulder_y + face_height * 0.5 && upper.y1 < lower.y1`), lấy `lower.y0` làm `waist_y` sẽ nén thân ngắn hơn chiều sâu chiếu và làm lật tam giác/gập cổ áo khi xoay.
- `crates/izumi-peel-pack/src/manifest.rs` bổ sung `TorsoOverlapReport` và `check_overlapping_garments(&LayoutManifest) -> Option<TorsoOverlapReport>` để phát hiện sớm hiện tượng này và trả về `safe_waist_y = upper.y1` kèm `chest_guide_y` (không làm gãy bất kỳ test `RT-01..03`/`EC-01..04` nào).

## 3. Ranh giới giấy phép & Không kéo phụ thuộc
- Không thêm bất kỳ crate `catchlight*` nào vào `Cargo.toml`/`Cargo.lock`.
- Không thêm Python sidecar.
- Không thay thế `.p2lrt` / `p2l-runtime`.
- Giữ nguyên `#![forbid(unsafe_code)]`, MSRV Rust `1.88+`, `0 .unwrap()` ở code sản xuất.
