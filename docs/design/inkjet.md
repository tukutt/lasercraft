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

## A print layer

Inkjet is one more [tool of a layer](layer-tools.md). Layers that follow each other
and have the same Intensity and Passes are printed as one picture; a print is
always a step of its own, since the module takes the laser's place.

- **Distance.** The module measures over the middle of its picture, with no
  correction, and stays there. The laser's value is another one, so each keeps its
  own, and both are measured again when the modules are changed.
- **Before a print**, the machine is read for each of: the module fitted, locked,
  without a fault, its cable connected, the key, the lid, the support and the
  electrostatic mat. The mat has to agree with the design, as for a blade. Each has
  its own message.
- **The cap.** The machine does not report it. A prepared print is refused until a
  person says that the cap is off, and every print asks again. Afterwards the app
  says to put it back, with a stronger message when the print was cancelled, failed
  or was lost, until a person says that it is on.
- **Ink test.** After the person has taken the cap off, the head enters its test mode,
  goes to X318 and Y218 (baseplate) or Y236 (riser), down to the paper, sprays each
  colour, goes up, moves 50 mm aside and leaves the mode. The app adds one check: the
  position has to be read over the papers before the head goes down. When the test is
  stopped or a step is refused, the head still goes up and leaves the mode. Whether
  the colours are there is the person's answer. No cleaning command is known, so the
  advice for a missing colour is cleaning by hand: the nozzle plate on a paper towel damp
  with warm water, or in a little warm water for 2 to 3 minutes when the ink has dried,
  with the chip and the contacts kept dry. The test is in the settings of a print layer,
  and in the Machine tab while the module is connected, with nothing selected.
- **Home** runs when a person asks for it, after the same checks as with a laser, with
  the module locked and without a fault. The machine can report that its homing was
  interrupted. The ink test, Distance and a print are then refused and offer Home;
  nothing starts by itself after it, and Distance never homes by itself as it does with
  a laser. The homing command is not tied to a module. What is not known is the height
  the print head travels at during homing, and whether it is raised first. So a person
  first confirms, once, that nothing on the bed stands higher than the support, that the
  cap is off and in its place, and that nothing touches the head. The cap is asked for
  because the machine reports neither the cap nor whether the head stands over its
  place, and because a cap still on the head could catch. That the head clears a cap
  lying in its place is an assumption, taken from the ink test and the print, which
  also move with it there. Afterwards the app says to put the cap back.
- **Moves by hand** stay refused with this module: no height is known to be safe for the
  print head.
- **Framing** uses the laser pointer of the module, without an offset.
- **Preview** shows likely colours. The look of the covered paper is an assumption,
  not a measurement, and the 3D side does not show prints.
- **Time.** The estimate counts the moves of the program. How long the head takes to
  spray and to load a band is not known, so it is a low guess.

## Limits

- Print area: 4 to 300 mm across, 13 to 299 mm down.
- Distance: 24 mm at most. Under 4 mm the head would have to rise above its top.
  What the machine then does is not known, so it is refused.
- Calibration outside 33 to 39 and -10 to -4 mm is refused.

## On the machine

First real run, on 29 December 2026 with the baseplate: an ink test ran to its end. The
position read over the papers was X 317.96 and Y 218.18, and the machine acknowledged
every step. No print has run yet.

On 1 January 2027 the ink test left no ink on the paper, and neither did another
program's, while the same cartridge leaves three colours on a damp towel. The cause is
not known. So the moves of the test are confirmed, and ink from the head is not.

## To read on the machine

- Whether the cover has to be taken off and put back by hand every time.
- The printed size of a long picture. The step and the density of the rows differ
  by 0.4 %, about 1 mm over the whole height.
- What happens with a Distance under 4 mm.
- The real colours, which no simulator can show.
