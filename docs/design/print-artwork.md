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
