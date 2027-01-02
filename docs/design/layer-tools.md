# A tool for each layer

A layer has one tool: the laser, the drawing pen, the hot foil pen, the
fine-point blade, the cutting blade, the rotary blade or the [inkjet
module](inkjet.md). A laser layer can hold
several laser operations ([layer operations](layer-operations.md)). One design
can use every tool.

## Model and files

`Layer::tool` holds the choice and is left out of the file for the laser. Every
tool's settings stay on the objects and the layer, so switching a layer to
another tool and back loses nothing. New layers start with the laser. Images are
laser work.

`Document::tool` belongs to projects saved when a sheet had one tool. Opening
one gives that tool to all its layers and puts the field back to the laser; the
job it makes is the same. Older versions refuse a project with a tool on a
layer, because they refuse unknown fields of a layer: they never burn a blade's
layer.

`Layer::electrostatic_mat` says that the material lies on the electrostatic mat
while that layer is made. It sets a blade's height; it does not switch the mat's
hold, and the app sends no command for that. It counts only for the fine-point
blade, the cutting blade and the inkjet module (`Document::layer_on_mat`): the
laser would burn the mat, the rotary blade would cut into it, and the pens'
height does not allow for it. A layer that takes one of those tools keeps the
setting for when it goes back. The setting is left out of the file when off, and
older versions refuse a file that has it, like the tool.

`Document::electrostatic_mat` belongs to projects saved when a whole sheet had
one setting. Opening one gives it to every layer whose tool works on the mat.
A sheet that made one job before makes the same one.

## The layer's settings and an object's own

The Layer tab sets the tool, its action and its settings for the whole layer, whatever
object is selected and even when every object is customised. A selection on several
layers first asks which one to set.

**Customise the tool** in the Object tab gives the selected objects settings of their
own. They start as the layer's, and only these objects change after that. Off again,
they follow their layer, and Undo brings their own settings back. With some of the
selected objects customised the switch is mixed, and a click customises the others.
The tool itself is never customised: one colour, one tool. A laser object can have
another action than its layer, and runs that one alone on a layer with several
operations.

This is `VectorAssignment::follow_layer`, as before, so files have not changed: an
object that had settings of its own in an older project opens as a customised one and
makes the same job. `customise_targets` switches it (CLI `layer customise`).

- The copies of a live array take the settings of their source, customised or not.
- The mat belongs to the layer, and so do an inkjet layer's intensity and passes:
  a layer is printed in one go.
- An engraved image is on no layer. Its settings stay in the Layer tab.
- An open line can't be filled. Where a layer engraves filled areas, a line beside
  closed objects is engraved as an outline with settings of its own, and
  `customise_targets` refuses to make it follow.
- What is drawn in the window always follows a layer: the one with the last settings
  used, or the first. Settings pasted on an object customise it.
- The `patch_targets_*` commands keep their meaning for the CLI and MCP: changing some
  of a layer's followers customises them, and changing all of them the same way changes
  the layer. The window never counts on that. `set_layer` with `remember` also makes the
  new settings those of what is drawn next, as the window does.

## Empty layers

A layer is listed from when it is made, or first used, until it is removed.
`add_layer` makes one without objects, with its colour's saved default or the
last settings used. It is set up like any other. When the last object of a layer
leaves, the layer stays as it was; `remove_layer` takes an empty layer off the
list and refuses one with objects. Only what goes out makes a run, so an empty
layer is no line of the run order, no stop and no question about a blade's mat.
Files hold empty layers as the others. Versions before this opened such a file
and dropped them at the next edit.

In the app, **+ New layer** makes an empty one when nothing is selected, and
otherwise asks whether to move the selection to it. An empty layer that is
clicked is where the next object drawn goes (`Studio::chosen_layer`); a click on
an empty place of the canvas gives that up. Objects of the tree can be dropped on
any layer.

## Runs and steps

`Document::tool_runs` splits the lines of the [run order](run-order.md) wherever
the tool or the mat setting changes. `Document::tool_steps` groups the runs that can
go in one job. The head holds one tool in the carriage (the laser, the multi-function module or the
inkjet module) and
one beside it (a pen or the fine-point blade), so a step has at most one run for
each side, and all of it is on the mat or none of it. The automatic run order puts
cuts last, then saves changes of tool and mat, then cuts what is inside first. An order made by hand, or kept
from an earlier version, is never changed for that.

A step with two runs is one task with two complete programs, in the order of the
runs, each with its own head, tail, offset and height. `for_runs` gives each
compiler a document with only its own lines. The laser compilers ask
`require_laser` and refuse anything else.

## Changing the tool between steps

Each step is one ordinary job. The person starts it with the machine's own
button; nothing waits inside a running program and nothing starts by itself.

