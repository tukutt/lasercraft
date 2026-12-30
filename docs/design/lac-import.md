# Bambu Suite laser projects

`open_project`, `open_file`, the app's **Open** and dropping the file on the design read a `.lac` file as a new, unsaved project named after the file. The parser is `crates/model/src/lac_import.rs`. No public description of the format was used: what follows was worked out by reading three projects of file version 01.06.01.05 and comparing them with the pictures they hold. No artwork from them is in this repository; the tests use an invented project.

## The file

A zip. Lengths are millimetres, Y points down, and a transform is six numbers in the order of an SVG matrix.

- `2D/2dmodel.json` holds the drawing: each canvas has objects with an `obj_id` and a `type`.
  - `PathObject`, `MultiLineObject` and `TextObject` have an outline in `path_data`, written as an SVG path.
  - `RectObject` has a corner (`start_x`, `start_y`) and a size.
  - `CurvedTextGroup` has its final outline in `result_setting`. The text and the arc it was made from are its components and are not drawn.
  - `RasterImage` names a PNG in `2D/Objects`. Its own units are pixels; the transform brings them to millimetres. Transparent parts burn nothing.
  - `AttachedGroup` has components: an `obj_id` and a transform each, multiplied from the outside in.
- `Metadata2D/project_settings.json` holds the plates. A canvas has batches of one material, and a batch has plates with components of their own; those, not the canvas's, say where things lie on the plate. `object_settings` gives each object a process and what it changes in the material's settings.
- `Metadata2D/… Process ….config` holds the settings of one material on one machine, by process. Some are missing: engraving can lack its line spacing. The thickness in the plate settings can be wrong and is not read.
- `machine_settings_name` ends with the laser's power, as in `H2S-10W`.

### Tabs

`tab_points` has a line of four values per tab, such as `8 6 0.5 1`:

1. the number of a command of the path, from 0, move commands included;
2. the number of the same piece when move commands are not counted;
3. how far along that line or curve the tab is, from 0 to 1;
4. 0 or 1. Its meaning is unknown.

The first two agree with the paths for every tab of the three projects. Drawn over the author's pictures, the tabs whose last value is 1 fall on the orange marks those pictures show, 98 to 100 % within two and a half pixels on nearly every plate, while points taken at random do not. Most of those whose last value is 0 do too, but on two objects about a fifth of them have no mark. They are all kept: a tab too many is cut by hand, a tab too few lets a part fall.

A line that does not agree with its path is left out and counted.

## What becomes of it

- One sheet per plate, named after its number and material. A plate past the edge of the bed is moved as one block when it fits, otherwise left as it is and named. Nothing is ever scaled.
- Line cutting becomes Cut, line engraving Score, filled engraving Engrave and picture engraving Image. Any other process leaves the object's output off. The layer that cuts runs last.
- **Power, speed, passes and line spacing are used only when the file's laser has the power of the owner's: the one fitted, else the one ticked in My machine, else the last one read**. The app then lists them as settings to test again. Otherwise, and while no laser is known, every operation starts at Lasercraft's defaults, and tabs are left uncut.
- Tabs are placed by hand tabs with the author's size and power. The cut then has the tab placement **By hand only**, so that outlines without tabs get none. Size and power belong to a sheet's cuts together: when they differ, the largest size and the lowest power are used, with a note about the size. Tabs on lines that do not close cannot be held and are counted, sheet by sheet.
- Brightness and contrast are brought as close as Lasercraft's own allow. A negative brightness multiplies the tones there and lowers them all alike here.
- Points left among the lines, shorter than a job can hold, are dropped. A picture in which nothing burns is skipped and named.
- When the pictures weigh too much together, those finer than 200 pixels per cm lose half their pixels each way.
- A picture's lines need 10 mm on the left and right for the head to turn round. The notes name the sheets to turn or move first, and those too large even then.

Not imported, and named when present: air assist, local contrast, crossed lines, cut and focus offsets, perforation, pauses, lowest power and image filters. A mirrored plate and round objects are named; no such file was available to check them.

## Limits

Files are treated as hostile: 512 MiB, 10,000 entries, 64 MiB of drawing, 16 MiB of plates, 1 MiB for each of 64 settings files, all counted while unpacking; 262,144 objects visited and a million path commands in all, however often a group or path is repeated; the group depth, object and picture limits of a Lasercraft project. A file past the first ones is refused; pictures past theirs are left out with a note.
