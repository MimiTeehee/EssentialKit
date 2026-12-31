//! Project files of music programs: which program made them, and what they say
//! about the song. They are only ever read. What is assumed about each format,
//! and how sure that is, is in `docs/daw-formats.md`.
//!
//! Parts are translated from DAW Project Manager, see `THIRD_PARTY.md`.

use std::{
    fs::File,
    io::{BufReader, Read},
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
};

use flate2::read::{GzDecoder, ZlibDecoder};
use serde::{Deserialize, Serialize};
use zip::ZipArchive;

use super::{flp_midi, flp_parser::parse_flp_full, flp_sounds};

/// No more than this is read of a file, also after unpacking it.
const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// File endings in small letters, and the program they belong to.
const TYPES: &[(&str, &str)] = &[
    ("flp", "FL Studio"),
    ("flm", "FL Studio Mobile"),
    ("als", "Ableton Live"),
    ("alp", "Ableton Live"),
    ("ablbundle", "Ableton Note"),
    ("logicx", "Logic Pro"),
    ("band", "GarageBand"),
    ("cpr", "Cubase"),
    ("npr", "Nuendo"),
    ("ptx", "Pro Tools"),
    ("ptf", "Pro Tools"),
    ("pts", "Pro Tools"),
    ("pt5", "Pro Tools"),
    ("rpp", "REAPER"),
    ("song", "Studio One"),
    ("bwproject", "Bitwig Studio"),
    ("reason", "Reason"),
    ("rns", "Reason"),
    ("cwp", "Cakewalk Sonar"),
    ("cwb", "Cakewalk Sonar"),
    ("wrk", "Cakewalk Sonar"),
    ("bun", "Cakewalk Sonar"),
    ("mxprj", "Maschine"),
    ("mprj", "Maschine"),
    ("xpj", "Akai MPC"),
    ("luna", "LUNA"),
    ("dpdoc", "Digital Performer"),
    ("vip", "Samplitude / Sequoia"),
    ("acd", "ACID Pro"),
    ("acd-zip", "ACID Pro"),
    ("mx7", "Mixcraft"),
    ("mx8", "Mixcraft"),
    ("mx9", "Mixcraft"),
    ("mx10", "Mixcraft"),
    ("tracktionedit", "Waveform"),
    ("sesx", "Adobe Audition"),
    ("aup", "Audacity"),
    ("aup3", "Audacity"),
    ("aup4", "Audacity"),
    ("sgw", "n-Track Studio"),
    ("xrns", "Renoise"),
    ("mmp", "LMMS"),
    ("mmpz", "LMMS"),
    ("ardour", "Ardour"),
    ("zpj", "Zrythm"),
    ("qtr", "Qtractor"),
    ("rg", "Rosegarden"),
    ("mgd", "MAGDA"),
];

const NOTES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
const FLAT_NOTES: [&str; 12] =
    ["C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B"];

/// What a project file says about the song. Everything can be unknown.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Metadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bpm: Option<f64>,
    /// Such as “C# minor”.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Version of the program that saved it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

fn ending(path: &Path) -> String {
    path.extension().and_then(|ending| ending.to_str()).unwrap_or_default().to_lowercase()
}

/// The program that a file belongs to, by its ending.
pub fn daw_of(path: &Path) -> Option<&'static str> {
    let ending = ending(path);
    TYPES.iter().find(|(known, _)| *known == ending).map(|(_, daw)| *daw)
}

/// Whether projects of this type are folders that look like a file on a Mac.
pub fn is_bundle(path: &Path) -> bool {
    ["logicx", "band", "luna"].contains(&ending(path).as_str())
}

/// Reads what is known about the format. Never fails: what can't be read is
/// unknown.
pub fn read(path: &Path) -> Metadata {
    // One damaged file that trips a bug must not end the whole scan.
    catch_unwind(AssertUnwindSafe(|| parse(path)))
        .unwrap_or_else(|_| {
            tracing::error!(path = %path.display(), "the project reader panicked");
            None
        })
        .unwrap_or_default()
}

/// Normalizes `"C# min"` / `"F maj"` to `"C# minor"` / `"F major"`.
pub fn normalize_long_key(short: &str) -> String {
    if let Some(root) = short.strip_suffix(" min") {
        format!("{root} minor")
    } else if let Some(root) = short.strip_suffix(" maj") {
        format!("{root} major")
    } else {
        short.to_owned()
    }
}

