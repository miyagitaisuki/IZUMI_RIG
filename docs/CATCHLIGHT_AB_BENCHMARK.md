# A/B Benchmark: `Lpc` vs `Lpc + Profile` vs `Neural` (Catchlight 27 KB)

- **Hợp đồng:** `contracts/HD-20261222-catchlight-upgrade.md` (`REQ-06`)
- **Ngày chạy:** `2026-12-22` (máy trạm Windows `kouhaku-0706`, profile `test` debug)
- **Lệnh tái lập:**
  ```powershell
  cargo test -p izumi-studio-adapter --test lipsync_ab_bench -- --nocapture
  ```

## 1. Fixture tổng hợp 2 sóng sin (`3.30 s`, `24 kHz`, `30 fps`, `99` frames)

| Backend | Duration (s) | Frames | Time (ms) | ms/sec | A/I/U/E/O/Sil | Sil head/10 | Sil tail/10 |
|---|---|---|---|---|---|---|---|
| `Lpc` (default) | 3.30 | 99 | 24.948 | 7.560 | `30/15/0/15/15/24` | 10 | 10 |
| `Neural` (Catchlight 27 KB) | 3.30 | 99 | 77.335 | 23.435 | `1/13/57/1/3/24` | 10 | 10 |

## 2. Dữ liệu AivisSpeech tiếng Nhật THẬT — 60 file vowel takes (`3 takes × 5 vowels × 4 voices`)

| Voice | `Lpc` (không profile) | **`Lpc + Profile` (`IZUMI_RIG`)** | `Neural` (Catchlight 27 KB, zero-shot) | `Neural` `A/I/U/E/O` |
|---|---|---|---|---|
| `nagi` | 72.3% (115/159) | **89.3% (158/177)** | 38.0% (57/150) | `100%/0%/7%/62%/10%` |
| `izumi` | 39.6% (67/169) | **92.1% (174/189)** | 64.7% (112/173) | `100%/90%/6%/50%/76%` |
| `hana` | 40.0% (90/225) | **88.4% (214/242)** | 36.4% (84/231) | `12%/85%/16%/39%/37%` |
| `fumi` | 40.3% (52/129) | **70.3% (109/155)** | 33.1% (49/148) | `96%/4%/7%/0%/61%` |

## 3. Dữ liệu AivisSpeech THẬT — 4 câu đầy đủ (`*_aiueo.wav`)

| Voice | Duration (s) | `Lpc` ms/s | `Lpc` `A/I/U/E/O/Sil` | `Neural` ms/s | `Neural` `A/I/U/E/O/Sil` |
|---|---|---|---|---|---|
| `nagi` | 3.41 | 20.818 | `15/27/10/20/3/28` | 47.033 | `21/7/7/19/15/34` |
| `izumi` | 4.74 | 15.619 | `23/23/11/8/14/64` | 48.731 | `30/16/2/22/7/66` |
| `hana` | 4.95 | 22.706 | `31/7/14/15/16/66` | 46.057 | `17/24/21/10/19/58` |
| `fumi` | 3.81 | 25.799 | `43/9/0/32/0/31` | 45.454 | `41/4/1/7/6/56` |

## Kết luận kỹ thuật

1. **`Lpc + Profile` vượt trội rõ rệt** trên cả 4 giọng tiếng Nhật (`70.3%–92.1%` vs `33.1%–64.7%` của `Neural` zero-shot), nhanh hơn ~2–3× và giữ nguyên làm đường mặc định.
2. **Nguyên nhân `Neural` yếu ở tiếng Nhật:** `shapes.bin` huấn luyện trên EN/ZH nên nguyên âm `/u/` tiếng Nhật (môi ít tròn) chỉ đạt **`6%–16%`** ở cả 4 giọng.
3. **Nơi `Neural` vẫn hữu ích:** Với giọng lạ **chưa có profile** (như `izumi` khi tắt profile: `Neural 64.7%` vs `Lpc 39.6%`) hoặc làm nền để sau này **huấn luyện lại `shapes.bin` trên dữ liệu AivisSpeech tiếng Nhật**.
