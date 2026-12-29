# A tool for each layer

A layer has one tool: the laser, the drawing pen, the hot foil pen, the
fine-point blade, the cutting blade or the rotary blade. A laser layer can hold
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

## Runs and steps

`Document::tool_runs` splits the layers that go out wherever the tool changes in
the cut list. `Document::tool_steps` groups the runs that can go in one job. The
head holds one tool in the carriage (the laser or the multi-function module) and
one beside it (a pen or the fine-point blade), so a step has at most one run for
each side. The order of the layers is the owner's and is never changed to save a
change of tool.

A step with two runs is one task with two complete programs, in the order of the
runs, each with its own head, tail, offset and height. `for_runs` gives each
compiler a document with only its own layers. The laser compilers ask
`require_laser` and refuse anything else.

## Checks

- Every tool of a task is read from the machine before anything is sent.
- The frame covers every layer that goes out. It is traced with the laser
  pointer when the step uses the laser, otherwise with the tool's own offset.
- The laser is refused on the electrostatic mat. That covers a design with a
  blade layer that is kept out of the job, since its material is still on the
  mat.
- A design with laser and blade layers asks once, while it is open, that a
  person has read about burning a cutting mat and its fumes. The session checks
  this where every client's job is sent.
- The laser's height comes from Distance, measured on the material whatever is
  under it. A blade's height comes from its own reference in the machine.