/// Reads an FL Studio `.flp` safely for the Manager, returning parsed metadata
/// plus the full `FlpProject` when readable.
pub fn read_flp_full_safe(path: &Path) -> Option<(Metadata, super::flp_parser::FlpProject)> {
    catch_unwind(AssertUnwindSafe(|| {
        let project = parse_flp_full(path);
        if project.parse_error.is_some() {
            return None;
        }
        let sounds = flp_sounds::pick(&project);
        let key = flp_sounds::musical_key(&project, &sounds).map(|k| normalize_long_key(&k));
        let meta = Metadata {
            bpm: project.tempo_bpm.and_then(tempo),
            key,
            version: version(&project.fl_version),
        };
        Some((meta, project))
    }))
    .unwrap_or_else(|_| {
        tracing::error!(path = %path.display(), "the FLP reader panicked");
        None
    })
}

fn parse(path: &Path) -> Option<Metadata> {
    let ending = ending(path);
    match ending.as_str() {
        "flp" => {
            return read_flp_full_safe(path).map(|(meta, _)| meta);
        }
        "mid" | "midi" => {
            let file = File::open(path).ok()?;
            let data = bytes(file)?;
            let (bpm, key) = flp_midi::read_midi_metadata(&data);
            return Some(Metadata { bpm: bpm.and_then(tempo), key, version: None });
        }
        "logicx" => return Some(logic(path)),
        "als" | "cpr" | "npr" | "rpp" | "song" | "bwproject" | "xrns" | "mmp" | "mmpz"
        | "ardour" | "tracktionedit" | "sesx" => {}
        _ => return None,
    }
    let file = File::open(path).ok()?;
    match ending.as_str() {
        "song" => return Some(studio_one(&zipped(file, "metainfo.xml")?)),
        "xrns" => return Some(renoise(&zipped(file, "Song.xml")?)),
        _ => {}
    }
    let bytes = bytes(file)?;
    Some(match ending.as_str() {
        "cpr" | "npr" => cubase(&bytes),
        "bwproject" => bitwig(&bytes),
        "rpp" => reaper(&bytes),
        "als" if bytes.starts_with(&[0x1f, 0x8b]) => ableton(&text(GzDecoder::new(&*bytes))?),
        // Four bytes with the size, and then zlib.
        "mmpz" => lmms(&text(ZlibDecoder::new(bytes.get(4..)?))?),
        _ => {
            let xml = String::from_utf8(bytes).ok()?;
            match ending.as_str() {
                "als" => ableton(&xml),
                "mmp" => lmms(&xml),
                "ardour" => ardour(&xml),
                "tracktionedit" => waveform(&xml),
                _ => audition(&xml),
            }
        }
    })
}

fn bytes(from: impl Read) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    from.take(MAX_BYTES).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

fn text(from: impl Read) -> Option<String> {
    String::from_utf8(bytes(from)?).ok()
}

fn zipped(file: File, name: &str) -> Option<String> {
    let mut zip = ZipArchive::new(BufReader::new(file)).ok()?;
    text(zip.by_name(name).ok()?)
}

/// A tempo that programs can have, without the noise of 32 bit numbers.
fn tempo(bpm: f64) -> Option<f64> {
    (10.0..=999.0).contains(&bpm).then(|| (bpm * 1000.0).round() / 1000.0)
}

fn tempo_in(text: &str) -> Option<f64> {
    text.trim().parse().ok().and_then(tempo)
}

/// The first two numbers of a version: “9.6” of “Ableton Live 9.6.2”.
fn version(text: &str) -> Option<String> {
    let text = &text[text.find(|c: char| c.is_ascii_digit())?..];
    let end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let numbers: Vec<_> = text[..end].split('.').filter(|n| !n.is_empty()).take(2).collect();
    Some(numbers.join(".")).filter(|version| version.len() <= 12)
}

/// C major is what these programs start with, so it says that nobody chose a
/// key.
fn chosen_key(note: usize, scale: &str) -> Option<String> {
    let note = NOTES.get(note)?;
    (*note != "C" || scale != "major").then(|| format!("{note} {scale}"))
}

/// The scale with these notes: bit 0 is the root, bit 11 the note below it.
fn scale_of(notes: u16) -> Option<&'static str> {
    Some(match notes {
        0xab5 => "major",
        0x5ad => "minor",
        0x6ad => "dorian",
        0x5ab => "phrygian",
        0xad5 => "lydian",
        0x6b5 => "mixolydian",
        0x56b => "locrian",
        0x9ad => "harmonic minor",
        0xaad => "melodic minor",
        0x295 => "major pentatonic",
        0x4a9 => "minor pentatonic",
        0x4e9 => "blues",
        _ => return None,
    })
}

