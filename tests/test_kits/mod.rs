//! Made-up kits like the ones people share, none of them made by RUMBLE. Each has the
//! things that could get lost when a kit is opened, changed and saved again.
//!
//! `cargo test --test kit_edit write_the_test_kits -- --ignored` writes them all to the
//! folder in `RUMBLE_TEST_KITS`, to try them by hand.

#![allow(dead_code)]

use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

/// A kit on disk. `outer` is the folder around it: the settings of the kit itself are a
/// file beside the kit folder, and so may be other kits.
pub struct TestKit {
    pub outer: PathBuf,
    pub folder: PathBuf,
}

/// Makes a kit in a folder.
pub type Make = fn(&Path) -> TestKit;

pub const ALL: [(&str, Make); 7] = [
    ("flat", flat),
    ("shared", shared),
    ("nested", nested),
    ("odd-names", odd_names),
    ("odd-nfo", odd_nfo),
    ("damaged", damaged),
    ("messy", messy),
];

/// Writes files into one folder, each with an old date. A file that is written again
/// gets a new date, even with the same contents, so the tests notice it.
struct Writer {
    outer: PathBuf,
    kit: String,
    count: u32,
}

impl Writer {
    fn new(outer: &Path, kit: &str) -> Self {
        fs::create_dir_all(outer.join(kit)).unwrap();
        Self { outer: outer.to_owned(), kit: kit.to_owned(), count: 0 }
    }

    /// `path` starts in the kit folder, or beside it with `../`.
    fn file(&mut self, path: &str, contents: impl AsRef<[u8]>) {
        let target = match path.strip_prefix("../") {
            Some(beside) => self.outer.join(beside),
            None => self.outer.join(&self.kit).join(path),
        };
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        assert!(!target.exists(), "{path} is there twice, maybe with other capitals");
        fs::write(&target, contents).unwrap();
        self.count += 1;
        let age = Duration::from_secs(1_600_000_000 + u64::from(self.count) * 60);
        let file = File::options().write(true).open(&target).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + age).unwrap();
    }

    fn folder(&mut self, path: &str) {
        fs::create_dir_all(self.outer.join(&self.kit).join(path)).unwrap();
    }

    /// A short sound of its own for each path.
    fn wav(&mut self, path: &str) {
        self.file(path, wav(path));
    }

    /// A sound in the format of the extension, with the path behind it.
    fn tone(&mut self, path: &str) {
        let kind = path.rsplit('.').next().unwrap().to_lowercase();
        let tone = fs::read(format!("tests/fixtures/tone.{kind}")).unwrap();
        self.file(path, [&tone, path.as_bytes()].concat());
    }

    fn picture(&mut self, path: &str, color: [u8; 3]) {
        self.file(path, picture(path, color));
    }

    fn done(self) -> TestKit {
        TestKit { folder: self.outer.join(&self.kit), outer: self.outer }
    }
}

/// 16-bit mono, 60 ms. The pitch and the loudness come from the name.
pub fn wav(name: &str) -> Vec<u8> {
    let seed = name.bytes().fold(7u32, |sum, byte| sum.wrapping_mul(31).wrapping_add(byte.into()));
    let step = 0.01 + f64::from(seed % 997) / 4000.0;
    let loudness = 8000.0 + f64::from(seed / 997 % 20_000);
    let sound = |at: u32| {
        let at = f64::from(at);
        ((at * step).sin() * loudness * (1.0 - at / 2646.0)) as i16
    };
    let data: Vec<u8> = (0..2646).flat_map(|at| sound(at).to_le_bytes()).collect();
    riff(&[(b"fmt ", &format(1, 1, 16)), (b"data", &data)])
}

fn format(tag: u16, channels: u16, bits: u16) -> Vec<u8> {
    let block = channels * bits / 8;
    [
        &tag.to_le_bytes()[..],
        &channels.to_le_bytes(),
        &44_100u32.to_le_bytes(),
        &(44_100 * u32::from(block)).to_le_bytes(),
        &block.to_le_bytes(),
        &bits.to_le_bytes(),
    ]
    .concat()
}

fn riff(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut body = b"WAVE".to_vec();
    for (id, data) in chunks {
        body.extend_from_slice(*id);
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(data);
        body.resize(body.len().next_multiple_of(2), 0);
    }
    [b"RIFF", &(body.len() as u32).to_le_bytes()[..], &body].concat()
}

