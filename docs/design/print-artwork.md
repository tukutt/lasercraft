# Artwork for printing

A layer whose tool prints goes out as one colour picture. This note says where
the colours come from and how the picture is made. The tool itself, its settings
and the machine's file format are not part of it.

## Colours of an object

A layer's colour names the layer and says which tool makes it. What an object
prints is kept apart, in `Document::print_styles`, one entry per object that was
given something:

- `paint`, for a shape or a text: the colour of its inside, the colour of its
  outline and the width of that line.
- `layer`, for an image: the colour layer it is on.

An object without an entry prints black: the inside of a closed shape, a 0.3 mm
line for an open one. Entries follow copies, arrays and pieces like the power
scale does. The field is left out of the file when it is empty, so older
projects are read and written unchanged and make the same jobs.

An image has no layer of its own and is laser work. One that was put on a layer
goes out with it only while that layer's tool prints (`Tool::prints`), and is
engraved as before otherwise.

## In the window

- **File > Import to print in colour…** opens an SVG or an image with its own
  colours on an Inkjet layer (`printed` of `import_bitmap_file`). Import keeps
  taking an SVG's outlines and engraving images.
- **Print in colour** and **Engrave with the laser**, in the Layer tab, move an
  image between the two (`set_images_printed`). It goes on the first Inkjet
  layer. A new one goes first in the list, so that a print comes before the cut
  that frees the part, and never on the colour that new shapes take while
  another is free: an outline to cut would be printed.
- **Inside** and **Outline**, in the Object tab, are the colours of a shape or a
  text (`set_print_colours`). They show only on an Inkjet layer. White is not
  offered, since it is not printed.
- The canvas shows printed objects in their print colours, the others in the
  colour of their layer.

## SVG files

Importing an SVG keeps its outlines, which is what the laser and the blades
follow. That import is unchanged. For printing, `import_bitmap_file` opens the
same file as one image with its own colours (`svg_picture.rs`).

It is an ordinary image: a PNG of 20 pixels per mm, at most 4096 a side, that is
shown, cropped and engraved like any other. The PNG also carries the drawing in
a private chunk, `svGC`, which `print_page` draws again at the density of the
print. So the project format is unchanged, an older version still opens the
file, and an edit of the pixels (Crop, Trace) drops the drawing, which then
prints from the pixels.

`resvg` reads and draws it (Apache-2.0 or MIT). The desktop app already built it
for its icons; the command line programs grow by 1.8 MB.

- The stored drawing is simplified: text is outlines, so no font is needed to
  open the project elsewhere. Text uses the fonts of the text tool. A missing
  one is replaced and named in a warning.
- Embedded images are decoded under the limits of imported ones and stored as
  PNG. A path or an address in the file is never followed.
- `usvg` converts a mask, clip, pattern, filter or marker again for each object
  that uses it, so masks of masks can fill the memory from a few hundred bytes.
  `svg_weight.rs` counts what a file grows to before `usvg` reads it, embedded
  drawings included, and refuses more than an estimated 1 GiB. At that limit,
  files of each kind took less than 1 GB in all.
- What the layers of the drawing take is counted before it is drawn. A file that
  needs too much is refused.
- A drawing with a blur, a shadow or another filter is drawn once as a whole, at
  most 4096 pixels a side, since a filter needs what lies around the band.

## The picture

`Document::print_page` takes the layers and two densities, across and down, and
returns the page: where it is on the bed, its size in pixels, and its pixels in
bands (`print_render.rs`).

- The pixel grid starts at the bed's corner, so pages of different layers line
  up. The page is the box of the artwork, cut to the bed.
- Pixels are 8-bit sRGB with straight alpha. Alpha 0 is where nothing is printed.
- Shapes are drawn from their curves at the density of the print. Clipping masks
  are applied there too, not to the picture's own pixels.
- A picture shrunk to half or less is averaged first. One that is enlarged is
  smoothed.
- A band takes about 64 MB at most, whatever the page. A 300 x 300 mm bed at
  1270 x 1212 dpi is 215 million pixels, about 860 MB at once.