/// The attributes of the first element with this name, and what is after its
/// tag.
fn element<'a>(xml: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    let start = format!("<{name}");
    xml.match_indices(&start)
        .map(|(at, _)| &xml[at + start.len()..])
        .find(|rest| rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/'))?
        .split_once('>')
}

fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let start = format!("{name}=\"");
    let (at, _) = tag
        .match_indices(&start)
        .find(|(at, _)| tag[..*at].ends_with(|c: char| c.is_ascii_whitespace()))?;
    Some(tag[at + start.len()..].split_once('"')?.0)
}

/// An attribute of the first element with this name.
fn value<'a>(xml: &'a str, name: &str, of: &str) -> Option<&'a str> {
    attribute(element(xml, name)?.0, of)
}

fn ableton(xml: &str) -> Metadata {
    let song_tempo = element(xml, "Tempo").and_then(|(_, rest)| rest.split_once("</Tempo>"));
    // Live 8 has the tempo only as the first point of its automation.
    let bpm = song_tempo.and_then(|(tempo, _)| {
        value(tempo, "Manual", "Value").or_else(|| value(tempo, "FloatEvent", "Value"))
    });
    Metadata {
        bpm: bpm.and_then(tempo_in),
        key: ableton_key(xml),
        version: value(xml, "Ableton", "Creator").and_then(version),
    }
}

/// Each clip has a scale of its own. It is the key of the song if all clips
/// where one was chosen agree.
fn ableton_key(mut xml: &str) -> Option<String> {
    const SCALES: [&str; 18] = [
        "major",
        "minor",
        "dorian",
        "mixolydian",
        "lydian",
        "phrygian",
        "locrian",
        "whole tone",
        "half-whole dim.",
        "whole-half dim.",
        "minor blues",
        "minor pentatonic",
        "major pentatonic",
        "harmonic minor",
        "harmonic major",
        "dorian #4",
        "phrygian dominant",
        "melodic minor",
    ];
    let mut key = None;
    while let Some((_, rest)) = element(xml, "ScaleInformation") {
        let Some((scale, rest)) = rest.split_once("</ScaleInformation>") else { break };
        xml = rest;
        // Live 12 has other names for the root, and numbers for the scales.
        let root = value(scale, "Root", "Value").or_else(|| value(scale, "RootNote", "Value"));
        let Some(root) = root.and_then(|root| root.parse().ok()) else { continue };
        let name = value(scale, "Name", "Value").unwrap_or_default().to_lowercase();
        let name = match name.parse::<usize>() {
            Ok(number) => SCALES.get(number).copied(),
            Err(_) => SCALES.iter().copied().find(|known| *known == name),
        };
        let Some(found) = name.and_then(|name| chosen_key(root, name)) else { continue };
        if key.as_ref().is_some_and(|key| *key != found) {
            return None;
        }
        key = Some(found);
    }
    key
}

fn studio_one(mut xml: &str) -> Metadata {
    let mut metadata = Metadata::default();
    while let Some((tag, rest)) = element(xml, "Attribute") {
        xml = rest;
        let value = attribute(tag, "value").unwrap_or_default();
        match attribute(tag, "id") {
            Some("Media:Tempo") => metadata.bpm = tempo_in(value),
            Some("Document:Generator") => metadata.version = version(value),
            _ => {}
        }
    }
    metadata
}

fn renoise(xml: &str) -> Metadata {
    let bpm = element(xml, "GlobalSongData")
        .and_then(|(_, rest)| element(rest, "BeatsPerMin"))
        .and_then(|(_, rest)| rest.split_once('<'));
    Metadata { bpm: bpm.and_then(|(bpm, _)| tempo_in(bpm)), ..Metadata::default() }
}

fn lmms(xml: &str) -> Metadata {
    Metadata {
        bpm: value(xml, "head", "bpm").and_then(tempo_in),
        key: None,
        version: value(xml, "lmms-project", "creatorversion").and_then(version),
    }
}

