# Voice fixtures (AivisSpeech)

Generated with the local AivisSpeech Engine `1.2.0` through its HTTP API.
Same text, same engine defaults, one take per voice — no gain, EQ, trim or resampling.

Text (both sentences in one utterance):

```
あの いえ の うえ に、え が ある。あー、いー、うー、えー、おー。
```

Sentence 1 (`あの いえ の うえ に、え が ある。`) is the natural carrier for あ い う え お;
sentence 2 is a sustained vowel sweep (`あー いー うー えー おー`) for F1/F2 averaging.

## Format

| field | value |
|---|---|
| container | RIFF/WAVE, 16-bit integer PCM |
| sample rate | 44100 Hz (engine default `outputSamplingRate`) |
| channels | 1 (engine default `outputStereo = false`) |
| post-processing | none |

WAV file: `/audio_query` (POST) then `/synthesis` (POST) with the query unmodified.

## Files

| voice | model | speaker id | length | WAV | audio_query JSON | sha256 |
|---|---|---|---|---|---|---|
| `izumi` | まい / Izumi | 1431611904 | 4.74s | `izumi/izumi_aiueo.wav` | `izumi/izumi_aiueo.audio_query.json` | 552453c8361bb95f… |
| `fumi` | fumifumi / ふみ | 606865152 | 3.811s | `fumi/fumi_aiueo.wav` | `fumi/fumi_aiueo.audio_query.json` | 42d024ba0996ec78… |
| `hana` | 花音 / はな | 1325133120 | 4.948s | `hana/hana_aiueo.wav` | `hana/hana_aiueo.audio_query.json` | 3b7cc6d065d5ae4d… |
| `nagi` | NAGI (private model) | 317489376 | 3.409s | `nagi/nagi_aiueo.wav` | `nagi/nagi_aiueo.audio_query.json` | aac394fa22ee9be0… |

`manifest.json` carries the full per-mora table (`text`, `consonant`, `consonant_length`,
`vowel`, `vowel_length`), the WAV header fields and the sha256 of every file.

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
included here because the repository owner explicitly asked for it; anyone reusing these
fixtures outside this repository takes the responsibility of checking with the model owner.
