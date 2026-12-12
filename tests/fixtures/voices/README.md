# Voice fixtures (AivisSpeech)

Generated with the local AivisSpeech Engine `1.2.0` through its HTTP API.
Engine defaults everywhere — no gain, EQ, trim or resampling. `manifest.json` carries every
measured number: WAV header fields, duration, median F0, sha256, the per-mora table, and the
per-take listings.

## Sentence set (4 files, one take each)

Text (both sentences in one utterance):

```
あの いえ の うえ に、え が ある。あー、いー、うー、えー、おー。
```

Sentence 1 (`あの いえ の うえ に、え が ある。`) is the natural carrier for あ い う え お;
sentence 2 is a sustained vowel sweep (`あー いー うー えー おー`).

| voice | model | speaker id | length | WAV | sha256 |
|---|---|---|---|---|---|
| `izumi` | まい / Izumi | 1431611904 | 4.74s | `izumi/izumi_aiueo.wav` | 552453c8361bb95f… |
| `fumi` | fumifumi / ふみ | 606865152 | 3.811s | `fumi/fumi_aiueo.wav` | 42d024ba0996ec78… |
| `hana` | 花音 / はな | 1325133120 | 4.948s | `hana/hana_aiueo.wav` | 3b7cc6d065d5ae4d… |
| `nagi` | NAGI (private model) | 317489376 | 3.409s | `nagi/nagi_aiueo.wav` | aac394fa22ee9be0… |

Each voice also has `<voice>_aiueo.audio_query.json` next to its WAV.

## Per-vowel set (60 files = 4 voices × 5 vowels × 3 takes)

`tests/fixtures/voices/<voice>/vowel_<vowel>_t<1..3>.wav`, text `<vowel>ーーー`.

Three takes per vowel on purpose: `/synthesis` is **not bit-reproducible**, so a single file
cannot separate voice character from take-to-take variance.

`vowel_queries.json` holds the five `/audio_query` results — **identical for all four speakers**
(verified), so one copy is enough; only `/synthesis` depends on the voice.

### Segmentation (no VAD needed)

The query reports `prePhonemeLength = postPhonemeLength = 0.1 s`, so the sustained vowel is
everything except the first and last 0.1 s. `manifest.json` → `vowel_set.files` lists
`voiced_region_secs`, `median_f0_hz`, `peak` and `sha256` for all 60 files.

### Take durations (s) — proof the takes differ

| voice | a | i | u | e | o |
|---|---|---|---|---|---|
| izumi | 1.14 ± 0.012 | 1.036 ± 0.031 | 1.09 ± 0.007 | 1.137 ± 0.029 | 1.055 ± 0.024 |
| fumi | 0.502 ± 0.0 | 0.525 ± 0.0 | 0.51 ± 0.013 | 0.545 ± 0.013 | 0.525 ± 0.02 |
| hana | 1.376 ± 0.013 | 1.245 ± 0.051 | 1.311 ± 0.035 | 1.257 ± 0.031 | 1.227 ± 0.151 |
| nagi | 0.931 ± 0.031 | 0.947 ± 0.048 | 0.916 ± 0.047 | 0.989 ± 0.024 | 0.916 ± 0.007 |

### Indicative F1 (Hz, mean ± sd over the 3 takes)

| voice | a | i | u | e | o |
|---|---|---|---|---|---|
| izumi | 1019 ± 7 | 341 ± 23 | 307 ± 30 | 604 ± 56 | 538 ± 34 |
| fumi | 882 | 284 ± 33 | — | 718 ± 200 | 772 ± 40 |
| hana | 955 ± 18 | 512 ± 22 | 459 ± 17 | 753 ± 40 | 710 ± 5 |
| nagi | 882 ± 25 | 377 ± 44 | 323 ± 3 | 581 ± 44 | 620 ± 15 |

From a quick LPC QC inside this repo's fixture pass (order 16 @ 14.7 kHz, 50 ms frames,
Levinson-Durbin + Durand-Kerner). **Indicative only** — F2 from that run is unreliable because
F2/F3 merge in these voices, which is what the real tool has to solve. `fumi` degrades first:
his takes are ~0.3 s of vowel, so some cells have one or zero usable frames.

## Format

| field | value |
|---|---|
| container | RIFF/WAVE, 16-bit integer PCM |
| sample rate | 44100 Hz (engine default `outputSamplingRate`) |
| channels | 1 (engine default `outputStereo = false`) |
| post-processing | none |

## Determinism

`/synthesis` is not bit-reproducible: same text, same speaker, same query, three takes of
`vowel_a` gave 1.106 / 1.082 / 1.117 s (izumi) and 0.525 / 0.490 / 0.502 s (fumi). The sha256
values identify the committed files only. Average F1/F2 over the takes instead of tuning a
table on one file.

## Length fields (the question these fixtures answer)

Measured on all 4 voices, every mora:

- `vowel_length` = **0.0** everywhere (あ い う え お included).
- `consonant_length` = **0.0** where a consonant exists, **null** where `consonant` is null.

So `/audio_query` from AivisSpeech cannot drive `VisemeTimeline`; the rendered-WAV path
(`izumi-studio-adapter::wav_lipsync`) is the only offline option for these voices.

## Licences

| voice | model | licence | redistribution |
|---|---|---|---|
| izumi | まい | ACML 1.0 | free to use (research/trial model) |
| fumi | fumifumi | ACML 1.0 | credit: 黒神 (model) / サガワフミヤ (voice) |
| hana | 花音 | ACML 1.0 | free to use (research/trial model) |
| nagi | NAGI | none in manifest (private model) | published by the repo owner's decision |

ACML 1.0 permits use and redistribution of generated audio subject to its prohibitions
(no impersonation of real people, no illegal use). Keep the credit string for `fumi` when
publishing media made from it.

## Note on `nagi`

`NAGI` (`9d0704b2…`, speaker `317489376`) is a **private AivmModel**: its manifest carries no
`license`, no `creators` and no `description`, so there are no terms to inherit. It is
included because the repository owner explicitly asked for it; anyone reusing these fixtures
outside this repository takes the responsibility of checking with the model owner.
