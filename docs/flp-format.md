# FL Studio `.flp` files: what is assumed

Image-Line does not publish a formal specification for `.flp` project files.
`src/core/flp_parser.rs` is a read-only binary parser covering FL Studio 12
through FL Studio 2026+ for extracting channel rack samples and usage counts.

Everything below is read-only. EssentialKit never writes to `.flp` files.

## File container

| Field | Assumption | Confidence |
|---|---|---|
| Header chunk | Starts with ASCII `FLhd`, followed by a 4-byte little-endian header length (`>= 6`), 2-byte format, 2-byte channel count, and 2-byte PPQ | High (consistent across FL versions) |
| Data chunk | Immediately follows the header chunk (`8 + hdr_len`), starts with ASCII `FLdt` and a 4-byte little-endian byte length | High |
| Event framing | Event ID `0..63`: 1-byte uint; `64..127`: 2-byte little-endian uint; `128..191`: 4-byte little-endian uint; `192..255`: base-128 varint length followed by raw bytes | High, except event `172` below |
| Event `172` quirk | FL Studio 2024/2025/2026 writes event `172` with a 1-byte payload instead of 4 bytes. The parser tries 1-byte first; if the stream does not reach exact chunk end, it retries with 4-byte and keeps whichever parses cleanly (or further) | Observed on real FL 20–26 projects |

## Events read by EssentialKit

| Event ID | Meaning assumed | Confidence |
|---|---|---|
| `199` | FL Studio version string (first occurrence) | High |
| `64` | Selects or creates channel by 16-bit IID | High |
| `21` | Channel type on current channel (`0` Sampler, `2` Generator, `3` Layer, `4` Audio Clip, `5` Automation) | High |
| `0` | Channel enabled flag (`!= 0`) | High |
| `201` | Plugin name on current channel | High |
| `203` / `192` | Channel display name (fallback `192` only if printable and non-empty) | Medium-High |
| `196` | Referenced sample file path on current channel | High |
| `224` | Pattern note records: fixed 24-byte records in FL 12+ (or 20-byte in older versions), channel IID as little-endian `u16` at byte offset `+6` | Medium-High (heuristically chosen by divisibility) |
| `233` | Playlist clip records: fixed record stride from `[88, 80, 76, 72, 68, 64, 60, 56, 32]`, `pattern_base` (`pbase`) as `u16` at offset `+4`, item ID as `u16` at offset `+6`; values `< pbase` are treated as Audio/Automation channel IIDs | Medium (stride inferred by divisibility and repeated `pbase` across up to 8 records) |

## Text decoding

FL Studio 11.5+ writes most text events as NUL-terminated UTF-16LE, whereas older
projects and version strings (`199`) may be ASCII/UTF-8. `decode_flp_string`
treats even-length buffers where more than 25% of odd-indexed bytes are `0x00`
as UTF-16LE, and falls back to UTF-8 / Latin-1 otherwise.

## Safety guarantees

- Files larger than 256 MiB are rejected before loading into memory.
- Every offset, length, and varint shift is bounds-checked with saturating or
  checked arithmetic; truncated, corrupt, or adversarial files return a
  per-file `parse_error` without panicking.
- Verify counts against copies of real FL Studio projects whenever FL Studio
  releases a new major version, as playlist record strides or event IDs can
  change without notice.
