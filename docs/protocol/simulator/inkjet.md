# Inkjet module

The simulator models the inkjet module (head code 31) as far as print jobs and
the ink test need it. Everything here is modelled from observed requests and
files; the real machine's timing and ink are not. It counts a spray whenever one is
asked for: on the real machine an ink test has run to its end and left no ink
([what was seen](../../design/inkjet.md#on-the-machine)).

- The operator action `{ "action": "inkjet_cable", "connected": false }` takes
  out the module's own cable. GET `/v1/peripheral/param` with
  `{"type":"inkjet_printer"}` and `{"action":"get"}` answers `{"exist":true}`
  only with the module fitted and its cable in.
- `calibration_point` accepts type `inkPrinter`, points 1 and 2.
- An ink test is accepted in its own order only: `spit_enter`, over the test
  papers of the fitted support (X318 Y218, or Y236 on the riser),
  `go_to_bltouch`, `spit`, up to Z0, aside, `spit_exit`. The snapshot shows
  `ink_test` while one runs and counts the sprays in `ink_tests`. A lost
  connection ends it.
- A job may hold `ink_print.zip` with tool type `Printer`. `simulator/src/inkjet.rs`
  reads its program and its dot files independently of the application: every
  band must exist, be played once or more, and be finished before the pass ends,
  and only real nozzles may fire. `Print::dots` gives each drop's colour and its
  place on the bed, so a test can compare what was printed with the picture.
- Distance measurement works with this module; it has no 6.83 mm correction.
- One job may be up to 64 MiB, a limit of the model.
