# Met in virtax while testing

This was met on virtax 0.1.21 (`defc4b89c`), one worker, Ubuntu 26.04 with kernel 7.0.0-48-generic, nested three deep on a slow desktop.

## A machine's command runs twice when `begin` times out

**Seen three times, each time without trying to, on a slow host. Three tries to force it, with 40 busy loops on the worker, gave 0 of 3.** There is no recipe for it.

The worker says `init did not answer within 20s` and asks again. The machine's command then runs twice, each copy in a pid namespace of its own. `vx machine exec` joins the second one, so `ps` in the machine does not show the first, and `netstat -p` gives no owner for the ports the first has open. From the machine's memory both can be seen:

        PID  INSIDE  PARENT    UID S  THR NAME            COMMAND
         65       1       1      0 S    1 sh              sh -c #!/bin/sh # Runs inside a test machine: ...
         68       1       1      0 S    1 sh              sh -c #!/bin/sh # Runs inside a test machine: ...

**Why**, from reading the code, not from a test: `Machine::begin` (`guest/init/src/machine.rs`) starts the command in a blocking task and records it only afterwards. When the worker gives up on the call, the recording is dropped, but the command has been started. The next `begin` sees nothing recorded and starts it again.

Evidence: [`logs/begin-timeout-third-sighting.log`](logs/begin-timeout-third-sighting.log), the third time: the listing from outside, `ps` and `netstat` from inside, and the worker's lines. Of the first two, only notes were kept, no logs.
