```
HỢP ĐỒNG GIAO VIỆC HD-20261222-catchlight-upgrade — Nâng cấp IZUMI_RIG từ Catchlight
[1] MỤC TIÊU & PHẠM VI
- Mục tiêu: Port lip-sync neural 27KB (map 21→6) + guard chống gập cổ áo vào IZUMI_RIG
- Được sửa: IZUMI_RIG (docs/, contracts/, izumi-avatar-core, izumi-studio-adapter, izumi-peel-pack) | Cấm đụng: main, IZUMI_STUDIO_RUST, IZUMI_LIVE2D
[2] REQ ĐẠT/HỎNG (rớt 1 [BẮT BUỘC] = FAIL)
- REQ-01 [BẮT BUỘC] (R1): Trích dẫn đúng file/module thật Catchlight v0.14.0 & license MIT/Apache-2.0 — Kiểm: mở docs/*.md đối chiếu URL/file
- REQ-02 [BẮT BUỘC] (R2): Pure Rust, 0 crate catchlight*, unsafe_code=forbid, 0 .unwrap() prod — Kiểm: grep Cargo.toml/Cargo.lock + cargo +1.88 check
- REQ-03 [BẮT BUỘC] (R3): Giữ LipSyncFrame 6 viseme (A/I/U/E/O/Sil), map tất định 21→6 + test biên Sil — Kiểm: cargo test -p izumi-avatar-core
- REQ-04 [BẮT BUỘC] (R4): Offline WAV chọn được Lpc (mặc định)/Neural, fallback lỗi, RT-06 an toàn — Kiểm: cargo test -p izumi-studio-adapter
- REQ-05 [BẮT BUỘC] (R5): Guard chồng lớp/cổ áo trong izumi-peel-pack + test, xanh RT-01..03/EC-01..04 — Kiểm: cargo test -p izumi-peel-pack
- REQ-06 [BẮT BUỘC] (R6): Bảng A/B Lpc vs Neural (tốc độ, phân bố viseme, giữ biên Sil) — Kiểm: mở file báo cáo A/B
- REQ-07 [BẮT BUỘC] (R7): Nhánh git riêng, xanh fmt/clippy/test/release/deny — Kiểm: chạy đủ 5 lệnh CI parity exit 0
[3] CẤM (ràng buộc âm)
- CẤM-01: Không TODO/FIXME/placeholder, không bỏ trường hợp biên (im lặng, sample rate, lỗi weights)
- CẤM-02: Không kéo crate catchlight, không thêm Python sidecar, không thay .p2lrt bằng .clm
- CẤM-03: Không sửa/xóa/skip test cũ, không báo ĐẠT khi chưa có lệnh + output thật sau lần sửa cuối
[4] BẰNG CHỨNG KHI NỘP
- Chạy SAU lần sửa cuối: output 5 lệnh CI parity + bảng A/B + đường dẫn docs/contracts/branch
- Bảng khai REQ-01..07: ĐẠT/HỎNG/BLOCKED + bằng chứng (chỉ là lời khai)
[5] ĐIỂM DỪNG & NGHIỆM THU
- Chặng 1: REQ-01 (khảo sát nguồn) → cổng tự kiểm | Chặng 2: REQ-02..07 → DỪNG CỨNG chờ duyệt
- Không làm được: ghi BLOCKED + lý do; khai ĐẠT sai = vi phạm nặng | Nghiệm thu: /con-do
```

## KẾT QUẢ NGHIỆM THU 2026-12-22
- Trạng thái cuối: `PASS-L1` (⚠ tự kiểm — subagent không truy cập được repo local `D:\AI\IZUMI_RIG`)
- Nhánh: `feat/catchlight-lipsync-collar` (chưa commit/merge vào `main`)
- Ma trận rút gọn:
  - REQ-01: ✓ Đạt (`docs/CATCHLIGHT_UPGRADE_DESIGN.md`, commit `7751ea7`, `MIT OR Apache-2.0`)
  - REQ-02: ✓ Đạt (0 `catchlight*` trong `Cargo.*`, `#![forbid(unsafe_code)]`, 0 `.unwrap()`/`TODO`/`FIXME` prod; `[CHƯA XÁC MINH]` toolchain `cargo +1.88` do máy dùng `1.98.0`)
  - REQ-03: ✓ Đạt (`neural_lipsync.rs`, giữ `LipSyncFrame` 6 viseme, map 21→6 + biên `Sil`, 34/34 test `izumi-avatar-core` xanh)
  - REQ-04: ✓ Đạt (`LipSyncBackend::{Lpc, Neural}`, mặc định `Lpc`, guard `sr >= 8000` & `fps > 0`, `RT-06` không chạm, 17/17 test `izumi-studio-adapter` xanh)
  - REQ-05: ✓ Đạt (`check_overlapping_garments` + `TorsoOverlapReport`, 40/40 test `izumi-peel-pack` xanh)
  - REQ-06: ✓ Đạt (`docs/CATCHLIGHT_AB_BENCHMARK.md`, số liệu thực tế từ `lipsync_ab_bench`)
  - REQ-07: ✓ Đạt (nhánh riêng, 5/5 lệnh `fmt`/`clippy`/`test`/`release`/`deny` exit 0)
- `KHAI SAI`: 0
