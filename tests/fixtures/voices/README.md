# Voice fixtures (AivisSpeech)

Generated with the local AivisSpeech Engine `1.2.0` through its HTTP API.
Engine defaults everywhere — no gain, EQ, trim or resampling.

The WAVs were produced with `/audio_query` (POST) then `/synthesis` (POST) using the query
unmodified. `manifest.json` carries every measured number: WAV header fields, duration,
median F0, sha256, and the full per-mora table.

## Sentence set (4 files)

Text (both sentences in one utterance):

```
あの いえ の うえ に、え が ある。あー、いー、うー、えー、おー。
```

Sentence 1 (`あの いえ の うえ に、え が ある。`) is the natural carrier for あ い う え お;
sentence 2 is a sustained vowel sweep (`あー いー うー えー おー`) for F1/F2 averaging.

| voice | model | speaker id | length | WAV | audio_query JSON | sha256 |
|---|---|---|---|---|---|---|
| `izumi` | まい / Izumi | 1431611904 | 4.74s | `izumi/izumi_aiueo.wav` | `izumi/izumi_aiueo.audio_query.json` | 552453c8361bb95f… |
| `fumi` | fumifumi / ふみ | 606865152 | 3.811s | `fumi/fumi_aiueo.wav` | `fumi/fumi_aiueo.audio_query.json` | 42d024ba0996ec78… |
| `hana` | 花音 / はな | 1325133120 | 4.948s | `hana/hana_aiueo.wav` | `hana/hana_aiueo.audio_query.json` | 3b7cc6d065d5ae4d… |
| `nagi` | NAGI (private model) | 317489376 | 3.409s | `nagi/nagi_aiueo.wav` | `nagi/nagi_aiueo.audio_query.json` | aac394fa22ee9be0… |

## Per-vowel set (20 files, for the F1/F2 tool)

`tests/fixtures/voices/<voice>/vowel_{a,i,u,e,o}.wav` — one sustained vowel per file,
text `<vowel>ーーー` (`あーーー` / `いーーー` / `うーーー` / `えーーー` / `おーーー`).

`vowel_queries.json` holds the five `/audio_query` results. They are **identical for all four
speakers** (verified), so one copy is enough — the voice only changes at `/synthesis`.

Segmentation needs no VAD: the query reports `prePhonemeLength = postPhonemeLength = 0.1 s`,
so the sustained vowel is everything except the first and last 0.1 s. `manifest.json` →
`vowel_set.files` lists the voiced length of every file.

| voice | a | i | u | e | o |
|---|---|---|---|---|---|
| izumi | 1060 | 315 | 271 | 419 | 514 |
| fumi | — | 239 | — | — | 900 |
| hana | 945 | 452 | 439 | 743 | 811 |
| nagi | 882 | 341 | 386 | 607 | 605 |

F1 in Hz from a quick LPC QC (order 16 @ 14.7 kHz, 80 ms frames). **Indicative only**: that
run's F2 is unreliable because F2/F3 merge in these voices — solving that is the tool's job.
The F1 ordering is the expected one for あ い う え お in every voice, so each file carries the
vowel its name says.

## Format

| field | value |
|---|---|
| container | RIFF/WAVE, 16-bit integer PCM |
| sample rate | 44100 Hz (engine default `outputSamplingRate`) |
| channels | 1 (engine default `outputStereo = false`) |
| post-processing | none |

## Determinism

`/synthesis` is **not bit-reproducible**: same text, same speaker, same query, three takes of
`vowel_a` gave 1.106 / 1.082 / 1.117 s (izumi) and 0.525 / 0.490 / 0.502 s (fumi). So the
committed WAVs are one take each, the sha256 values identify those files only, and per-voice
F1/F2 tables should be averaged over several takes rather than tuned on a single file.

## Length fields (the question this fixture answers)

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