fn ardour(xml: &str) -> Metadata {
    let first = element(xml, "TempoMap").and_then(|(_, rest)| element(rest, "Tempo"));
    // It counts in notes of any length. Only quarter notes are what others call
    // a beat.
    let bpm = first
        .filter(|(tag, _)| {
            attribute(tag, "note-type").and_then(|note| note.parse().ok()) == Some(4.0)
        })
        .and_then(|(tag, _)| {
            attribute(tag, "npm").or_else(|| attribute(tag, "beats-per-minute"))
        });
    Metadata {
        bpm: bpm.and_then(tempo_in),
        key: None,
        version: value(xml, "ProgramVersion", "modified-with").and_then(version),
    }
}

fn waveform(xml: &str) -> Metadata {
    let tempos = element(xml, "TEMPOSEQUENCE").map(|(_, rest)| rest);
    Metadata {
        bpm: tempos.and_then(|rest| value(rest, "TEMPO", "bpm")).and_then(tempo_in),
        key: None,
        version: value(xml, "EDIT", "appVersion").and_then(version),
    }
}

fn audition(xml: &str) -> Metadata {
    // Otherwise the tempo is a setting of the program and not of the session.
    let own = element(xml, "timeFormatState")
        .filter(|(tag, _)| attribute(tag, "linkToDefaultTimeSettings") == Some("false"));
    Metadata {
        bpm: own.and_then(|(tag, _)| attribute(tag, "beatsPerMinute")).and_then(tempo_in),
        key: None,
        version: value(xml, "session", "appVersion").and_then(version),
    }
}

fn reaper(bytes: &[u8]) -> Metadata {
    let mut metadata = Metadata::default();
    let mut lines = bytes
        .split(|byte| *byte == b'\n')
        .map(|line| std::str::from_utf8(line).unwrap_or_default().trim());
    while let Some(line) = lines.next() {
        if line.starts_with("<REAPER_PROJECT") {
            metadata.version = line.split('"').nth(1).and_then(version);
        } else if let Some(rest) = line.strip_prefix("TEMPO ") {
            metadata.bpm = rest.split_once(' ').and_then(|(bpm, _)| tempo_in(bpm));
        } else if line == "<KEYSIG" {
            metadata.key = lines.next().and_then(reaper_key);
        } else if line.starts_with("<TRACK") {
            // From here on it is about tracks, and can be very long.
            break;
        }
    }
    metadata
}

/// Reads the place, the root, whether that is flat (-1), and the scale.
fn reaper_key(line: &str) -> Option<String> {
    let mut parts = line.split_whitespace().skip(1);
    let root: usize = parts.next()?.parse().ok()?;
    let notes = if parts.next()? == "-1" { &FLAT_NOTES } else { &NOTES };
    let scale = u16::from_str_radix(parts.next()?.strip_prefix("0x")?, 16).ok()?;
    Some(format!("{} {}", notes.get(root)?, scale_of(scale)?))
}

fn find(bytes: &[u8], what: &[u8]) -> Option<usize> {
    bytes.windows(what.len()).position(|part| part == what)
}

fn part<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn cubase(bytes: &[u8]) -> Metadata {
    // Texts have their length before them, and a zero at the end that counts.
    let saved_by = bytes.windows(8).enumerate().filter(|(_, part)| part == b"Version ");
    let saved_by = saved_by.map(|(at, _)| at).find_map(|at| {
        let length = u32::from_be_bytes(part(bytes, at.checked_sub(4)?)?).min(32) as usize;
        let text = bytes.get(at + 8..at + length)?.strip_suffix(&[0])?;
        let text = std::str::from_utf8(text).ok()?;
        text.starts_with(|c: char| c.is_ascii_digit()).then(|| version(text))?
    });
    let number = |name: &[u8]| {
        let at = find(bytes, name)? + name.len();
        u32::from_le_bytes(part(bytes, at + 10)?).try_into().ok()
    };
    let key = number(b"ScaleHelper Root Key").and_then(|root: usize| {
        let scale = match number(b"ScaleHelper Scale Type")? {
            0 => "major",
            1 | 27 => "minor",
            2 => "harmonic minor",
            3 => "melodic minor",
            4 => "blues",
            23 => "dorian",
            24 => "phrygian",
            25 => "lydian",
            26 => "mixolydian",
            28 => "locrian",
            _ => return None,
        };
        chosen_key(root, scale)
    });
    Metadata { bpm: cubase_tempo(bytes).and_then(tempo), key, version: saved_by }
}

