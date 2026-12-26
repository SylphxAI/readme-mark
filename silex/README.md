# Sylphx Mark — Pure-Silex Zero-Rust `FROM scratch` Server (`silex/`)

Source-only pure-`.sx` implementation of `SylphxAI/readme-mark` (`mark.sylphx.com`) targeting `FROM scratch` static x86-64 ELF64 (`PT_INTERP=0`, `PT_DYNAMIC=0`, `relocs=0`, `ENOSYS=0`).

## Anti-Pollution Guarantees
- **Zero** committed ELF/WASM/bytecode blobs
- **Zero** `oc_str_*.sx` integer-packed string generators (uses native `"..." .as_bytes()` literals)
- **Zero** copy-pasted `sys.sx` / `tls.sx` / `pg.sx` / `crypto.sx` (declares `std` + `craton` in root `silex.pkg`)
- **Zero** `build_*.sh` bash glue
- All `.sx` modules `<= 450 LOC`

## Modules
- `mark_sys.sx` — 32 MiB mmap arena, aligned byte ops, file/env/cmdline/TCP/`signalfd` helpers built on `std::sys::linux_syscall`
- `mark_buf.sx` — byte writer, shortest-decimal formatter, XML/JSON escaping, FNV-1a/32 & FNV-1a/64
- `mark_codec.sx` — RFC 3986 percent-decode, query parser, Shields `escapeFormat` & `split_single_dashes`, UTF-8 cap, data URI guard
- `mark_paint.sx` — Shields named colors, 148 CSS named colors, `#rgb`/`#rrggbb`/`#rrggbbaa`, `rgb()`/`rgba()`/`hsl()`/`hsla()`, YIQ brightness, 8 theme packs + 8 retired aliases
- `mark_widths.sx` — exact `anafanafo 2.0.0` `VERDANA_11`/`VERDANA_10`/`VERDANA_10_BOLD`/`HELVETICA_11_BOLD` tables
- `mark_icons.sx` — runtime loader & open-addressing hash index for `data/simple-icons.tsv` and `data/skill-icons.tsv`
- `mark_badge.sx` — byte-exact Shields `flat`, `flat-square`, `plastic`, `pill`, `for-the-badge`, `social`, score progress ring, deploy mark
- `mark_typing.sx` — byte-exact `readme-typing-svg` SMIL typewriter (`/typing`, `/?lines=`) with reduced-motion poster layer
- `mark_forms.sx` — `/badge/*`, `/static/v1`, `/api/v1/mark/{pill,score,deploy,tiles,strip,hero,profile}`, `/icons`, `/api?type=`
- `mark_http.sx` — anti-smuggling HTTP/1.1 parser, `.svg` suffix rewriter (20 prefixes), RFC 9110 `Accept` & `If-None-Match`, security headers, strong ETag `304`
- `mark_routes.sx` — startup pre-loader for `static/*` & `templates/*.html`, route table, `/health`, `/api`, `/api/v1/catalog`, per-client live budget, `unsupported` SVG vs HTML `404`
- `mark_main.sx` — CLI (`--help`/`-h`/`-V`/`--version`/`healthcheck`), env config, graceful `SIGTERM`/`SIGINT` drain, HTTP/1.1 keep-alive loop

## Current Parity Status (Honest Cutover Gate)
- **Verified Pure-`.sx`**: CLI/healthcheck, static Shields/badge/score/deploy/typing/icons/strip/hero/profile/capsule routes, Simple Icons (`3,300+` glyphs from `data/simple-icons.tsv`) + skill-icons lookup, HTML/static/legal/404, `.svg` suffix rewriter, RFC 9110 `Accept` & `If-None-Match` `304`, security headers, anti-smuggling parser, per-client rate limiter, graceful `SIGTERM` drain.
- **Waiting on W39-2C (`silex build`) + W39-4A (`craton/silex.pkg`) before retiring `src/*.rs`**: live HTTPS upstream card fetches (`/api/v1/card/*`, `/github/*`, `/npm/*`, `/pypi/*`, `/crates/*`, etc.) currently return clean `FALLBACK_CACHE` status SVGs until `use craton::tls` / `use craton::http` resolves via `silex.pkg`; `src/*.rs` and `Dockerfile` remain active until live upstream parity & CI `setup-silex` complete.
