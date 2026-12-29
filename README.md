# Plainsight

Plainsight reads what is inside a virtax machine, a point or a whole family of forks — processes, listening ports, modules — from the worker's side of the memory, asking nothing of the guest.

```
$ plainsight ps web-7 --no-kernel
    PID  INSIDE  PARENT    UID S  THR NAME            COMMAND
      1       -       0      0 S    1 systemd         /usr/lib/systemd/systemd --switched-root --system --deserialize=59
    337       -       1      0 S    1 cloud-init      /usr/bin/python3 /usr/bin/cloud-init --all-stages
    395       -       1      0 S    1 systemd-sulogin /usr/lib/systemd/systemd-sulogin-shell emergency
    402       -     395      0 S    1 sulogin         /usr/sbin/sulogin
    ...
11 processes, and 72 kernel threads left out; paused for this, held still for 65 ms; 391 pages in 12.4 ms; Linux version 7.3.9+deb14-cloud-amd64, ...
```

That is a real case from testing, here in a machine started from the point that was captured when it happened (`...` stands for seven more lines). virtax said the machine was `running` and SSH refused. It is an `efi` machine, so `vx machine exec` answers `nothing of virtax runs inside an efi machine`. Its memory shows why nobody could get in: Debian had dropped to an emergency shell, because `/boot/efi` had not appeared in time on a slow host. The machine's serial console said the same.

## Who this is for, and what it is not

This is a debugging and audit view for the person who operates the worker. It needs root on the worker, and it shows command lines, which can hold secrets.

**It is not something the platform should decide anything by.** Every byte it reads was written by the guest's kernel. A compromised guest kernel can lie to it, and a process can write what it likes over its own command line. boxd have written that they do not read guest process tables to learn what a machine does, and have the guest kernel tell them instead ([My kernel snitches](https://boxd.sh/blog/my-kernel-snitches/)). Plainsight does not argue with that. It is for the cases where an operator asks about a machine of their own, and the machine cannot answer: it hangs, it has no agent, its kernel is not virtax's, or it is a point that is not running at all.

It only reads. It uses three calls of virtax's host module (`regions`, `read`, `holds`) and none that change anything. By default it pauses the machine for the reading and resumes it. It never resumes a machine that someone else had paused.

## What it does

| Command | Answer |
|---|---|
| `plainsight ps MACHINE` | Its processes, with command lines, the ids they have in their own pid namespace, and threads with `--threads`. `--no-kernel` leaves out the kernel's own threads and says how many |
| `plainsight ss MACHINE` | Its listening TCP and bound UDP sockets in every network namespace, and which processes have them open |
| `plainsight lsmod MACHINE` | Its kernel's modules |
| `plainsight capture MACHINE` | Captures a point with `vx`, and keeps a manifest of what was inside at that moment |
| `plainsight show POINT` | What is inside a point, from its manifest. Starts nothing |
| `plainsight family POINT` | Every machine that runs from one point, and how each differs from it |
| `plainsight dump MACHINE FILE` | Its memory, into a file. `file:FILE` can be given in place of a machine |

`--json` prints JSON. `--live` reads without pausing. When something it read does not hold together, the answer has a line that begins with `DOUBT` and the exit code is 3.

## How to run it

It needs a worker with **virtax 0.1.21** on x86-64, `vx` signed in on that worker (`vx login`, or `VIRTAX_API_KEY`), the right to use `sudo`, Rust through `rustup`, and a C compiler. In the folder of this repository:

```
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
cd target/x86_64-unknown-linux-musl/release
vx machine list
./plainsight ps MACHINE
```

MACHINE is an id or a name from that list, of a machine that runs on this worker. These steps were followed from a fresh clone by a new user on the test host, with a `sudo` that asks for no password.

You run `plainsight` as yourself. It starts `plainsight-broker`, which has to lie next to it, through `sudo`. The broker is the only part with root. It parses nothing that the guest wrote.

It is pinned to one version of virtax. The broker refuses a host module that speaks another version of the interface. It was tested against the module whose source hashes to `5b7bd35a4814320595fe3b185d9e370b0499db61b681d5a56c6b6036241926d8`. The profile it ships describes the guest kernel of 0.1.21 (6.18.66, image sha256 `272533ab…ce50`). It was made by building that image again, byte for byte, from the configuration in virtax's repository (`profile-build/`).

## How it works

