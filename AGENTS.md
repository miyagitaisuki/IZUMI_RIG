# Hướng dẫn cho mọi agent trong repo `IZUMI_RIG`

- **Quy tắc Dọn rác Repo 2 lớp & Cấm `git clean -fdx` (Bắt buộc):**
  - **Nhịp 1 — Chặn rác TRƯỚC commit/merge:** luôn chạy `git status --short` và `git diff --stat` trước khi báo xong; dọn sạch file nháp AI (`scratch/`, `migration*`, `audit_*.py`, `*.orig.*`, `*.patch`, `*.tmp`, `*.bak`...) vào thư mục scratch của phiên và khóa `.gitignore` để rác không lọt vào lịch sử Git.
  - **Nhịp 2 — Dọn đĩa local NGAY SAU merge:** xóa nhánh local đã merge (`git branch -d`, không dùng `-D`), dọn worktree cũ (`git worktree remove` + `git worktree prune`), xóa `scratch/` của PR vừa khép. Dọn cache/artifact/file `.tmp` 0 byte cũ >24h (không đi xuyên symlink/junction; khóa `*.db-wal`, `*.db-shm`, `.env*`), chỉ đếm file `size > 0` để giữ 1–3 bản backup mới nhất.
  - **Cấm tuyệt đối `git clean -fdx`:** luôn kiểm tra bằng `--dry-run` hoặc `git clean -nd` trước khi xóa bất kỳ file untracked nào.
  - **Ranh giới Rust-First & No-Python:** `tools/clean_repo.py` CHỈ dùng riêng cho `demix`; tuyệt đối KHÔNG chép script `.py` sang `IZUMI_RIG`.
- **Quy ước Agent (cập nhật 2026-12-14):** Hermes Agent chỉ còn duy nhất 1 bot là `Aoi`; `Izumi` là tên trợ lý Antigravity. Không ghi tham chiếu tới các bot đã xóa.
- **Môi trường Windows:** Nhớ unset `CARGO_TARGET_DIR` trong shell Windows khi build/test Rust.
- **Sổ Cái Tổng:** Ghi mọi sự kiện `COMMIT`, `PUSH`, `PR_OPEN`, `MERGE`, `CI_CHECK`, `BLOCKED`, `NOTE` vào tab `IZUMI_RIG`.
