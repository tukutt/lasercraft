# Printing with the inkjet module

The inkjet module takes the laser's place and prints cyan, magenta and yellow.
There is no white and no black ink. This note says what a print is made of, where
each fact comes from and what is not known. The picture itself comes from
[print artwork](print-artwork.md).

Nothing here comes from a published format. The facts were observed: requests
and files of complete reference jobs on the simulator, and the change in a dot
file when one row, one column or one colour of its picture changes.

## A print task

The task is `ink_print.zip` with tool type `Printer`, inside the ordinary job
archive. It holds the program, `print_gcode.txt`, and one dot file for each band.
Dot files are named after their content, so the program also identifies the
picture.

- **Page.** 635 by 1212 dpi, corrected by 1.001 across and 0.995 down as in the
  reference. Only this density was observed, so no other is offered.
- **Bands.** A pass covers 684 rows and the next one starts 171 rows higher, a
  step of 3.615 mm. Four bands cross every row, from the bottom of the picture up.
- **Dot file.** 16 bytes, then a column of 272 bytes for each 1/25 mm, from the
  right edge. A column has 18 groups of 120 bits; 2052 of them are the 684
  nozzles of the three colours. The colours sit side by side in the head, so each
  nozzle has its own lead and 70 columns follow the page.
- **Passes** print each band over again, 1 to 10 times.
- **Heights.** The head prints at Distance less 1 mm and rises 3 mm between
  passes.
- **Start.** The head sprays on the test papers beside the bed. Their place
  depends on the support: baseplate or riser.
- **End.** Above 12 mm of Distance the program goes to the cover's place. Nearer,
  nothing covers the head, so a person always has to.
- **Offset.** Two calibration points in the machine give X and Y, in a straight
  line over the height. A machine that was never calibrated uses 36 and -7 mm.

## Colours

`Separation` turns a colour into ink. A colour is taken as some black, some of
two inks together and some of one alone. The amounts for full tones at each
Intensity were measured on flat squares. Colours are printed a tenth further from
grey, as in the reference. Transparent and white pixels get no ink at all.

The dots are spread by our own error diffusion.

## Compared with the reference

The same eight squares, 38 by 18 mm, at the same place, Distance and calibration,
both read by the simulator:

- The program has the same lines in the same order. Every height is the same and
  every position is within 0.011 mm.
- Ink over each square is within 1 % of all dots; a mid grey is within 2.5 %.

Known differences:

- A single dot falls elsewhere, since the diffusion is our own.
- The reference shares a row's dots between its four bands loosely: at full ink a
  quarter of them fall twice and a quarter are missing. Ours gives each dot to
  one band, so the total ink is the same and the coverage is even.
- A nozzle never fires in two columns less than four apart. The reference
  sometimes does.

## Limits

- Print area: 4 to 300 mm across, 13 to 299 mm down.
- Distance: 24 mm at most. Under 4 mm the head would have to rise above its top.
  What the machine then does is not known, so it is refused.
- Calibration outside 33 to 39 and -10 to -4 mm is refused.

## To read on the machine

- Whether the cover has to be taken off and put back by hand every time.
- The printed size of a long picture. The step and the density of the rows differ
  by 0.4 %, about 1 mm over the whole height.
- What happens with a Distance under 4 mm.
- The real colours, which no simulator can show.
