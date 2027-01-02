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
3. The layer list, then the order of the operations in the layer. The arrows of
   the layer list act here.

The operations of one layer may end up apart. Among the orders with the fewest
steps it takes the one nearest to the layer list, so the result is always the
same. Each line says why it is there.

It does not decide the path inside a line, which stays as it was: it does not
put inner cuts before outer ones. It does not look at where objects lie either,
so a blade's layer counts as cutting even at a pressure that only creases.

**Manual** starts when a line is moved, from the order shown at that moment.
Lines that don't go out keep their place for when they are back. New work goes
behind its layer's other lines, and a new layer goes to the end. A cut that runs
before work that does not cut has a warning. Nothing is moved.

**Earlier** is a layer after another, engravings first, unless a layer has
several operations. Then it goes layer by layer. It has the same warning, and a
button for the automatic order.

An ordering of single objects, set by automation with `set_processing_ordering`,
works as before and is shown as Earlier. Moving a line ends it.

## The panel

**Run order** is above **Process**, in the left rail and in the View menu. It lists the lines with
their tool, the stops between them with what to fit and where the mat goes, and
arrows to move a line. The page before a job shows the same list without arrows.

`job::check_lines` compiles every line alone, in the background, and the panel
writes beside a line why it can't be made, or that objects pass the edge of the
bed. The order stays visible. The tools and the mat in the machine are not known
while it is off, and the panel says so.

The stops, the confirmation and the machine's button stay with the person, see
[a tool for each layer](layer-tools.md). A sequence that has begun is never
reordered: another order is another design.

Automation has `run_order`, `set_run_order` and `move_run_order_line`.
