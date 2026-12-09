# izumi-peel-pack (PR 1)

Offline Rust CLI for preparing `psd2live-layout` v1 manifests from `gemini-nano-banana-3`
or `See-Through` PNG layers (per `QUY-CHUAN-RIG-25D-CHIMERA.md` v1.4).

## Pre-flight Billing Checklist (Google AI Pro $10/month)

1. Sign in to Google AI Studio with the `@gmail.com` holding Google AI Pro.
2. Claim the `$10/month` Gemini API credits.
3. Link Cloud Billing and prepay the minimum threshold (`$5`+) to unlock Paid API Key.
4. Set `GEMINI_API_KEY` in your shell before running `peel` or `hard-mask`.

## Commands

```powershell
# Run automated regression tests (RT-01, RT-02, RT-03)
cargo test

# Pack existing PNG layers (strips alpha < 16, crops bbox, validates layout.json)
cargo run -- pack --name izumi_adult --input-dir ./raw_layers --out-dir ./izumi_adult_ssot
```
