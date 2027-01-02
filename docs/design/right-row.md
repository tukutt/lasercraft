# The row of tabs on the right

Object, Layer, Machine and Run order are panels like Objects and History, in one row of
tabs in the right dock. There is no panel around them with tabs of its own.

- **They can't be closed** in the Design workspace (`Workspace::keeps`). Each can be moved
  to another group or side, float, or open in a window of its own. In the Run workspace,
  where the machine is in the Run panel, they open and close.
- **Selecting brings Object forward**, and choosing a layer brings Layer. This happens once
  per selection: a tab chosen by hand stays while the selection moves. Run order stays in
  front when it is, since it is read while objects are selected. This changes nothing else:
  the canvas keeps its size, a drag goes on, and nothing is saved.
- **What belongs to all three** (the text being edited, messages, Preview, Framing and
  Process) is in the first of Object, Layer and Machine in view.
- **Object and Layer in view together** share one set of tool settings. It shows in one of
  them, and **Show the tool settings here** moves it to the other.
- On the tab Run order is **Order**, so the four fit in the narrowest dock.

Layouts saved before had a "properties" panel. The three take its place and its size; in a
window of its own, Object stays there and the others dock. A shortcut saved for it opens
Object.
