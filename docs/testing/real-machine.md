# What has been tested on a real machine

[Version française](real-machine.fr.md)

Tests of this fork on an xTool M1 Ultra with the 10 W laser. **Only what its owner has seen on the machine counts as working.** Automatic tests and the simulator do not count. Updated on 2 January 2027.

## Count

| State | Meaning | Tests |
| --- | --- | ---: |
| ✅ Works | Seen working on the real machine | 7 |
| ⚠️ Problem | Tried on the real machine, with a problem | 3 |
| ⬜ To try | Not tried yet, or not seen clearly enough to say | 85 |
| ⛔ Not yet | Cannot be tried yet | 4 |
| **Total** | | **99** |

## A. Without the machine

Work on copies of your projects: an older version may refuse a project saved by a newer one.

| # | What to do, and what to expect | State | Seen, issue |
| --- | --- | --- | --- |
| A1 | Language: switch to French. Every window is in French, and the words sound right. | ⬜ To try |  |
| A2 | **Object** tab: change the position, width, angle and skew of a rectangle. Undo brings each one back. | ⬜ To try |  |
| A3 | Text and pictures: their options are in the **Object** tab. Try **Threshold**, **Halftone** and **Pass-through** on a photo. | ⬜ To try |  |
| A4 | Name a layer, save a default for its colour and find it again in a new project. | ⬜ To try |  |
| A5 | Engrave then cut on one layer: **Preview** follows that order. | ⬜ To try |  |
| A6 | Apply a material, change the power, then **Update from material**: the material's value comes back. | ⬜ To try |  |
| A7 | Hand-placed tabs, perforation, shared edges and lead-ins all show in **Preview**. | ⬜ To try |  |
| A8 | Laser speed: 0.5 mm/s is refused, 1 mm/s is accepted. | ⬜ To try |  |
| A9 | Round a corner, draw an arc, mirror, warp and mask a shape, add construction lines and sizes. | ⬜ To try |  |
| A10 | Make a grid, then change the original: the copies follow. Copy along a path. | ⬜ To try |  |
| A11 | Living hinge, stencil bridges, slots fitted to a thickness, nesting inside a shape, Data Matrix. | ⬜ To try |  |
| A12 | Open a LightBurn project. Export a PDF, print it at 100 % and measure it: the sizes are right. | ⬜ To try |  |
| A13 | 3D preview: go from the untouched sheet to the finished piece, move the parts apart, hide the scrap. | ⬜ To try |  |
| A14 | Switch between the **Design** and **Run** workspaces. | ⬜ To try |  |
| A15 | Add a model from **Templates**: engraving first, holes next, outline cut last. | ⬜ To try |  |
| A16 | **My machine…**: tick what you own. With the machine off, **Material** offers the settings of that laser. | ⬜ To try |  |
| A17 | Open a project made when a sheet had one tool: each layer keeps its tool and settings. | ⬜ To try |  |
| A18 | Open a project made for another xTool machine: a window names that machine and lists what to check. | ⬜ To try |  |
| A19 | Run the app in a browser from its container, with Docker. Never open it to the Internet. | ⬜ To try |  |
| A20 | Open a copy of a project saved with the electrostatic mat on for the whole sheet: every layer with the fine-point or cutting blade has **Electrostatic mat** on, and **Preview** is the same. | ⬜ To try | [#209](https://github.com/tukutt/lasercraft/issues/209) |
| A21 | **Objects** panel: each layer has its objects under it. The arrow only folds the list. The eye hides the layer on the canvas, its line says so, and **Preview** leaves it out. | ⬜ To try |  |
| A22 | Machine off: draw a shape to score, one to cut and one with a blade, then open **Run order** above **Process**. It lists every line, with the cuts last, the stops to change a tool and what to fit, and says that the tools are not known. | ⬜ To try | [#218](https://github.com/tukutt/lasercraft/issues/218) |
| A23 | Machine off: move a cut to the top with its arrow. The order becomes manual and a warning says that the piece could move. **Use the automatic order** puts the cuts last again, and undo brings each order back. | ⬜ To try | [#218](https://github.com/tukutt/lasercraft/issues/218) |
| A24 | Open a copy of an older project: **Run order** shows **Original order**, and **Preview** is the same as before. | ⬜ To try | [#218](https://github.com/tukutt/lasercraft/issues/218) |
| A25 | Open a copy of an `.xs` project that scores and cuts: in **Run order** every score is before the cuts, unless the project goes layer by layer, which is kept. | ⬜ To try | [#219](https://github.com/tukutt/lasercraft/issues/219) |
| A26 | **Object** tab, **Customise the tool**: off, it shows the layer's settings. On, a change reaches that object only. Off again, it takes the layer's settings back. The **Layer** tab always changes the whole layer. | ⬜ To try |  |
| A27 | Machine off: in the **Layer** tab, give a score and a cut of one layer a different **Air assist** level. **Run order** shows each level, and a cut at 0 has a warning. | ⬜ To try | [#230](https://github.com/tukutt/lasercraft/issues/230) |
| A28 | Machine off: give a text with a list of names the layout **Maximum width**, then go through the copies. Only the names that are too long shrink, and the panel says so. | ⬜ To try | [#231](https://github.com/tukutt/lasercraft/issues/231) |
| A29 | Machine off: in **Run order**, open a line that cuts two objects and move the second one up. **Preview** plays them in the new order, and only that line says that the order is yours. | ⬜ To try | [#237](https://github.com/tukutt/lasercraft/issues/237) |
| A30 | Machine off: select an object. No bar opens over the drawing, which does not move. The **Object** tab starts with order, align, reflect and offset, and with several objects selected, align is first. Edit a text and the nodes of a path from there. | ⬜ To try |  |
| A31 | Machine off: **+ New layer** with nothing selected, choose its tool and settings, then draw. The object goes on that layer, and the layer stays when the object is deleted. | ⬜ To try | [#239](https://github.com/tukutt/lasercraft/issues/239) |
| A32 | Machine off: the right side has one row of tabs, **Object**, **Layer**, **Machine** and **Order**, that can't be closed. Selecting an object shows **Object**, clicking a layer shows **Layer**. Drag a tab elsewhere, or open it in a window, and bring it back. | ⬜ To try |  |
| A33 | Machine off, material library: a **Clothes** entry, a **UV Crystal Label** and a mirror metal can be chosen, and their warnings are shown in words. | ⬜ To try | [#214](https://github.com/tukutt/lasercraft/issues/214) |

## B. Connection and moves

Close any other program connected to the machine. Stay beside it and keep hands out while it moves.

| # | What to do, and what to expect | State | Seen, issue |
| --- | --- | --- | --- |
| B1 | Connect with the 10 W laser. | ✅ Works | by 1 January 2027 |
| B2 | Home with the 10 W laser. | ✅ Works | by 1 January 2027 |
| B3 | **Framing** with the 10 W laser. | ✅ Works | by 1 January 2027 |
| B4 | Stop a frame from the app: the head stops. | ⬜ To try |  |
| B5 | Read the machine's settings, move the head with the arrows and measure **Distance**. | ⬜ To try |  |
| B6 | Choose **Process** right after measuring Distance: no refusal because the machine is busy. Do not start the job. | ⬜ To try |  |
| B7 | **Mark area** with the pointer: the sheet in the 3D preview takes that size. | ⬜ To try |  |
| B8 | **On the machine** lists the module, the air pump and the electrostatic mat, and follows when one is unplugged. | ⬜ To try |  |
| B9 | With no module fitted: the app connects, says **No module detected** and refuses every move. | ⬜ To try |  |
| B10 | **Move head** in the **Machine** tab: clear the bed, choose 1 mm, then press each arrow once. The head goes the way the arrow points, and the button in the middle homes it. In the **Run** workspace, the same arrows are in the **Run** panel. | ⬜ To try | [#223](https://github.com/tukutt/lasercraft/issues/223) |
| B11 | Device window, **Device library**, with the machine off, then on: it is listed both times, as not found and then found on the network, and **Connect** works from there. | ⬜ To try | [#240](https://github.com/tukutt/lasercraft/issues/240) |
| B12 | Bed clear, **Mark area**, rectangle, mark one point, then **Pause and move the head**. The machine leaves its marking mode, the arrows at 1 mm and Home move the head as usual, and **Go on marking** brings the marking back with the first point. Mark the second point: the area has both points, in the right places. | ⬜ To try | [#259](https://github.com/tukutt/lasercraft/issues/259) |

## C. Safety

Do these before any other laser work, on a scrap you know, with low settings and a job of a few minutes. Know where the machine's stop is. **If pausing or cancelling fails, go no further.**

| # | What to do, and what to expect | State | Seen, issue |
| --- | --- | --- | --- |
| C1 | Score a small square: it starts only with the machine's button, and ends. | ⬜ To try |  |
| C2 | Start a second job right after the first one ends. | ⬜ To try |  |
| C3 | Pause, continue, then cancel from the app: the machine really stops. | ⬜ To try |  |
| C4 | Cut the computer's network during a job: the app says that the laser may still be running. Stop it, or let it end, with the machine's buttons. | ⬜ To try |  |
| C5 | **Reconnect** after that: a new job is accepted once the machine says it is idle. | ⬜ To try |  |
| C6 | Send a laser job with the electrostatic mat in the machine: it is refused before anything is sent. Do not press the machine's button. | ⬜ To try |  |

## D. Laser

After part C, on scraps. Stay with the machine and keep the extraction on.

| # | What to do, and what to expect | State | Seen, issue |
| --- | --- | --- | --- |
| D1 | Engrave then cut on one layer: right order, well aligned. | ⬜ To try |  |
| D2 | **Power scale**: three squares at 50, 100 and 150 % look different. | ⬜ To try |  |
| D3 | Material test grid with **Lines per cm**, then save the best square as a material. | ⬜ To try |  |
| D4 | Fine detail and image mode tests. Not on paper: their labels use 50 % at 150 mm/s. | ⬜ To try |  |
| D5 | A photo in **Halftone** and a logo in **Threshold**. | ⬜ To try |  |
| D6 | Hand-placed tabs hold the piece. | ⬜ To try |  |
| D7 | Perforate card, then fold it along the line. | ⬜ To try |  |
| D8 | Lead-ins: the starting mark is in the scrap. Framing does not count them, so leave a margin. | ⬜ To try |  |
| D9 | Small squares side by side with shared edges: each one comes free. Not together with the kerf offset. | ⬜ To try |  |
| D10 | **Kerf test**, then a 20 mm square measured with calipers. | ⬜ To try |  |
| D11 | A small box fitted to the real thickness goes together. | ⬜ To try |  |
| D12 | A living hinge, on its own layer before the outline, bends. | ⬜ To try |  |
| D13 | Fill a real scrap with nesting. Turn off **Output** for the scrap's outline, or it is burnt. | ⬜ To try |  |
| D14 | Print on paper, then cut on two marks: measure the gap in X and Y. | ⬜ To try |  |
| D15 | Open a .lac project with the machine connected, and run its smallest sheet on a scrap first. | ⬜ To try |  |
| D16 | Open an .xs project with tabs placed by hand, one object of it scaled, turned or mirrored: **Preview** shows each tab where the original has it, and the tabs hold the piece when it is cut. | ⬜ To try | [#222](https://github.com/tukutt/lasercraft/issues/222) |
| D17 | Open an .xs project with adjusted pictures (brightness, blur, dots, sketch, emboss). Compare **Preview** with the original, then engrave the small ones on a scrap: they look like the original. | ⬜ To try | [#222](https://github.com/tukutt/lasercraft/issues/222) |
| D18 | Engrave the same small picture with fine lines twice: **Engraving mode** on **Bi-directional**, then on **Uni-directional**, in the image's options. The second burns every line from left to right, laser off on the way back, and takes longer. Compare the edges. | ⬜ To try |  |
| D19 | Engrave a small photo with **Scan angle** at 45°, in the image's options, then another with two passes at low power and **Turn at each pass** at 90°. The lines run from bottom left to top right, then cross. The picture is not turned, and both passes fall on each other. | ⬜ To try |  |

## E. Blades and pen

After part C. Stay with the machine, use scraps, start at the lowest pressure and stop at the first surprise. If a frame is about 3 cm off, cut nothing and report it.

| # | What to do, and what to expect | State | Seen, issue |
| --- | --- | --- | --- |
| E1 | Cutting blade in the multi-function module: it is named after connecting. | ✅ Works | 1 January 2027 |
| E2 | **Framing** with the cutting blade, on an empty bed: the frame is in the right place and the blade stays up. | ✅ Works | 1 January 2027 |
| E3 | First line with the cutting blade, on paper: a 51 × 25 mm rectangle at 45 g, 10 mm/s, one pass. It leaves a visible line and does not cut through, as expected at the lowest pressure. | ✅ Works | 1 January 2027 |
| E4 | Cut through with the cutting blade: go up by steps (80, 120, 160 g), note the pressure that cuts, and look at the corners. | ⬜ To try |  |
| E5 | Rotary blade: named after connecting. It was not recognised in two connections. A correction is in and has not been tried on the machine. | ⚠️ Problem | 1 January 2027, [#206](https://github.com/tukutt/lasercraft/issues/206) |
| E6 | **Read the blade again** names the blade without connecting again. The machine moves for about 4 seconds: keep hands out. | ⬜ To try |  |
| E7 | Rotary blade: **Framing** on an empty bed, the blade stays up. | ⬜ To try |  |
| E8 | Cut fabric or felt with the rotary blade, **without the electrostatic mat**: 45 g first, then 200, 500 and 1000 g. Do not start with the library's settings, 1500 to 1900 g. | ⬜ To try |  |
| E9 | Fine-point blade, paper on a cutting mat, low pressure: a 20 mm square with a hole. The hole is cut first, the corners are clean, the piece comes free. | ⬜ To try |  |
| E10 | The same on the electrostatic mat, with its switch on: the paper is cut and the mat is not. | ⬜ To try |  |
| E11 | Paper, leather or fabric chosen in **Material**: the job is prepared and **Start** is available. Paper was refused before processing. A correction is in and has not been tried on the machine. | ⚠️ Problem | 1 January 2027, [#207](https://github.com/tukutt/lasercraft/issues/207) |
| E12 | Laser work with the multi-function module fitted is refused, and the machine does not move. | ⬜ To try |  |
| E13 | Drawing pen: outlines and filled shapes. | ⬜ To try |  |
| E14 | **Electrostatic mat** in the **Layer** tab, on for one blade layer and off for another: each layer keeps its own setting, and the tab says whether the mat is detected as it is plugged in and out. | ⬜ To try | [#209](https://github.com/tukutt/lasercraft/issues/209) |

## F. Several tools in one job

The laser can burn a cutting mat, and some mats give off harmful fumes. Use one its maker allows under a laser, keep the extraction on and stay with the machine.

| # | What to do, and what to expect | State | Seen, issue |
| --- | --- | --- | --- |
| F1 | Laser and fine-point blade in one design: frame first, then a very faint laser line and a light cut. Measure the gap; above 0.3 mm, stop and report it. | ⬜ To try |  |
| F2 | Change of tool: the machine stops, the app asks for the next tool, and refuses a wrong tool or a module that is not locked. | ⬜ To try |  |
| F3 | Change of mat between two layers: the machine stops, the app asks to put the mat in or take it out, and does not go on while the mat disagrees. Put the material back in exactly the same place, then measure the gap between the two layers. A laser layer that follows asks for **Distance** again. | ⬜ To try | [#209](https://github.com/tukutt/lasercraft/issues/209) |
| F4 | Two layers that are both scored then cut, and a third for a blade, on scrap at low power: the machine scores both, cuts both, then stops for the blade, as **Run order** showed. | ⬜ To try | [#218](https://github.com/tukutt/lasercraft/issues/218) |
| F5 | On scrap wood, with the first pump model: one layer that scores with the air at 0 and cuts at 4. The air is off during the score and strong during the cut. | ⬜ To try | [#230](https://github.com/tukutt/lasercraft/issues/230) |
| F6 | On scrap, two separate shapes in one line, moved by hand in **Run order**: the machine cuts them in the order listed. | ⬜ To try | [#237](https://github.com/tukutt/lasercraft/issues/237) |
| F7 | On scrap, a part cut on one layer and the holes in it on another, with the order left on automatic: the machine cuts the holes first, then the part. The same with a blade, holes and part on one layer. | ⬜ To try | [#252](https://github.com/tukutt/lasercraft/issues/252) |

## G. Colour printing

Take the print head's magnetic cap off before a test or a print, and put it back afterwards. Stay beside the machine.

| # | What to do, and what to expect | State | Seen, issue |
| --- | --- | --- | --- |
| G1 | Connect with the inkjet module. | ✅ Works | 29 December 2026 |
| G2 | **Ink test**: three colours on the test paper. It runs to its end but no ink comes out, which points to the cartridge. | ⚠️ Problem | 1 January 2027, [#162](https://github.com/tukutt/lasercraft/issues/162) |
| G3 | Home with the inkjet module. Clear the bed first and be ready to cut the power. | ⬜ To try |  |
| G4 | Print a small colour chart: compare the colours and the size. | ⬜ To try |  |
| G5 | Print, then cut around the picture: measure the gap. | ⬜ To try |  |

## H. Cannot be tried yet

| # | What to do, and what to expect | State | Seen, issue |
| --- | --- | --- | --- |
| H1 | Foil transfer tip: not made yet. | ⛔ Not yet |  |
| H2 | Rotary attachment for round objects: not made yet. | ⛔ Not yet | [#44](https://github.com/tukutt/lasercraft/issues/44) |
| H3 | Placing a printed sheet from a photo: not made yet. | ⛔ Not yet | [#46](https://github.com/tukutt/lasercraft/issues/46) |
| H4 | Hot foil pen: made, but the owner of the test machine does not have one. Results from other owners are welcome. | ⛔ Not yet |  |

## Report a result

Own an M1 Ultra? [Open an issue](https://github.com/tukutt/lasercraft/issues/new) with the number of the test and:

- the machine and the module fitted (10 W, 20 W, multi-function with its blade, inkjet);
- the version of Lasercraft, or the commit it was built from;
- what you expected and what happened, with the exact message if there was one.

Leave out serial numbers, network addresses and designs that are not yours. Start on a scrap, stay beside the machine, and stop at the first surprise.
