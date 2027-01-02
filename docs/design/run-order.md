# Run order

The job is a list of lines, one for each operation of each layer. A layer of
another tool than the laser is one line, and the images, which are on no layer,
are one. Objects with their own settings count with the first operation of their
layer when theirs is the same. Otherwise they are a line of their own.

`crates/model/src/run_order.rs` makes the list. `tool_runs`, `tool_steps`, the
planners, the preview and the Run order panel all read it, so what is shown is
what the job does. It needs the design only: no machine, Distance, material or
prepared job.

## Three modes

`Document::run_order` is saved with the project and can be undone.

| Mode | File | Order |
| --- | --- | --- |
| Automatic | `{"mode":"automatic"}` | Worked out again after every edit. New projects have it. |
| Manual | `{"mode":"manual","lines":[…]}` | The person's, kept exactly. |
| Earlier | left out | As jobs were before there was a choice. The panel calls it **Original order**. Projects opened from other programs, other than `.xs`, have it too. |

Opening a project never changes its mode. Versions from before this refuse a
project with a mode, because they refuse unknown fields.

**Automatic** decides in this order:

1. Nothing that cuts runs before work that does not. The laser's Cut and every
   blade cut. Engrave, Score, the pen, foil and ink do not.
2. As few steps as possible, so as few stops to change a tool or the mat. Two
   tools that the machine holds together share a step.
3. What is inside before what is around it: a line that cuts inside an object of
   another line goes before it. Inside means inside the outline, curves included,
   and not touching it (`crates/model/src/inside.rs`).
4. The layer list, then the order of the operations in the layer. The arrows of
   the layer list act here.

The operations of one layer may end up apart. Among the orders with the fewest
steps and the inner cuts first it takes the one nearest to the layer list, so the
result is always the same. Each line says why it is there, for an inner cut
with the layer it is inside of.

When each of two lines has objects inside the other, or when an inner cut first
would add a stop, the order stays, and the line that cuts too late names its
objects (`WorkLine::late`). Nothing looks at tabs: a part held by tabs has the
same warning. A blade's layer counts as cutting even at a pressure that only
creases.

**Manual** starts when a line is moved, from the order shown at that moment.
Lines that don't go out keep their place for when they are back. New work goes
behind its layer's other lines, and a new layer goes to the end. A cut that runs
before work that does not cut has a warning, and so has an object cut after the
one around it. Nothing is moved. **Put the inner cuts first** moves what is
inside to just before what is around it, lines and objects, even when that adds
a stop; the order stays manual.

**Earlier** is a layer after another, engravings first, unless a layer has
several operations. Then it goes layer by layer. It has the same warning, and a
button for the automatic order.

An ordering of single objects, set by automation with `set_processing_ordering`,
works as before and is shown as Earlier. Moving a line ends it.

## Objects inside a line

An object can't leave its line: its layer and its operation decide the line.
Inside it, the planner orders the outlines of the laser's Score and Cut, inner
cuts first and then the nearest, so an object of several outlines can be
made in parts with others in between. Engravings, images, the pen and foil
go object by object as the project has them, and so do the blades, except that
what is inside an object is cut just before it. A print is one picture and
has no order.

A project in the earlier order, or put in order by hand before blades looked at
what is inside, keeps its job: `Document::blades_inside_first` is left out, and
the line has a warning. Going over from automatic to manual sets it, so the job
stays as it was.

Moving an object makes that line alone follow a person's order, from the order
its job had at that moment. `Document::object_orders` keeps it for each line and
is left out while there is none. Every planner goes by `output_rank`, which
then gives each object a place of its own, so the objects follow each other
strictly and the planner only routes inside each. An edge shared by two
neighbours is cut with the first. New objects go to the end; those that are
switched off keep their place. A project in the earlier order becomes manual,
with the lines it had.

The list in the panel is read from the line compiled alone
(`LineCheck::objects`), never guessed: it is known once the line can be made.
It names the objects that have nothing of their own to do, and warns when an
object is cut after the one around it.

## The panel

**Run order** is above **Process**, in the left rail and in the View menu. It lists the lines with
their tool, the stops between them with what to fit and where the mat goes, and
arrows to move a line, which can also be dragged. A line opens to show its
objects, which are moved the same way; a click selects one. The page before a job shows the same list without arrows.

`job::check_lines` compiles every line alone, in the background, and the panel
writes beside a line why it can't be made, or that objects pass the edge of the
bed. The order stays visible. The tools and the mat in the machine are not known
while it is off, and the panel says so.

The stops, the confirmation and the machine's button stay with the person, see
[a tool for each layer](layer-tools.md). A sequence that has begun is never
reordered: another order is another design.

Automation has `run_order`, `set_run_order` and `move_run_order_line`. The first
two take `line` for the objects inside a line, the last takes `object`.
