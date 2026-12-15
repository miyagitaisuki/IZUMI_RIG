HỢP ĐỒNG GIAO VIỆC HD-20261215-rig-cu-dong-da-dang — Rig 2.5D Đa Dạng Cử Động (Không Locomotion)
[1] MỤC TIÊU & PHẠM VI
- Mục tiêu: Rig 2.5D tối đa cử động (trừ đi lại) cho 4 nhân vật (Izumi, Fumi, Hana, Nagi) dùng chung Studio & Talk.
- Được sửa: D:\AI\IZUMI_RIG\**; D:\AI\izumi-rig-work\** | Cấm đụng: repo khác khi chưa tới bước tích hợp.
[2] REQ ĐẠT/HỎNG (rớt 1 [BẮT BUỘC] = FAIL)
- REQ-01 [BẮT BUỘC] (R1): 4/4 nhân vật đủ see-through (PSNR≥22dB, -r/-l cân), packed/layout.json, .moc3/.cmo3 — Kiểm: dir rigged\* + log PSNR.
- REQ-02 [BẮT BUỘC] (R2): 5 tay Hard Mask (rest/open/point/count/chin), ΔE<3.0, khuỷu≤90°, p2l_pose_show sạch — Kiểm: ảnh 5 pose + test RT-05.
- REQ-03 [BẮT BUỘC] (R3): expressions_e01_e10.json đủ 10 E01..E10 kích hoạt đúng, không fallback E01 — Kiểm: đọc JSON + test RT-09.
- REQ-04 [BẮT BUỘC] (R4): ≥12 clips/4 tầng (idle/Blink/look_at/bounce/sigh/turn/lean/hand/nod/tilt×2/shake), tắt P2L_BREATH, 0 locomotion — Kiểm: đếm clip + RT-04.
- REQ-05 [BẮT BUỘC] (R5): Sạch clippy & test workspace (RT-01..07, RT-09), 0 unsafe, 0 Python runtime — Kiểm: unset CARGO_TARGET_DIR && cargo clippy/test.
- REQ-06 [BẮT BUỘC] (R6): Prototype 1 nhân vật trước khi nhân bản; chạy Studio (RT-07) & Talk (RT-06, RT-08 ≤1024px) — Kiểm: log RT-06..08.
[3] CẤM (ràng buộc âm)
- CẤM-01: TODO, placeholder, cắt bớt tay/E01-E10/clip, làm bản đơn giản hóa hoặc thêm locomotion/đi lại.
- CẤM-02: Sửa/skip test, hardcode kết quả, đưa Python vào runtime Rust hoặc dùng unsafe để qua gate.
- CẤM-03: Đụng ngoài phạm vi hoặc báo ĐẠT khi chưa chạy lại kiểm tra sau lần sửa cuối.
[4] BẰNG CHỨNG KHI NỘP
- Chạy SAU sửa cuối: lệnh + output cargo/CLI thật, ảnh 5 tay + biểu cảm, đường dẫn JSON/rig; chưa xong ghi BLOCKED.
- Bảng khai REQ-01..06: ĐẠT/HỎNG/BLOCKED + bằng chứng (chỉ là lời khai, /con-do tự kiểm lại).
[5] ĐIỂM DỪNG & NGHIỆM THU
- Chặng 1 (Prototype Fumi + base Izumi): REQ-01..04 → DỪNG CỨNG, nộp bằng chứng, chờ thầy duyệt.
- Chặng 2 (Nhân bản 3 nhân vật + Studio/Talk): REQ-01..06 → chuyển /con-do nghiệm thu theo file này.

## KẾT QUẢ NGHIỆM THU 2026-12-15
- Trạng thái: PASS-L1 (độ tin cậy thấp — tự kiểm qua FxckMcp)
- Ma trận REQ-01..06: 6/6 ĐẠT | CẤM-01..03: 0 vi phạm | KHAI SAI: 0
- Bằng chứng: Fumi/Hana/Nagi/Izumi (PSNR 27.32/23.97/25.73/29.48 dB; 33 files/rig; 5 pose Hard Mask 2K ΔE<3.0; 10 E01..E10; 15 clips/4 tầng); cargo clippy & test 89/89 PASS (0 unsafe, 0 Python).
