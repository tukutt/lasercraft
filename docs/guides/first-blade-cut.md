# A first cut with the cutting blade

The cutting blade sits in the multi-function module, which takes the laser's
place. Start on a scrap, stay at the machine and keep a hand near its button.

1. **Fit and connect.** Fit the blade in the module, lock the module and put the
   baseplate in, not the riser. Keep your hands out and connect: the machine homes
   an axis and takes about four seconds to say which blade it holds.
2. **Check the blade.** Draw a small rectangle and select it. In the **Layer** tab,
   choose **Cutting blade**. In the **Machine** tab, **On the machine** must name
   the cutting blade. If it does not, choose **Read the blade again**, hands out:
   the machine moves. Do not cut while the blade is not named.
3. **Say what is under the material.** In the **Layer** tab, under **Passes**, set
   **Electrostatic mat** to On when the mat is in the machine, and to Off when the
   material is stuck to a cutting mat. Each layer has its own. This sets the height
   of the blade, so never change it only to get past a refusal.
4. **Frame with the bed empty.** Open **Framing**. The head must follow the
   rectangle in the right place, with the blade up. If it is off, or the blade
   touches anything, stop there.
5. **Cut at the lowest pressure.** Put the scrap down. In the **Layer** tab set
   **Pressure (g)** to 45, **Speed (mm/s)** to 10 and **Passes** to 1; the pressure
   starts at 100. Choose **Process**, check the job, send it and press the
   machine's button. A faint line, or none, is normal at 45 g.
6. **Raise the pressure** a little at a time, on a fresh place each time, until the
   scrap is cut. Write that pressure down for this material.

## What has been tried on a real machine

On 1 January 2027, on an M1 Ultra: steps 1 to 5 with a 51 by 25 mm rectangle, 45 g,
10 mm/s, one pass and the **Electrostatic mat** switch on. It left a visible line on
paper and did not cut through.

Not confirmed yet: **Read the blade again**, cutting through, clean corners, several
passes and the rotary blade. Those have only run on the simulator, which cuts nothing.
[What has been tested on a real machine](../testing/real-machine.md) keeps the list.