`session/steps.rs` keeps the sequence: the design it started from, the steps,
which are done, and why one stopped. Preparing the first step compiles all of
them, so a limit or a setting can't stop a later step on worked material.

1. The machine reports that the job finished. Only that marks a step as done; an
   idle machine without that report leaves it unknown.
2. The window names the tools to fit and the layers that come next.
3. The person confirms. The head is read again at that moment: the right tool,
   `drivingLock` 1 and `drivingError` 0 for what is in the carriage's place. The
   machine reports no lock for the tool beside it, and the window says so.
4. The step is prepared, with calibration read again, and waits for Start.

A module that the connection was not made with needs a new connection, which
reads its power and calibration. A laser that was taken out needs its Distance
again. A confirmation belongs to one connection.

A change of mat is a stop too, even with the same tool. The window asks to put
the mat in or take it out, and warns that the material has to go back to exactly
the same place, since it is lifted for that. `process_steps` gives the move as
`mat`: `put_in`, `take_out`, or `must_be_in` and `must_be_out` when nobody knows
where the mat is, after the project was reopened for example. On confirmation
the machine is asked first: a mat that disagrees is refused, and a machine that
can't answer leaves it to the person, who is told to look. Once the material was
lifted, the next step with the laser or the inkjet module needs its Distance
measured again. A blade's height does not come from Distance.

A sequence that has begun is never put in another order: a changed run order is a
changed design. A changed design never continues a sequence. Undoing the change does, because
the designs are compared, not their revisions. A refusal, a cancel or a lost
connection stops the sequence with the earlier steps still done. A step that was
done or begun is only made again when the person asks for it.

Automation has `process_steps`, `confirm_process_step` and
`choose_process_step`.

## Closing the app between steps

What is known of each step is kept in the application's database, never in the
project file: `application_storage/step_runs.rs`, one row for each sheet of a
project. The row is filed under a digest of the file's path, or of the project's
id while it was never saved. Saving under a name moves it, recovering an unsaved
project after a crash too, and a copy of the file has no row. It holds the
machine's certificate pin, not its serial number or address.

The row is written as `unknown` before a step's job is sent, and as `done` only
after the machine has reported its end. A crash can lose a finish, never invent
one. A step whose beginning can't be stored is not sent. The row goes when the
last step is done or a person starts over.

A row belongs to one design: a digest of the sheet with its settings and of the
way it is split into steps. The prepared program is not part of it, because each
step reads the calibration again and so differs by it. Another design is refused
like one edited while open, and so is another machine.

After reopening, the window says what is done, and Process shows the steps.
Going on needs a person's word that the material is in the same place, then every check
of a change of tool. A step with an unknown end is made again, or a person says
that the piece shows it (`seen_done`), which is never shown as reported by the
machine. A row that can't be read leaves every step unknown.

## Checks

- Every tool of a task is read from the machine before anything is sent.
- The frame covers every layer that goes out. It is traced with the laser
  pointer when the step uses the laser, otherwise with the tool's own offset.
- A design with a laser layer and a blade layer on the mat is not refused when it
  is prepared: the mat is asked for, or asked out, at the stop between them.
- Before every job and step the machine is asked whether the electrostatic mat is
  in. A laser, a pen or a rotary blade on it is refused, and so is another tool
  whose layer says otherwise, because its height would be wrong. Firmware that
  can't answer leaves the job allowed; the window then says that the mat was not
  checked, before the machine's button is pressed.
- The Machine tab lists what is connected, the mat included. The Layer tab has the
  switch of the selected layer with what the machine reports, and says when they
  disagree. It is a report: it changes no switch, and the check before a job reads
  the mat again. It is read every 5 seconds while either is on screen and nothing
  runs.
- A sticky cutting mat can't be detected. A design with laser and blade layers asks once, while it is open, that a
  person has read about burning a cutting mat and its fumes. The session checks
  this where every client's job is sent.
- The laser's height comes from Distance, measured on the material whatever is
  under it. A blade's height comes from its own reference in the machine.

## On the machine

Seen on a real M1 Ultra on 1 January 2027, with the cutting blade:

- It is named after connecting.
- Its frame is in the right place, with the blade up.
- A 51 by 25 mm rectangle at 45 g, 10 mm/s and one pass, with the Electrostatic mat
  switch on, left a visible line on paper without cutting through. The project said
  3 mm basswood, because paper was still refused then.

The rotary blade was not recognised in two connections, although the machine gave
its code (24) to another program a minute later. Reading the blade again and paper
as the material came after that day, and have not been tried on the machine.

Known from the simulator only: cutting through, corners, several passes, every cut
with the rotary blade, and a change of tool between steps.