1. **Memory.** virtax's host module keeps a machine's memory as pages in layers. The broker asks the module for single pages. Reading through `/proc/PID/mem` of the VMM would fault pages into it; this does not (see the table below).
2. **Kernel.** virtax's guest kernel carries no type information, so Plainsight ships a profile of it and looks for the kernel's banner in memory. An `efi` machine brings its own kernel. There Plainsight finds the kernel's symbol table (kallsyms) and type table (BTF) in memory and describes the kernel from those. It does this before the pause, because the tables never change.
3. **Checks.** Whatever was found is checked once the machine is held still: page tables, direct map, `init_task`.
4. **Walk.** The lists of tasks, sockets and modules are followed through the machine's own page tables. Every link has to point back. The list of processes is compared with the kernel's table of ids.
5. **Family.** Forks of one point share its layers. Pages of shared layers are read once for the whole family, and only pages in a fork's own layer are read again.

## Made during the hackathon

All of Plainsight's own code was written during the hackathon, from 21 December 2026 on. Third-party code is used under its own licences; see `NOTICE`.

## What is new here, and what is not

Finding a Linux kernel's symbols and types in a memory image, without debug symbols, is **not** new. [mquire](https://github.com/trailofbits/mquire) by Trail of Bits does it in Rust, under Apache-2.0. The overlap is the `efi` path: kallsyms, BTF, and from these the processes, command lines, sockets and modules. mquire answers far more questions about a snapshot than Plainsight does. No code of mquire's is used here.

What is specific to virtax:

- **Families of forks.** The host module's `holds` says which pages are a fork's own. `family` reads eight forks and says how each differs from their point, reading about 100–140 pages of each fork's own layer where a whole reading takes 290–470.
- **Points.** `capture` keeps a manifest with a point, so `show` can say what is inside without starting it.
- **`efi` machines on a live worker.** There is no agent in them and `vx machine exec` is refused. Plainsight reads them while they run.
- **virtax's own guest kernel**, which has no BTF, so a tool that depends on BTF cannot describe it.

## Evidence