fn cubase_tempo(bytes: &[u8]) -> Option<f64> {
    const SUMMARY: &[u8] = b"MusicalTempo\0";
    const TRACK: &[u8] = b"MTempoTrackEvent\0";
    if let Some(at) = find(bytes, SUMMARY) {
        let after = bytes.get(at + SUMMARY.len()..)?;
        let after = &after[..after.len().min(100)];
        return part(after, find(after, b"Float\0")? + 8).map(f64::from_be_bytes);
    }
    // Older versions have only the tempo track, after its version and size.
    let track = bytes.get(find(bytes, TRACK)? + TRACK.len() + 6..)?;
    // With more changes of tempo the place of the switch below isn't known.
    if part(track, 0)? != 1u32.to_be_bytes() {
        return None;
    }
    let number = |at| part(track, at).map(|number| f64::from(f32::from_be_bytes(number)));
    // The switch says whether the song follows the tempo track. If it doesn't,
    // its tempo is the one before it, in seconds for a beat.
    match part(track, 30)? {
        [0, 1] => number(26),
        [0, 0] => number(4).map(|seconds| 60.0 / seconds),
        _ => None,
    }
}

fn bitwig(bytes: &[u8]) -> Metadata {
    const VERSION: &[u8] = b"application_version_name\x08";
    const ROOT: &[u8] = b"\x00\x01\xc9\x01";
    const SCALE: &[u8] = b"\x00\x01\xc9\x02";
    if !bytes.starts_with(b"BtWg") {
        return Metadata::default();
    }
    let saved_by = find(bytes, VERSION).and_then(|at| {
        let at = at + VERSION.len();
        let length = u32::from_be_bytes(part(bytes, at)?) as usize;
        let text = bytes.get(at + 4..(at + 4).checked_add(length)?)?;
        version(std::str::from_utf8(text).ok()?)
    });
    // A 7 says that a number follows. Bitwig's tempo goes from 20 to 666.
    let bpm = find(bytes, b"TEMPO").and_then(|at| {
        let numbers = (at + 5..at + 200).filter(|at| bytes.get(*at) == Some(&7));
        let mut numbers = numbers.filter_map(|at| part(bytes, at + 1).map(f64::from_be_bytes));
        numbers.find(|number| (20.0..=666.0).contains(number))
    });
    // The root is shortly before the scale. Only Bitwig 6 and newer have them.
    let key = find(bytes, SCALE).and_then(|at| {
        let scale = scale_of(u16::from_be_bytes(part(bytes, at + 4)?))?;
        let before = &bytes[at.saturating_sub(150)..at];
        let root = before.windows(5).rev().find(|part| part.starts_with(ROOT))?[4];
        chosen_key(root.into(), scale)
    });
    Metadata { bpm: bpm.and_then(tempo), key, version: saved_by }
}

fn logic(folder: &Path) -> Metadata {
    let open = |file: &str| bytes(File::open(folder.join(file)).ok()?).map(Plist);
    let song = open("Alternatives/000/MetaData.plist");
    let song = song.as_ref();
    let key = song.and_then(|song| {
        let root = song.text("SongKey")?;
        let root = NOTES
            .iter()
            .position(|note| *note == root)
            .or_else(|| FLAT_NOTES.iter().position(|note| *note == root))?;
        match song.text("SongGenderKey")? {
            "major" => chosen_key(root, "major"),
            "minor" => chosen_key(root, "minor"),
            _ => None,
        }
    });
    let saved_by = open("Resources/ProjectInformation.plist");
    Metadata {
        bpm: song.and_then(|song| song.number("BeatsPerMinute")).and_then(tempo),
        key,
        version: saved_by.as_ref().and_then(|info| version(info.text("LastSavedFrom")?)),
    }
}

/// A list of settings in Apple's binary form. At its end is a table that says
/// where each object starts.
struct Plist(Vec<u8>);

impl Plist {
    fn integer(&self, at: usize, size: usize) -> Option<usize> {
        let bytes = self.0.get(at..at.checked_add(size)?).filter(|_| size <= 8)?;
        bytes.iter().fold(0u64, |number, byte| number << 8 | u64::from(*byte)).try_into().ok()
    }

    /// The type of an object, its size, and where its content starts.
    fn object(&self, index: usize) -> Option<(u8, usize, usize)> {
        let end = self.0.len().checked_sub(32)?;
        let size = self.integer(end + 6, 1)?;
        let entry = self.integer(end + 24, 8)?.checked_add(index.checked_mul(size)?)?;
        let at = self.integer(entry, size)?;
        let marker = *self.0.get(at)?;
        let (kind, count) = (marker >> 4, usize::from(marker & 15));
        if count < 15 {
            return Some((kind, count, at + 1));
        }
        // The size didn't fit, so it follows as a number of its own.
        let size = 1usize.checked_shl(u32::from(self.0.get(at + 1)? & 15))?;
        Some((kind, self.integer(at + 2, size)?, (at + 2).checked_add(size)?))
    }

