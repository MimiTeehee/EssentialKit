# FL Studio `.flp` files: what is assumed

Image-Line does not publish a formal specification for `.flp` project files.
`src/core/flp_parser.rs` is a read-only binary parser covering FL Studio 12
through FL Studio 2026+ for extracting channel rack samples, usage counts,
tempo, patterns, MIDI notes, playlist arrangements, and project timestamps.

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
| `156` / `66` | Fine tempo (`u32 / 1000.0`, FL 11–2026) and legacy integer tempo (`u16` fallback) | High |
| `17` / `18` | Time signature: beats per bar and steps per beat (clamped `1..=16`) | High |
| `202` | FL 21+ project data folder path (`DataPath`) | High |
| `237` | Project timestamp: Delphi `TDateTime` (`f64` LE days since 1899-12-30), clamped to `2000..=2035` | High |
| `64` | Selects or creates channel by 16-bit IID | High |
| `21` | Channel type on current channel (`0` Sampler, `2` Generator, `3` Layer, `4` Audio Clip, `5` Automation) | High |
| `0` / `128` | Channel enabled flag (`!= 0`) and `COLORREF` (`0x00BBGGRR`) color | High |
| `201` | Plugin name on current channel (or mixer FX plugin when outside channel setup). For a VST it is only `Fruity Wrapper` | High |
| `213` | State of the plugin named by the last `201`. For `Fruity Wrapper` on a channel it holds the real name of the VST, see below | High for FL 10 to 20 (real files), untested on newer ones |
| `236` | Start of a mixer insert. The channels are over, so later names belong to effects | High (real FL 7, 8, 10 and 20 files) |
| `203` / `192` | Channel display name (fallback `192` only if printable and non-empty) | Medium-High |
| `196` | Referenced sample file path on current channel | High |
| `65` / `193` / `150` | Active pattern ID (`1`-indexed, merged on re-entry), pattern name (`PatName`), and pattern color | High |
| `99` / `241` | Arrangement ID and arrangement display name | High |
| `238` / `239` | Playlist track header index (`u32`, 1-based) and track display name | Medium-High |
| `224` | Pattern note records: 24-byte records in FL 11+ (20-byte legacy, disambiguated on `LCM(24,20)=120` via FL version & field bounds): `+0 pos`, `+4 flags` (`0x0008` = slide note according to PyFLP, not seen in a real file yet), `+6 channel_iid`, `+8 duration` (`0` = step-sequencer one-shot), `+12 key` (`0..=131`, C5=60; one byte in the 20-byte records, seen in FL 7 and 8 files), `+16 fine_pitch`, `+20 pan`, `+21 velocity` | Medium-High |
| `233` | Playlist clip records: fixed stride from `[88, 80, 76, 72, 68, 64, 60, 56, 32]`: `+0 pos`, `+4 pbase`, `+6 item_id` (`< pbase` = Audio/Automation channel IID, `>= pbase` = `pat_id = item_id - pbase`), `+8 length`, `+12 inverted track_rvidx`, `+18 flags` (bit `13` `0x2000` = muted), `+24` audio start offset (`f32` beats) | Medium |

## The name of a VST

FL Studio runs a VST inside `Fruity Wrapper` and writes that name in event `201`. The channel
is named after the VST at first, but that is gone once the user renames it. The wrapper's state
(event `213`) still has it: a `u32` version, then records of `u32 id`, `u64 length` and `length`
bytes. Record `54` is the name of the plugin, `55` the path of its file and `56` its vendor
(ids from the open PyFLP project). Versions `7` (made by FL 10) and `10` (FL 20) were checked in
real files. FL 7 wrote version `4`, which is built differently: there the name stays
`Fruity Wrapper`. Only record `54` is read, and only for channels.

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
- Verify counts and playback against copies of real FL Studio projects whenever
  FL Studio releases a new major version, as playlist record strides or event IDs
  can change without notice.