fn picture(name: &str, color: [u8; 3]) -> Vec<u8> {
    use image::ImageFormat;
    let mut file = std::io::Cursor::new(Vec::new());
    let format = if name.ends_with(".png") { ImageFormat::Png } else { ImageFormat::Jpeg };
    image::RgbImage::from_pixel(48, 24, image::Rgb(color)).write_to(&mut file, format).unwrap();
    file.into_inner()
}

/// A ZIP with one sample.
fn zip_with(path: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(path, zip::write::SimpleFileOptions::default()).unwrap();
    std::io::Write::write_all(&mut zip, &wav(path)).unwrap();
    zip.finish().unwrap().into_inner()
}

fn utf16(text: &str) -> Vec<u8> {
    let units = text.encode_utf16().flat_map(u16::to_le_bytes);
    [0xFF, 0xFE].into_iter().chain(units).collect()
}

/// Samples in one folder, with nothing else. The most common free kit.
pub fn flat(outer: &Path) -> TestKit {
    let mut kit = Writer::new(outer, "Free Drums 2024");
    for name in ["808 Long.wav", "Clap 1.wav", "Hat 1.wav", "Kick 1.wav", "Kick 2.wav"] {
        kit.wav(name);
    }
    kit.done()
}

/// A tidy kit as producers sell it: numbered folders with colors, icons and pictures,
/// presets, a license, and the settings of the kit beside its folder. Another kit lies
/// next to it.
pub fn shared(outer: &Path) -> TestKit {
    let mut kit = Writer::new(outer, "@someproducer - NIGHT SHIFT (Drum Kit)");
    let folders = [
        ("01 - 808s", "808"),
        ("02 - Kicks", "Kick"),
        ("03 - Snares", "Snare"),
        ("04 - Hats", "Hat"),
    ];
    for (at, (folder, sound)) in folders.into_iter().enumerate() {
        for name in ["Ghost", "Neon", "Rainy (C#)"] {
            kit.wav(&format!("{folder}/{sound} - {name} @someproducer.wav"));
        }
        let picture = format!("images/{}.png", sound.to_lowercase());
        kit.picture(&picture, [40 * at as u8, 20, 90]);
        kit.file(
            &format!("{folder}.nfo"),
            format!(
                "Color=$FF{:02X}20\r\nIconIndex={}\r\nBitmap={picture}\r\nHeightOfs=4\r\n\
                 SortGroup={}\r\nTip={sound}s from NIGHT SHIFT\r\n",
                60 * at,
                7 + at,
                at + 1,
            ),
        );
    }
    kit.file("images.nfo", "Visible=False\r\n");
    kit.tone("05 - Loops/Melody 140bpm Cmin.mp3");
    kit.tone("05 - Loops/Drums 150bpm.ogg");
    kit.tone("05 - Loops/Perc 128bpm.flac");
    // FL Studio lists these too, and RUMBLE has no use for them.
    kit.file("06 - Presets/Glide.fst", b"FLhd\x06\0\0\0\x30\0\x01\0\x60\0FLdt preset");
    kit.file("06 - Presets/Mixer.fst", b"FLhd\x06\0\0\0\x20\0\x01\0\x60\0FLdt mixer");
    kit.file(
        "07 - MIDI/Bounce 140.mid",
        b"MThd\0\0\0\x06\0\0\0\x01\0\x60MTrk\0\0\0\x04\0\xFF\x2F\0",
    );
    kit.file("Demo Project.flp", b"FLhd\x06\0\0\0\0\0\x01\0\x60\0FLdt project");
    kit.file("READ ME FIRST.txt", "Thanks for buying!\r\nCredit @someproducer.\r\n");
    kit.file("License.pdf", b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n%%EOF\n");
    kit.file("More kits.url", "[InternetShortcut]\r\nURL=https://example.com/\r\n");
    kit.file(
        "../@someproducer - NIGHT SHIFT (Drum Kit).nfo",
        "Color=$F0B000\r\nBitmap=@someproducer - NIGHT SHIFT (Drum Kit)/images/cover.png\r\n\
         Tip=NIGHT SHIFT by @someproducer\r\n",
    );
    kit.picture("images/cover.png", [240, 176, 0]);
    kit.wav("../Another Kit/Kicks/Kick 1.wav");
    kit.file("../Another Kit/Kicks.nfo", "Color=$00FF00\r\n");
    kit.file("../Another Kit.nfo", "Color=$00FFFF\r\n");
    kit.done()
}

/// Folders in folders, equal names in different folders, samples outside of all folders,
/// and folders with nothing in them.
pub fn nested(outer: &Path) -> TestKit {
    let mut kit = Writer::new(outer, "Vault");
    kit.wav("Intro Tag.wav");
    kit.wav("Drums/Loose Rim.wav");
    for folder in ["Drums/Kicks/Hard", "Drums/Kicks/Soft", "Drums/Snares/Hard", "FX/Risers/Long"] {
        kit.wav(&format!("{folder}/1.wav"));
        kit.wav(&format!("{folder}/2.wav"));
        kit.file(&format!("{folder}.nfo"), "Color=$2060F0\r\n");
    }
    // The same sound twice. Both have to stay.
    let twin = wav("twin");
    kit.file("Drums/Kicks/Twin.wav", &twin);
    kit.file("FX/Twin.wav", &twin);
    kit.file("Drums/Kicks.nfo", "Color=$0000FF\r\nSortGroup=2\r\n");
    kit.file("Drums.nfo", "SortGroup=1\r\n");
    kit.folder("Coming Soon");
    kit.file("Coming Soon.nfo", "Tip=More in vol. 2\r\n");
    kit.folder("FX/Empty/Emptier");
    kit.done()
}

/// Names that programs trip over. All of them are allowed on Windows.
pub fn odd_names(outer: &Path) -> TestKit {
    let mut kit = Writer::new(outer, "ＤＡＲＫ ✦ Kit vol.2 [100% FREE]");
    kit.wav("Kicks & 808's/KICK LOUD.WAV");
    kit.wav("Kicks & 808's/Kick.wav.wav");
    kit.wav("Kicks & 808's/Kick 100%20 #1 [hard] {v2}.wav");
    kit.wav("Kicks & 808's/ Kick with a space first.wav");
    kit.wav("Kicks & 808's/.hidden kick.wav");
    kit.wav("Kicks & 808's/Kick  two  spaces.wav");
    kit.file("KICKS & 808'S.NFO", "color=$0000FF\r\n");
    // One "é" is one character, the other is an "e" and an accent.
    kit.wav("Été/Café.wav");
    kit.wav("Été/Cafe\u{301}.wav");
    kit.wav("スネア/スネア 01.wav");
    kit.file("スネア.nfo", "Tip=スネア\r\n");
    kit.wav("🔥 Hats 🔥/🔥.wav");
    kit.file("🔥 Hats 🔥.nfo", "Color=$0060FF\r\n");
    // A no-break space, as RUMBLE names the row above a picture.
    kit.wav("Perc\u{a0}Loops/Shaker\u{a0}1.wav");
    kit.wav("Vol.1/Tom.wav");
    kit.file("Vol.1.nfo", "Color=$123456\r\n");
    kit.wav(&format!("Long/{}.wav", "long name ".repeat(9).trim_end()));
    kit.wav("images/A sample in the folder for images.wav");
    kit.wav("con artist/Snare.wav");
    // Next to a folder with the same name but for the spaces.
    kit.wav("Rims/Rim.wav");
    kit.wav(" Rims/Rim.wav");
    kit.wav("\u{a0}/A sample in a folder without a name.wav");
    kit.done()
}

/// Settings files as other tools and people write them.
pub fn odd_nfo(outer: &Path) -> TestKit {
    let mut kit = Writer::new(outer, "NFO Zoo");
    let files: [(&str, Vec<u8>); 13] = [
        ("Ansi", b"Tip=Sch\xF6ne Kicks \x96 hart\r\nColor=$0000FF\r\n".to_vec()),
        ("Utf8 mark", b"\xEF\xBB\xBFColor=$00FF00\r\nTip=caf\xC3\xA9\r\n".to_vec()),
        ("Utf16", utf16("Color=$FF0000\r\nTip=caf\u{e9}\r\n")),
        ("Unix lines", b"Color=$00FFFF\nTip=no return\n".to_vec()),
        ("No last line end", b"Color=$00FFFF\r\nIconIndex=-101".to_vec()),
        (
            "Unknown lines",
            b"; made with SomeTool 1.2\r\n[Folder]\r\nVisible=True\r\nFontSize=12\r\n\
              Color=$FF8000\r\n\r\n\r\nX-Custom = keep me \r\n"
                .to_vec(),
        ),
        ("Twice", b"Color=$0000FF\r\nColor=$00FF00\r\nTip=a\r\nTIP=b\r\n".to_vec()),
        (
            "Odd values",
            b"Color=red\r\nIconIndex=lots\r\nSortGroup=\r\nHeightOfs=-9999\r\n".to_vec(),
        ),
        ("Alpha", b"Color=$80FF8000\r\n".to_vec()),
        ("Decimal", b"Color=255\r\n".to_vec()),
        ("Blank", Vec::new()),
        ("Backslashes", b"Bitmap=art\\snare.jpg\r\n".to_vec()),
        ("Binary", vec![0, 1, 2, 0xFF, 0, 0x80, 13, 10, 0]),
    ];
    for (folder, text) in files {
        kit.wav(&format!("{folder}/{folder} 1.wav"));
        kit.file(&format!("{folder}.nfo"), text);
    }
    // Pictures: shared by two folders, missing, outside of the kit, and not a picture.
    kit.picture("art/snare.jpg", [200, 30, 30]);
    kit.picture("art/nobody uses this.png", [1, 2, 3]);
    kit.picture("../shared art.png", [9, 99, 9]);
    kit.file("art/fake.png", "this is text");
    for (folder, picture) in [
        ("Shares a picture", "art/snare.jpg"),
        ("Missing picture", "art/gone.png"),
        ("Picture outside", "../shared art.png"),
        ("Picture on a disk", "C:\\Users\\someone\\Desktop\\cover.png"),
        ("Fake picture", "art/fake.png"),
        ("Folder as picture", "art"),
    ] {
        kit.wav(&format!("{folder}/{folder} 1.wav"));
        kit.file(&format!("{folder}.nfo"), format!("Bitmap={picture}\r\nHeightOfs=3\r\n"));
    }
    // Settings with no folder: for a sample, for a folder that is gone, and release notes.
    kit.wav("Single.wav");
    kit.file("Single.nfo", "Color=$0000FF\r\n");
    kit.file("Single.wav.nfo", "Tip=for one sample\r\n");
    kit.file("Removed long ago.nfo", "Color=$0000FF\r\n");
    kit.file("release.nfo", b"\xDA\xC4\xC4 SOME GROUP \xC4\xC4\xBF\r\n presents a drum kit\r\n");
    kit.file("Ansi/Ansi.nfo", "Color=$101010\r\n");
    kit.done()
}

/// Samples that can't be played, or have more in them than sound.
pub fn damaged(outer: &Path) -> TestKit {
    let mut kit = Writer::new(outer, "Old Hard Drive");
    let whole = wav("whole");
    kit.file("Kicks/Fine.wav", &whole);
    kit.file("Kicks/Cut off.wav", &whole[..900]);
    kit.file("Kicks/Only a header.wav", &whole[..44]);
    kit.file("Kicks/Empty.wav", "");
    kit.file("Kicks/Text.wav", "this is not a sound");
    kit.file("Kicks/Zeros.wav", vec![0; 4096]);
    let name = "Kicks/Really an mp3.wav";
    kit.file(name, fs::read("tests/fixtures/tone.mp3").unwrap());
    // What samplers and FL Studio store beside the sound: loop points, tempo, cue points.
    let data = &whole[44..];
    let chunks = riff(&[
        (b"fmt ", &format(1, 1, 16)),
        (b"smpl", &[1; 60]),
        (b"acid", &[2; 24]),
        (b"data", data),
        (b"cue ", &[0; 4]),
        (b"LIST", b"INFOIART\x04\0\0\0abc\0"),
        (b"odd!", b"unknown"),
    ]);
    kit.file("Loops/Loop points.wav", chunks);
    let float: Vec<u8> =
        (0..2000).flat_map(|at| (f64::from(at) / 9.0).sin().to_le_bytes()).collect();
    kit.file("Loops/64-bit.wav", riff(&[(b"fmt ", &format(3, 1, 64)), (b"data", &float)]));
    kit.file(
        "Loops/24-bit stereo.wav",
        riff(&[(b"fmt ", &format(1, 2, 24)), (b"data", &data[..5286])]),
    );
    kit.file("Empty only/Nothing.wav", "");
    kit.file("Empty only.nfo", "Color=$0000FF\r\n");
    kit.done()
}

/// What computers and programs leave behind, and files with names that RUMBLE itself uses.
pub fn messy(outer: &Path) -> TestKit {
    let mut kit = Writer::new(outer, "Downloads Kit");
    kit.wav("Kicks/Kick 1.wav");
    kit.wav("Kicks/Kick 2.wav");
    kit.file("Kicks.nfo", "Color=$0000FF\r\nBitmap=images/Kicks.png\r\n");
    kit.picture("images/Kicks.png", [200, 0, 0]);
    kit.picture("images/Kicks (old).png", [100, 0, 0]);
    kit.file("Kicks/desktop.ini", "[.ShellClassInfo]\r\nIconResource=folder.ico,0\r\n");
    kit.file("Kicks/folder.ico", b"\0\0\x01\0\0\0");
    kit.file("Kicks/Kick 1.wav.asd", b"\x80ableton analysis");
    kit.file("Kicks/Kick 1.wav.reapeaks", b"RPKN");
    kit.file("Kicks/Kick 2.sfk", b"SFPK");
    kit.file("Thumbs.db", b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1");
    kit.file(".DS_Store", b"\0\0\0\x01Bud1");
    kit.file("Kicks/._Kick 1.wav", b"\0\x05\x16\x07\0\x02\0\0Mac OS X");
    kit.file("__MACOSX/Kicks/._Kick 2.wav", b"\0\x05\x16\x07\0\x02\0\0Mac OS X");
    kit.file("bonus.zip", zip_with("Bonus/Kick 9.wav"));
    // The row above a picture, for a picture that is broken.
    kit.folder("Snares/\u{a0}");
    kit.file("Snares/\u{a0}.nfo", "Bitmap=../images/broken.png\r\n");
    kit.file("images/broken.png", b"\x89PNG\r\n\x1a\n and then nothing");
    kit.file("Kicks/notes", "no extension");
    kit.file("Kicks/Kick 1.txt", "layered from two kicks");
    kit.file("Serum/Bass.fxp", b"CcnK\0\0\0\0FPCh");
    kit.file("Kontakt/Drums.nki", b"\x12\x90\xA8\x7F");
    kit.wav("Snares/Snare (1).wav");
    kit.wav("Snares/Snare (1) (1).wav");
    kit.wav("Snares/Snare copy.wav");
    // As if an earlier save had stopped, or somebody keeps their own backup.
    kit.file("~rumble-export-1/keep.txt", "not made by this RUMBLE");
    kit.wav("Backup/Kicks/Kick 1.wav");
    kit.file("Kicks/Kick 1.wav.bak", "an older kick");
    kit.done()
}

/// What is known about one file or folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    Folder,
    File { contents: Vec<u8>, modified: SystemTime },
}

/// Everything below a folder, also empty folders.
pub fn snapshot(folder: &Path) -> BTreeMap<String, Seen> {
    let mut found = BTreeMap::new();
    let mut waiting = vec![folder.to_path_buf()];
    while let Some(next) = waiting.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(folder).unwrap().to_str().unwrap().replace('\\', "/");
            let seen = if path.is_dir() {
                waiting.push(path);
                Seen::Folder
            } else {
                let modified = fs::metadata(&path).unwrap().modified().unwrap();
                Seen::File { contents: fs::read(&path).unwrap(), modified }
            };
            found.insert(name, seen);
        }
    }
    found
}

/// What differs between two snapshots, one line for each file: `- gone`, `+ new`,
/// `~ other contents`, `t only the date`.
pub fn differences(before: &BTreeMap<String, Seen>, after: &BTreeMap<String, Seen>) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, old) in before {
        match (old, after.get(name)) {
            (_, None) => lines.push(format!("- {name}")),
            (Seen::File { contents: a, .. }, Some(Seen::File { contents: b, .. })) if a != b => {
                lines.push(format!("~ {name}"));
            }
            (old, Some(new)) if old != new => lines.push(format!("t {name}")),
            _ => {}
        }
    }
    lines.extend(after.keys().filter(|name| !before.contains_key(*name)).map(|n| format!("+ {n}")));
    lines
}
