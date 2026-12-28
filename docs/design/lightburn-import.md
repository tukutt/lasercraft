# LightBurn projects

`open_project` and `open_file` (and the app's **Open**) read LightBurn's `.lbrn2` and older `.lbrn` files as a new, unsaved project named after the file. The parser is `crates/model/src/lbrn_import.rs`. LightBurn publishes no description of its files; what follows comes from public notes and from files its users share under open licences (`tests/fixtures/lightburn`).

## The file

XML with a `LightBurnProject` root. Lengths are millimetres and Y points up. `MirrorX` and `MirrorY` say that the machine's origin is on the right or at the top; LightBurn then shows the same coordinates mirrored, and so does the import.

- `CutSetting` elements hold the settings of vector layers and `CutSetting_Img` those of images. Both are numbered on their own by `index`, and a shape names its setting with `CutIndex`. `priority` is the order they run in. Numbers 30 and 31 are the tool layers T1 and T2. The layer colour comes from the number.
- `Shape` elements have a `Type` and an `XForm` of six numbers, applied before the group's.
  - `Rect` (`W`, `H`, corner radius `Cr`), `Ellipse` (`Rx`, `Ry`) and `Polygon` (`Rx`, `Ry`, `N` corners) are centred on their origin.
  - `Path` has a `VertList` such as `V10 20c0x1c1x5c1y6` and a `PrimList` such as `L0 1B1 2`, or `LineClosed` or `LineOpen`. `c0` is the handle leaving a point and `c1` the one arriving. A coordinate that is 0 is left out, and a lone `x1` means no handle. Paths with the same `VertID` or `PrimID` share the list, which only one of them holds. The older format has `V` and `P` elements instead.
  - `Text` holds its outlines in `BackupPath`, with a copy of the text's own place that must not be applied again.
  - `Bitmap` is a `W` by `H` box centred on its origin, with a PNG in `Data` whose first row is at the lowest y. Copies leave `Data` out and have the same `File` and `SourceHash`.
  - `Group` has `Children`.

## What becomes of it

- The drawing is centred on the bed at its real size, because LightBurn's position is for another machine. Guides on the tool layers don't count, unless there is nothing else.
- Each LightBurn layer becomes a layer with the nearest free colour, in the same order. A layer switched off keeps its output off, and a hidden one has hidden objects.
- A Fill or Offset Fill layer becomes Engrave. A Line layer becomes Score, since the file doesn't say whether it cuts. The tool layers become Info, which never reaches the laser.
- **Power, speed and passes are never applied.** They were chosen for another laser, so they appear in the layer's name, as in `Outline (LightBurn: 35 %, 20 mm/s)`, and the objects start with Lasercraft's defaults.
- LightBurn fills all shapes of a layer together and leaves bare what an even number of them cover. Lasercraft fills each object on its own, so shapes that lie over each other on a Fill layer become one compound path. Shapes whose outlines cross stay separate, with a note.
- Text becomes outlines. Text without outlines in the file is skipped and named.

The notes also name what isn't imported: kerf, lead-ins, tabs and perforation, second operations of a layer, image adjustments and masks, and unknown objects. Paths of images on disk are never opened.

## Limits

Files are treated as hostile: 128 MiB, a million elements, 128 levels, 64 attributes each, no document type or entities, 64 images and their pixels, 32,768 segments in a path, a million in all however often a list is shared, and numbers up to a million. A file past the first ones is refused; an object past the others is left out with a note.
