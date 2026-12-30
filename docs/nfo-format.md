# FL Studio NFO files: what is known

Image-Line documents almost nothing about these files. RUMBLE follows the sources
below, looked up in December 2026, and what two test kits showed in FL Studio.

## Seen in FL Studio

- `Color` has blue first: `$0000FF` is red. `$FF0000FF` and `255` are the same red.
  It colors the name and the icon. Some themes hide it; the default theme shows it.
- `IconIndex=7` shows an icon in place of the folder, and a folder with a `SortGroup` comes before those without.
- The highest `SortGroup` is first and 1 is last: a kit with 808s=1 to PRESETS=11 had PRESETS
  at the top and 808s at the bottom. No setting for the direction is documented.
- `Bitmap` is drawn in its full size in pixels, under the name, also while the folder
  is closed. `../images/x.png` works.
- `Visible=False` in `images.nfo` hides that folder, and its images still show.
- A folder inside can have its own image, also when it is empty. So the exported kit has
  images on a small folder inside, which shows once the folder around it is open. The
  option "Show images only after opening the folder" turns that off.

- That small folder is named with a no-break space (`U+00A0`), so its row shows no name,
  only the icon. `Color` colors that icon. With "Name" on, it is called `Cover`.

- Letters, digits, a star, an arrow, a heart and scissors work as icons, and so does
  `IconIndex=-101`. Icons are drawn in full size, so wide ones cover the name.

- An image 300 pixels wide showed whole in a browser about 430 pixels wide. So no ready-made
  layout (`core/image_layout.rs`) is wider than that. A narrower browser can still cut it off.

Not checked: what `HeightOfs` adds.

## Sources

| What RUMBLE does | Evidence | How sure |
|---|---|---|
| The highest `SortGroup` is first, 1 is last, then come folders without a group | Seen in FL Studio, and [kitforge][kitforge] does the same. [Image-Line's manual][manual] says 1 is at the top. The browser must be set to sort by "Group" | Seen |
| `Kicks.nfo` sits next to the `Kicks` folder, not inside it | [kitforge][kitforge], [Drum Kit Designer][designer] and [NFO Tool][nfotool] all do this | Three tools agree |
| `Color=$BBGGRR`, with blue first | kitforge and Drum Kit Designer. NFO Tool writes `$RRGGBB` | Seen in FL Studio |
| `$AABBGGRR` is read too | kitforge | One tool |
| `Bitmap=` is a path from the folder that holds the NFO file, with `/` | kitforge | One tool |
| `HeightOfs` makes the row higher | Drum Kit Designer: "extra row spacing" | One tool. Unit and range are unknown |
| `Tip` is the text shown on hover | All three tools | Three tools agree |
| `IconIndex` is a character of the font `ILGlyphsEx` that FL Studio installs: number = character - `0xF100` | Seen in FL Studio 2026 for 773, 52 and -101. Two tools agree | Seen |
| Characters that the font lacks come from a Windows font | Seen for a letter, a digit, a star, an arrow, a heart and scissors | Seen |
| Icons keep their size, about 16 pixels, and the name starts about 1.2 times that further on. A wider icon covers the name | Measured in one screenshot, with number -61631 | Seen |

Rows with the same `SortGroup` are taken to be sorted by name. So RUMBLE numbers the
folders down to 1 and gives the small folder with an image the highest number, unless it was
moved. Projects and templates from before 0.6.1 had 1 first and are turned around once.

The setting in FL Studio is on the browser's tab: right-click, View, Sort files by, Group.

## Gradients

No source shows a way to give one folder two colors: `Color` holds one, and neither
Image-Line's manual nor the tools above mention another field. kitforge and Drum Kit
Designer call it a gradient when several folders each get a step of it. RUMBLE does
the same, and can also draw a gradient as an image for `Bitmap`. That FL Studio has
no hidden field for it is likely, not proven.

RUMBLE's own choices, for lack of evidence:

- Names of fields ignore case, and the first one counts when a field is there twice.
- Files are written as UTF-8 without a byte order mark, with Windows line ends. The
  editor points out tooltips with letters outside ASCII.
- Unknown lines are never removed. `Visible=True` is one that kitforge writes.

## Icons

RUMBLE doesn't offer icons that are too large (`WIDEST` and `TALLEST` in
`core/icon_catalog.rs`). The height is worked out from the 21 pixels between two rows.

`core/icon_catalog.rs` has the rule (`char_of` and `index_of`), and nothing else
depends on it. The font has pictures in the places of `A` to `Z` and `a` to `z`: `A`
is a keypad with a piano. So RUMBLE takes letters, digits and marks from the wide
forms, `U+FF01` to `U+FF5E`, which the font lacks. They have positive numbers: `Ａ` is
3617.

The font belongs to Image-Line, so it is not in RUMBLE or its tests. RUMBLE reads
`Help\fonts\ILGlyphsEx.ttf` of the newest FL Studio it finds, or a copy in RUMBLE's
own font folder. The list of symbols in `core/icon_symbols.txt` has names from the
Unicode Character Database.

## Checking it in FL Studio

Put a folder `Test` with a file `Test.nfo` next to it in a folder that the browser
shows. With `Color=$0000FF` the name should be red. If it is blue, the order is
`$RRGGBB`, and only `Color::from_nfo` and `Color::to_nfo` in `core/nfo_engine.rs`
have to change. Two more folders with `SortGroup=1` and `SortGroup=2` show the
sort order: 2 has to be above 1.

[manual]: https://www.image-line.com/fl-studio-learning/fl-studio-online-manual/html/browser.htm
[kitforge]: https://github.com/mariguanin/kitforge
[designer]: https://github.com/willyswaggedout/Drum-Kit-Designer-By-Willyswaggedout
[nfotool]: https://www.kyxxx.uk/nfo-tool