    fn text_of(&self, index: usize) -> Option<&[u8]> {
        let (kind, count, at) = self.object(index)?;
        self.0.get(at..at.checked_add(count)?).filter(|_| kind == 5)
    }

    /// The object that the outermost list has for a name.
    fn value(&self, name: &str) -> Option<usize> {
        let end = self.0.len().checked_sub(32)?;
        let size = self.integer(end + 7, 1)?;
        let (kind, count, at) = self.object(self.integer(end + 16, 8)?)?;
        let entry = |index: usize| self.integer(at.checked_add(index.checked_mul(size)?)?, size);
        // The names come first, and then the values in the same order. A list
        // that says it is longer than the file ends where the file does.
        let index = (0..count.min(self.0.len())).filter(|_| kind == 13).find(|index| {
            entry(*index).and_then(|index| self.text_of(index)) == Some(name.as_bytes())
        })?;
        entry(count.checked_add(index)?)
    }

    fn text(&self, name: &str) -> Option<&str> {
        std::str::from_utf8(self.text_of(self.value(name)?)?).ok()
    }

    fn number(&self, name: &str) -> Option<f64> {
        match self.object(self.value(name)?)? {
            (1, size, at) if size < 4 => self.integer(at, 1 << size).map(|number| number as f64),
            (2, 2, at) => part(&self.0, at).map(|number| f32::from_be_bytes(number).into()),
            (2, 3, at) => part(&self.0, at).map(f64::from_be_bytes),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, io::Write, path::PathBuf};

    use flate2::{
        Compression,
        write::{GzEncoder, ZlibEncoder},
    };
    use zip::{ZipWriter, write::SimpleFileOptions};

    use super::*;

    const LIVE: &str = r#"<?xml version="1.0"?><Ableton Creator="Ableton Live 11.2.11">
        <TempoAutomationViewBottom Value="90" /><ScaleInformation><RootNote Value="0" />
        <Name Value="Major" /></ScaleInformation><ScaleInformation><RootNote Value="1" />
        <Name Value="Minor" /></ScaleInformation><Tempo><LomId Value="0" />
        <Manual Value="145.5" /></Tempo></Ableton>"#;

    fn gzip(text: &str) -> Vec<u8> {
        let mut gzip = GzEncoder::new(Vec::new(), Compression::fast());
        gzip.write_all(text.as_bytes()).unwrap();
        gzip.finish().unwrap()
    }

    fn zip(name: &str, text: &str) -> Vec<u8> {
        let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn flp() -> Vec<u8> {
        let events = [&b"\xc7\x0c20.6.0.1458\0\x9c"[..], &145_500u32.to_le_bytes()].concat();
        let size = (events.len() as u32).to_le_bytes();
        [b"FLhd\x06\0\0\0\0\0\x01\0\x60\0FLdt", &size[..], &events].concat()
    }

    fn mmpz(text: &str) -> Vec<u8> {
        let mut zlib = ZlibEncoder::new(Vec::new(), Compression::fast());
        zlib.write_all(text.as_bytes()).unwrap();
        [&(text.len() as u32).to_be_bytes()[..], &zlib.finish().unwrap()].concat()
    }

    /// `seconds` and `follows` are for a song that has a tempo of its own.
    fn tempo_track(changes: u32, seconds: f32, bpm: f32, follows: u8) -> Vec<u8> {
        [
            &b"RIFF\0\0\0\x0eVersion 5.1.0\0MTempoTrackEvent\0\0\x02\0\0\0\x24"[..],
            &changes.to_be_bytes(),
            &seconds.to_be_bytes(),
            &[0; 18],
            &bpm.to_be_bytes(),
            &[0, follows, 0, 0, 0, 0],
        ]
        .concat()
    }

    fn cubase_13() -> Vec<u8> {
        [
            &tempo_track(1, 60.0 / 145.5, 120.0, 0)[..],
            b"ScaleHelper Root Key\0\0\x01\0\0\0\0\0\0\0\x01\0\0\0",
            b"ScaleHelper Scale Type\0\0\x01\0\0\0\0\0\0\0\x01\0\0\0",
            b"MusicalTempo\0\0\0\0\x05Type\0\0\0\x06Float\0\0\x04",
            &145.5f64.to_be_bytes(),
        ]
        .concat()
    }

    fn bwproject() -> Vec<u8> {
        [
            &b"BtWg0001application_version_name\x08\0\0\0\x055.3.8"[..],
            b"\0\x01\xc9\x01\x01...\0\x01\xc9\x02\x05\xadTEMPO\0\x07",
            &145.5f64.to_be_bytes(),
        ]
        .concat()
    }

    /// A small project of each type that is one file. All have the tempo 145.5.
    fn projects() -> Vec<(&'static str, Vec<u8>, Option<&'static str>, Option<&'static str>)> {
        let lmms = r#"<lmms-project creatorversion="1.2.2" type="song"><head bpm="145.5"/>"#;
        let song = r#"<MetaInformation><Attribute id="Document:Generator"
            value="Studio One/6.5.1.96553"/><Attribute id="Media:Tempo" value="145.5"/>"#;
        let reaper = "<REAPER_PROJECT 0.1 \"7.18/win64\" 1\r\n  <NOTES 0 2\r\n    |TEMPO 99 4\r\n  >
            TEMPOENVLOCKMODE 1\r\n  TEMPO 145.5 4 4\r\n  <KEYSIG\r\n    0 1 -1 0x5AD\r\n  >
            <TRACK\r\n  TEMPO 90 4 4\r\n";
        let ardour = r#"<Session version="7000"><ProgramVersion modified-with="Ardour 8.6"/>
            <TempoMap><Tempos><Tempo npm="145.5" note-type="4"/></Tempos></TempoMap>"#;
        let waveform = r#"<EDIT appVersion="Waveform 12.1.9"><TEMPOSEQUENCE>
            <TEMPO startBeat="0.0" bpm="145.5"/><TEMPO startBeat="4.0" bpm="90.0"/>"#;
        let audition = r#"<sesx version="1.4"><session appBuild="10.1.1.11" appVersion="10.1">
            <timeFormatState beatsPerMinute="145.5" linkToDefaultTimeSettings="false"/>"#;
        let renoise = "<RenoiseSong doc_version=\"66\"><GlobalSongData type=\"GlobalSongData\">
            <BeatsPerMin>145.5</BeatsPerMin>";
        vec![
            ("flp", flp(), None, Some("20.6")),
            ("als", gzip(LIVE), Some("C# minor"), Some("11.2")),
            ("cpr", cubase_13(), Some("C# minor"), Some("5.1")),
            ("npr", tempo_track(1, 0.5, 145.5, 1), None, Some("5.1")),
            ("bwproject", bwproject(), Some("C# minor"), Some("5.3")),
            ("rpp", reaper.into(), Some("Db minor"), Some("7.18")),
            ("song", zip("metainfo.xml", song), None, Some("6.5")),
            ("xrns", zip("Song.xml", renoise), None, None),
            ("mmp", lmms.into(), None, Some("1.2")),
            ("mmpz", mmpz(lmms), None, Some("1.2")),
            ("ardour", ardour.into(), None, Some("8.6")),
            ("tracktionedit", waveform.into(), None, Some("12.1")),
            ("sesx", audition.into(), None, Some("10.1")),
        ]
    }

    /// Made by another program, Python's `plistlib`.
    const LOGIC_SONG: &[u8] =
        b"bplist00\xdf\x10\x10\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c\x0d\x0e\x0f\x10\
        \x11\x12\x13\x14\x15\x15\x15\x15\x15\x15\x15\x15\x15\x15\x15\x15^BeatsPerMinute^Numb\
        erOfTracks]SongGenderKeyWSongKeyQaQbQcQdQeQfQgQhQiQjQkQl#@b0\0\0\0\0\0\x10\x0cUminor\
        RF#\x10\x01\x08+:IW_acegikmoqsuw\x80\x82\x88\x8b\0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\
        \x16\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x8d";
    const LOGIC_INFO: &[u8] =
        b"bplist00\xd1\x01\x02]LastSavedFrom_\x10&Logic Pro Creator Studio 12.3.1 (6682)\x08\
        \x0b\x19\0\0\0\0\0\0\x01\x01\0\0\0\0\0\0\0\x03\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0B";

    fn logic_project(folder: &Path, song: &[u8]) -> PathBuf {
        let project = folder.join("a.logicx");
        fs::create_dir_all(project.join("Alternatives/000")).unwrap();
        fs::create_dir_all(project.join("Resources")).unwrap();
        fs::write(project.join("Alternatives/000/MetaData.plist"), song).unwrap();
        fs::write(project.join("Resources/ProjectInformation.plist"), LOGIC_INFO).unwrap();
        project
    }

    #[test]
    fn programs_are_known_by_the_ending() {
        assert_eq!(daw_of(Path::new("a/Song.FLP")), Some("FL Studio"));
        assert_eq!(daw_of(Path::new("Song.acd-zip")), Some("ACID Pro"));
        assert_eq!(daw_of(Path::new("flp")), None);
        assert!(is_bundle(Path::new("Song.Logicx")) && !is_bundle(Path::new("Song.flp")));
        for (index, (ending, _)) in TYPES.iter().enumerate() {
            assert_eq!(*ending, ending.to_lowercase());
            assert!(TYPES[..index].iter().all(|(other, _)| other != ending), "{ending} is twice");
        }
    }

    #[test]
    fn tempo_key_and_version_are_read() {
        let dir = tempfile::tempdir().unwrap();
        for (ending, bytes, key, version) in projects() {
            let path = dir.path().join(format!("a.{ending}"));
            fs::write(&path, bytes).unwrap();
            let expected = Metadata {
                bpm: Some(145.5),
                key: key.map(str::to_owned),
                version: version.map(str::to_owned),
            };
            assert_eq!(read(&path), expected, "{ending}");
        }
        let logic = read(&logic_project(dir.path(), LOGIC_SONG));
        assert_eq!((logic.bpm, logic.key.as_deref()), (Some(145.5), Some("F# minor")));
        assert_eq!(logic.version.as_deref(), Some("12.3"));
        assert_eq!(read(&dir.path().join("gone.als")), Metadata::default());
    }

    #[test]
    fn what_is_not_sure_stays_unknown() {
        let tempo_of = |bytes: &[u8]| cubase(bytes).bpm;
        assert_eq!(tempo_of(&tempo_track(1, 0.4, 120.0, 0)), Some(150.0), "its own tempo");
        assert_eq!(tempo_of(&tempo_track(2, 0.5, 145.0, 1)), None);
        assert_eq!(ableton(&LIVE.replace("\"0\"", "\"4\"")).key, None, "two different keys");
        assert_eq!(ableton(&LIVE.replace("Minor", "")).key, None);
        let live_12 = LIVE.replace("RootNote", "Root").replace("Minor", "13");
        assert_eq!(ableton(&live_12).key.as_deref(), Some("C# harmonic minor"));
        let live_8 = LIVE.replace("Manual", "FloatEvent Time=\"-63072000\"");
        assert_eq!(ableton(&live_8).bpm, Some(145.5));
        let default = r#"<timeFormatState beatsPerMinute="120" linkToDefaultTimeSettings="true"/>"#;
        assert_eq!(audition(default).bpm, None);
        assert_eq!(ardour(r#"<TempoMap><Tempo npm="120" note-type="8"/>"#).bpm, None);
        for wrong in ["", "NaN", "inf", "-120", "0", "1e9", "120 "] {
            assert_eq!(tempo_in(wrong), (wrong == "120 ").then_some(120.0), "{wrong}");
        }
    }

    #[test]
    fn damaged_files_are_no_problem() {
        let dir = tempfile::tempdir().unwrap();
        // `parse`, because `read` would hide a panic.
        let check = |ending: &str, bytes: &[u8]| {
            if ending == "logicx" {
                return parse(&logic_project(dir.path(), bytes));
            }
            let path = dir.path().join(format!("a.{ending}"));
            fs::write(&path, bytes).unwrap();
            parse(&path)
        };
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as usize
        };
        let logic = ("logicx", LOGIC_SONG.to_vec(), None, None);
        for (ending, bytes, ..) in projects().into_iter().chain([logic]) {
            for end in (0..bytes.len()).step_by(5) {
                let bpm = check(ending, &bytes[..end]).and_then(|metadata| metadata.bpm);
                assert!(bpm.is_none_or(|bpm| bpm == 145.5), "{ending} cut at {end}: {bpm:?}");
            }
            for _ in 0..15 {
                let mut changed = bytes.clone();
                for _ in 0..3 {
                    let at = random() % changed.len();
                    changed[at] = random() as u8;
                }
                check(ending, &changed);
                let noise: Vec<u8> = (0..random() % 300).map(|_| random() as u8).collect();
                check(ending, &noise);
                // With a start that is right, more of the reader sees it.
                check(ending, &[&bytes[..bytes.len() / 2], &noise].concat());
            }
        }
    }
}