**All timings here were taken in nested virtualization three levels deep** (Windows, WSL, a VM as the worker, virtax's machines), on a desktop in use. They say what costs more than what. They are not what a real worker would show.

### Answers against the machine's own

`evidence/known-answer.sh`: 5 images, 10 rounds each. In each round the test starts a process with a new name and a random port, ends the last round's, and asks the machine for its own `/proc` before and after the reading.

Strict: the same as both the answer before and the one after. Between: everything is the same as at least one of them. The first run was before command lines were read, the second is of the code as it is now and compares them too.

| Image | Rounds in each run | Strict, run 1 | Between, run 1 | Strict, run 2 | Between, run 2 |
|---|---|---|---|---|---|
| busybox 1.37 | 10 | 10 | 10 | 9 | 9 |
| alpine 3.22 | 10 | 10 | 10 | 10 | 10 |
| nginx 1.29-alpine | 10 | 10 | 10 | 10 | 10 |
| python 3.13-alpine | 10 | 10 | 10 | 10 | 10 |
| redis 8-alpine | 10 | **3** | 10 | **5** | **8** |
| All | 50 | **43** | **50** | **44** | **47** |

The "between" score was added after the redis result of run 1 was seen, and computed from the same saved answers.

- redis: every difference is in `redis-server` alone. It went between running and sleeping, or in the first round of each run was still starting threads. In two rounds of run 2 it was in the other state both before and after.
- busybox, run 2: the test's own `nc` had not opened its port in that round. Neither the machine nor Plainsight had it, and the two agreed. It counts as a miss, as the round did not have what it was meant to have.
- Five answers were made wrong on purpose, and the scorer caught all five.

### `efi` machines

`evidence/efi.sh`: an unmodified Debian 13 cloud image (kernel 6.12.122), asked over SSH, 6 rounds, processes, command lines, sockets and modules.

- 3 of 6 rounds are the same both before and after. In the other 3, one line differs in one of the two comparisons: twice a process that ran instead of slept, once an idle kernel worker that had come or gone.
- 27 command lines, 14 sockets and 43 modules were the same in every round.
- Describing the kernel (158,074 symbols) took about 0.65 s, before the pause. The machine was then held still for 78–134 ms.

A Debian 14 daily image (kernel 7.3.9) was read twice while it could not be logged in to: during its boot, and in the emergency shell shown above. For that one there is **no** comparison over SSH, only its serial console.

Ubuntu 26.04 was **not** booted. Only its kernel image was laid out as memory and described: all 20 symbols that Plainsight uses match its `System.map`.

### What reading does to the machine

`evidence/state.sh`, 3 times each, run on 26 December with the code as it is now (`f37705d`). `/proc/PID/mem` is there for comparison; Plainsight does not use it.

| State | Read through | VMM's Rss grew by | Machine's own layer grew by |
|---|---|---|---|
| Just booted | host module | 0, 0, 0 kB | 0 pages |
| Just booted | `/proc/PID/mem` | 628, 412, 660 kB | 0 pages |
| Forked 2 s ago | host module | 0, 0, 0 kB | 0 pages |
| Forked 2 s ago | `/proc/PID/mem` | 904, 888, 900 kB | 0 pages |
| Paused | host module | 0, 0, 0 kB | 0 pages |
| Paused | `/proc/PID/mem` | 1,012, 1,028, 972 kB | 0 pages |

`/proc/PID/mem` is faster: mostly 1–2 ms against 7–12 ms, as the script asks the broker for one page at a time.

`evidence/gap.sh`: the longest stall that a busy program in the guest sees in 8 s, while the machine is read over and over. Median (range) of 4 runs, in steps of 10 ms:

| While | 25 December | 26 December, `f37705d` |
|---|---|---|
| nothing reads | 120 ms (30–170) | 75 ms (70–480) |
| the host module is read | 90 ms (70–180) | 205 ms (60–560) |
| `/proc/PID/mem` is read | 95 ms (60–290) | 115 ms (100–130) |
| `plainsight ps` reads, with its pause | 145 ms (60–230) | 190 ms (100–210) |

The ranges overlap, and the host alone stalls the guest by up to 480 ms. So this does not show what reading costs a running guest, nor that it costs nothing.

### What a capture with a manifest costs

`evidence/capture-cost.sh`, the longest stall seen by a busy program in the guest, 6 runs each, measured on two days:

| | `vx machine capture` alone, median (range) | `plainsight capture`, median (range) |
|---|---|---|
| 25 December | 90 ms (60–590) | **1,550 ms** (560–1,970) |
| 26 December | 785 ms (420–1,010) | 880 ms (660–1,160) |

The two days do not agree, and why the capture alone took so much longer on the second is not known. The reading is 12–17 ms of it. The rest is that the machine stays paused from before the reading until after the capture, so that the manifest and the point are of the same moment. Most of that is the resume. Resuming without waiting for `vx` to confirm it made no difference (870 ms against 880 ms), so it is not done.

### Reading without a pause

`evidence/live-churn.sh`: `--live` reads until two readings in a row hold together and say the same, for at most 2 s. 30 answers at each rate, in each of two runs:

| In the guest | Vouched for | `DOUBT` |
|---|---|---|
| nothing changes | 30, 30 | 0, 0 |
| a process started and ended, then half a second of sleep | 30, 30 | 0, 0 |
| a shell starting processes as fast as it can | **6, 2** | **24, 28** |

In the last row a reading took about 500–600 ms, against 15 ms when paused. That is this test host: whenever a guest is busy, a byte sent through a pipe and back on the worker takes 170–1,950 µs instead of 20, with no Plainsight involved. How `--live` does on a real worker has not been measured.

In none of the 180 answers was a process missing that had been there all along. When the guest starts processes all the time, use the default, which pauses it.

## Limits

- One machine per answer has to be on this worker, in one region of memory. A machine whose memory has grown is refused.
- x86-64 only. Machines larger than 3 GiB have not been tried live. Five-level page tables were tried in QEMU only.
- `efi` kernels need BTF and a kallsyms table of the form since Linux 6.4. Kernels of 6.1 (Debian 12) are not supported.
- Command lines are read up to 4,096 bytes each; one that is longer ends in `...`. One whose page is not in memory is said to be so. Threads' names have at most 15 characters.
- Only listening TCP and bound UDP sockets are listed. No established connections, no unix sockets.
- A manifest lies on the computer `plainsight capture` ran on, in `~/.local/share/plainsight/manifests`. The point has only its SHA-256 as a label. A point captured with `vx` alone has no manifest.
- `plainsight capture` refuses a machine with guest services unless told `--without-hooks`, as it does not run their before-capture hook. That was tested against a stand-in for `vx`, not a real guest service.
- `family` reads the worker's private file `held.json` to learn which machines share layers. It is treated as a hint and checked against the host module. Its form may change with virtax.
- A fork that was captured, hibernated or moved since is read whole.
- Pages that the host has moved out of memory have not been tested. That `read` does not bring them back is from reading the module's source only.
- Hibernated machines cannot be read.

## Met on the way

A problem in virtax itself, seen three times and not reproduced on purpose: [docs/virtax-bugs.md](docs/virtax-bugs.md).

## Licence

Apache-2.0. The layouts of the host module's calls are declared after virtax's `abi.h`, used under its MIT option; see `NOTICE`.
