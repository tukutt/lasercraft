# Export

File > Export writes the active sheet or the selection as SVG, PDF, DXF or PNG,
through the same `export_file` action as the CLI and MCP. `export.rs` in
`lasercraft-model` picks the objects, the page and the fill rule once; each
format only writes them.

- What the canvas shows is exported: hidden objects are left out, clipping masks
  apply, text becomes outlines, images keep their source pixels.
- Letters, codes and closed shapes set to Engrave are filled black. Everything
  else is a 0.2 mm black line.
- The whole sheet gives a page the size of the sheet. A selection gives a page
  cropped to it, line widths included.
- PDF and DXF are at real size: the PDF page is in points (72 to the inch), the
  DXF is in millimetres with `y` upwards. PDF, SVG and PNG hold images; a DXF
  can't, so the reply says how many were left out.
- DXF curves are polylines within 0.01 mm of the curve.
- A PNG is drawn on white and records its resolution. A picture over 2^26 pixels
  is refused.
- Registration marks are ringed crosses centred 8 mm outside the corners of the
  artwork's box, on their own layer in a DXF. The page grows to hold them. The
  reply gives their centres on the sheet, the points to find with the crosshair
  when the print is on the bed.

Pending edits block an export before the file chooser and again on return.
Cancel writes nothing. An export does not mark the project saved or change its
path, revision or history. Use Save As for an editable project.
