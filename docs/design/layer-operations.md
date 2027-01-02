# Several operations on one layer

One colour is one layer, and a layer holds an ordered list of laser operations. Engraving a shape and then cutting its outline needs one shape, not two copies. The list only holds Score, Engrave and Cut: a layer has [one tool](layer-tools.md), and only a laser layer has several operations.

## Model

- A layer's first operation is its `settings`, exactly as before; objects that follow the layer take it. Further operations are in `more`, each with its settings and an Output switch, up to 8 in all. `first_output` switches the first one when there are others. `output` still switches the whole layer.
- A layer with one operation has neither field, so its file, its settings and its job are unchanged, and projects saved before open as they were. A project that uses the list can't be opened by an older version.
- Info can't be in a list, and a layer with several operations can't become Info.
- An object with its own settings runs those once and ignores the list. Its Output, visibility, clipping mask and power scale apply to every operation.
- A material recipe's name stays with the first operation. Settings of the others count as custom, because the recipe was not checked for them.
- A colour's saved default keeps the whole list.
- Objects moved to a colour not in use yet take the list and the Output switch of their layer along, unless the colour has a saved default, which gives its own list. Objects of several layers are refused when their lists or Output differ, or when only some are Info. An object with its own settings keeps them beside a list.
- Updating a layer from its material changes every operation that is still as the material gave it. Operations changed by hand stay, and the Layer tab names them. A layer with one operation takes the material's settings again.
- Pasted artwork burns what it burned where it was copied. If the colour has another list on this sheet, artwork with a list moves to a free colour with it (and is refused when none is free), and artwork with one operation keeps just that one. Material tests, codes, generated parts and templates also run only their own operation.
- The hot foil pen, blade and drawing pen only know the first operation. The list is kept for when the sheet goes back to the laser.

## Job

`Document::for_output` runs just before planning. It gives each further operation its own copy of the layer's objects, under an id that holds the operation's place and the object's id. Everything after that (planning, the job, playback, the time estimate) reads those prepared objects, so they can't disagree. Replies, messages and line attribution name the object itself.

When each operation runs is the [run order](run-order.md)'s choice: the operations of a layer can be apart, so two layers can both be scored before either is cut. In a project that keeps the order of an earlier version, a job writes every engraving first and then the lines. As soon as one layer has several operations, such a job follows the layer list strictly: layer by layer, and in each layer operation by operation.

- Shared edges are only joined within one operation: a line asked for twice is burned twice.
- Leads ignore the outlines other operations burn on the same object.
- Automatic ordering is refused, as it is for several layers, because it would mix the operations.

## Not included

Images are not on a colour layer, so they have no list. On the canvas an object looks like its first operation; Preview shows them all.
