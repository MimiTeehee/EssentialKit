# Project files of music programs: what is read

`src/core/daw_files.rs` knows a project by its file ending and reads the tempo,
the key and the version of the program, if the format gives them reliably. None
of these formats has a public description. What isn't sure stays unknown. The
files are only ever read, at most 256 MiB of each, also after unpacking.

## Read

“Real files” are the example projects of
[DAW Project Manager](https://github.com/bandpassrecords/daw-project-manager),
with the values that app expects. They are not in this repository.

| Program | Endings | What is read | How sure |
|---|---|---|---|
| FL Studio | `flp` | Tempo, version. Not the key: it could only be guessed from the notes | 9 real files, FL 7 to 20. See [flp-format.md](flp-format.md) |
| Ableton Live | `als` | XML, mostly in gzip. Tempo, key, version. The key is the scale of the clips, if all that have one agree | 7 real files, Live 8 to 11, none with a key. Live 12 and keys only on made-up files |
| Cubase, Nuendo | `cpr`, `npr` | Tempo, key, version | 18 real files, Cubase SX 3 to 13, 6 with a key. No real Nuendo file |
| REAPER | `rpp` | Text. Tempo, key, version | 7 real files, REAPER 5 to 7, 2 with a key |
| Studio One, Fender Studio Pro | `song` | `metainfo.xml` in a zip. Tempo, version | Only made-up files |
| Bitwig Studio | `bwproject` | Tempo, version, and the key since Bitwig 6 | Only made-up files |
| Logic Pro | `logicx` | Binary property lists of the first alternative. Tempo, key, version | Only made-up files |
| Renoise | `xrns` | `Song.xml` in a zip. Tempo | Only made-up files |
| LMMS | `mmp`, `mmpz` | XML, in `mmpz` after 4 bytes and in zlib. Tempo, version | Only made-up files, by LMMS's source code |
| Ardour | `ardour` | XML. Tempo if it counts in quarter notes, version | Only made-up files, by Ardour's source code |
| Waveform | `tracktionedit` | XML. Tempo, version | Only made-up files, by Tracktion Engine's source code |
| Adobe Audition | `sesx` | XML. Tempo if the session has its own, version | Only made-up files, by a session found online |

- If the tempo changes in a song, only one is given: in most formats the one at
  the start, in Ableton Live 9 and newer the one that the tempo field had.
- C major is what most programs start with, so it counts as unknown. In REAPER
  it is only in the file if someone chose it.
- Cubase: `MusicalTempo` is the tempo of the song. Older versions don't have it,
  so there the tempo track is read. After its only tempo is a switch. When that
  is off, the song has a tempo of its own, written as seconds for a beat before
  the tempo. This was seen in all 18 files. With more tempos the place of the
  switch isn't known, and the tempo stays unknown.

## Only recognised

| Program | Endings |
|---|---|
| FL Studio Mobile | `flm` |
| Ableton Live packs, Ableton Note | `alp`, `ablbundle` |
| GarageBand | `band` |
| Pro Tools | `ptx`, `ptf`, `pts`, `pt5` |
| Reason | `reason`, `rns` |
| Cakewalk Sonar | `cwp`, `cwb`, `wrk`, `bun` |
| Maschine | `mxprj`, `mprj` |
| Akai MPC | `xpj` |
| LUNA | `luna` |
| Digital Performer | `dpdoc` |
| Samplitude, Sequoia | `vip` |
| ACID Pro | `acd`, `acd-zip` |
| Mixcraft | `mx7`, `mx8`, `mx9`, `mx10` |
| Audacity | `aup`, `aup3`, `aup4` |
| n-Track Studio | `sgw` |
| Zrythm | `zpj` |
| Qtractor | `qtr` |
| Rosegarden | `rg` |
| MAGDA | `mgd` |

Left out on purpose:

- `sng` (n-Track), `rps` and `rsn` (Reason), `ses` (old Audition): other programs
  use them too.
- `tracktion`: it only lists the edits of a Waveform project, which are found
  themselves.
- `mx11`, `maschine`, `maschine2` and `dpproj`: no source says that they exist.
- `dawproject`: a format for exchange between programs.
